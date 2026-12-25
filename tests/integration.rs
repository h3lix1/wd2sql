use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use bzip2::{write::BzEncoder, Compression};
use rusqlite::Connection;

fn fixture_empty_entity(entity_id: usize) -> String {
    format!(
        "{{\"id\":\"Q{entity_id}\",\"type\":\"item\",\"labels\":{{\"en\":{{\"language\":\"en\",\"value\":\"Entity {entity_id}\"}}}},\"descriptions\":{{\"en\":{{\"language\":\"en\",\"value\":\"Entity {entity_id}\"}}}},\"claims\":{{}}}}",
        entity_id = entity_id,
    )
}

fn fixture_entities(entity_count: usize) -> String {
    let mut lines = Vec::with_capacity(entity_count);

    for entity_id in 1..=entity_count {
        lines.push(fixture_empty_entity(entity_id));
    }

    format!("[\n{}\n]\n", lines.join(",\n"))
}

fn fixture_with_parse_error(valid_before: usize, valid_after: usize) -> String {
    let mut lines = Vec::with_capacity(valid_before + valid_after + 1);

    for entity_id in 1..=valid_before {
        lines.push(fixture_empty_entity(entity_id));
    }

    lines.push("not-json-line".to_string());

    for entity_id in valid_before + 1..=valid_before + valid_after {
        lines.push(fixture_empty_entity(entity_id));
    }

    format!("[\n{}\n]\n", lines.join(",\n"))
}

fn compress_bz2(content: &str) -> Vec<u8> {
    let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(content.as_bytes())
        .expect("fixture compression should succeed");
    encoder
        .finish()
        .expect("compressed fixture should finalize")
}

fn spawn_http_fixture_server(
    fixtures: HashMap<String, Vec<u8>>,
    expected_requests: usize,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind test HTTP server");
    listener
        .set_nonblocking(true)
        .expect("failed to configure non-blocking test listener");
    let address = listener
        .local_addr()
        .expect("test HTTP server should have a local address");

    let handle = thread::spawn(move || {
        let mut served_requests = 0usize;
        let start = Instant::now();

        while served_requests < expected_requests {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    served_requests += 1;
                    let mut reader = BufReader::new(
                        stream
                            .try_clone()
                            .expect("failed to clone stream for request parsing"),
                    );
                    let mut request_line = String::new();
                    reader
                        .read_line(&mut request_line)
                        .expect("failed to read HTTP request line");

                    // Consume and ignore request headers.
                    loop {
                        let mut header_line = String::new();
                        reader
                            .read_line(&mut header_line)
                            .expect("failed to read HTTP request header");
                        if header_line == "\r\n" || header_line.is_empty() {
                            break;
                        }
                    }

                    let request_path = request_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .to_string();

                    if let Some(body) = fixtures.get(&request_path) {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        stream
                            .write_all(response.as_bytes())
                            .expect("failed to write HTTP response headers");
                        stream
                            .write_all(body)
                            .expect("failed to write HTTP response body");
                    } else {
                        let body = b"not found";
                        let response = format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        stream
                            .write_all(response.as_bytes())
                            .expect("failed to write HTTP not-found headers");
                        stream
                            .write_all(body)
                            .expect("failed to write HTTP not-found body");
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if start.elapsed() > Duration::from_secs(10) {
                        panic!(
                            "timed out waiting for expected HTTP requests (served {}, expected {})",
                            served_requests, expected_requests
                        );
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("HTTP server accept failed: {}", error),
            }
        }
    });

    (format!("http://{}", address), handle)
}

const FIXTURE: &str = include_str!("fixtures/tiny_dump.json");
const FIXTURE_REAL_Q102_SITELINKS: &str = include_str!("fixtures/real_q102_sitelinks.json");
const FIXTURE_WITH_TWO_ENTITIES: &str = "\
[\n\
{\"id\":\"Q1\",\"type\":\"item\",\"labels\":{\"en\":{\"language\":\"en\",\"value\":\"Entity one\"}},\"descriptions\":{\"en\":{\"language\":\"en\",\"value\":\"First entity\"}},\"claims\":{}},\n\
{\"id\":\"Q2\",\"type\":\"item\",\"labels\":{\"en\":{\"language\":\"en\",\"value\":\"Entity two\"}},\"descriptions\":{\"en\":{\"language\":\"en\",\"value\":\"Second entity\"}},\"claims\":{}}\n\
]\n\
";

const FIXTURE_WITH_LOCALIZED_LABELS: &str = "\
[\n\
{\"id\":\"Q2\",\"type\":\"item\",\"labels\":{\"de\":{\"language\":\"de\",\"value\":\"Testobjekt\"},\"en\":{\"language\":\"en\",\"value\":\"Test item\"}},\"descriptions\":{\"de\":{\"language\":\"de\",\"value\":\"Lokalisierte Beschreibung\"},\"en\":{\"language\":\"en\",\"value\":\"Localized description\"}},\"claims\":{\"P31\":[{\"id\":\"Q2$1\",\"rank\":\"normal\",\"mainsnak\":{\"snaktype\":\"value\",\"datatype\":\"wikibase-item\",\"datavalue\":{\"value\":{\"entity-type\":\"item\",\"numeric-id\":99,\"id\":\"Q99\"},\"type\":\"wikibase-entityid\"}}}]}}\n\
]\n\
";

const FIXTURE_WITH_UNSUPPORTED_WIKIBASE_ENTITY_ID: &str = "\
[\n\
{\"id\":\"Q3\",\"type\":\"item\",\"labels\":{\"en\":{\"language\":\"en\",\"value\":\"Unsupported entity-id fixture\"}},\"descriptions\":{\"en\":{\"language\":\"en\",\"value\":\"Claim value references an entity-schema id\"}},\"claims\":{\"P31\":[{\"id\":\"Q3$1\",\"rank\":\"normal\",\"mainsnak\":{\"snaktype\":\"value\",\"property\":\"P31\",\"datatype\":\"wikibase-item\",\"datavalue\":{\"value\":{\"entity-type\":\"entity-schema\",\"numeric-id\":339,\"id\":\"E339\"},\"type\":\"wikibase-entityid\"}}}]}}\n\
]\n\
";

const FIXTURE_ENTITY_SCHEMA_ENTITY: &str = "\
[\n\
{\"id\":\"E10\",\"type\":\"entity-schema\",\"labels\":{\"en\":{\"language\":\"en\",\"value\":\"EntitySchema 10\"}},\"descriptions\":{\"en\":{\"language\":\"en\",\"value\":\"schema entity fixture\"}},\"claims\":{}}\n\
]\n\
";

#[test]
fn process_tiny_dump_into_sqlite() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_fixture.json");
    let sqlite_path = base.join(format!("wd2sql_tiny_dump_{}.db", std::process::id()));

    fs::write(&fixture_path, FIXTURE).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(output.status.success(), "wd2sql failed: {output:?}");

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");

    let meta_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(meta_count, 1);

    let english_label: String = connection
        .query_row("SELECT label FROM meta WHERE id = 1", (), |row| row.get(0))
        .expect("meta row should exist");
    assert_eq!(english_label, "Test item");

    let english_description: String = connection
        .query_row("SELECT description FROM meta WHERE id = 1", (), |row| {
            row.get(0)
        })
        .expect("meta row should exist");
    assert_eq!(english_description, "Tiny integration fixture");

    let string_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM string WHERE id = 1 AND property_id = 1000001477",
            (),
            |row| row.get(0),
        )
        .expect("string table should be queryable");
    assert_eq!(string_count, 1);

    let string_value: String = connection
        .query_row(
            "SELECT string FROM string WHERE id = 1 AND property_id = 1000001477",
            (),
            |row| row.get(0),
        )
        .expect("string value should be inserted");
    assert_eq!(string_value, "Hello");

    let entity_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM entity WHERE id = 1 AND property_id = 1000000031 AND entity_id = 42",
            (),
            |row| row.get(0),
        )
        .expect("entity table should be queryable");
    assert_eq!(entity_count, 1);

    let none_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM none", (), |row| row.get(0))
        .expect("none table should be queryable");
    assert_eq!(none_count, 0);

    let unknown_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM unknown", (), |row| row.get(0))
        .expect("unknown table should be queryable");
    assert_eq!(unknown_count, 0);

    let sitelinks_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM sitelinks WHERE id = 1", (), |row| {
            row.get(0)
        })
        .expect("sitelinks table should be queryable");
    assert_eq!(sitelinks_count, 0);

    let metadata: (i64, String, String, String, String) = connection
        .query_row(
            "SELECT schema_version, created_at, durability_mode, index_strategy, options FROM schema_metadata",
            (),
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .expect("schema metadata should be queryable");
    assert_eq!(metadata.0, 3);
    assert!(!metadata.1.is_empty());
    assert_eq!(metadata.2, "fast");
    assert_eq!(metadata.3, "lean");
    assert!(metadata.4.contains("\"batch_size\":1000"));

    let meta_index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_index_list('meta')",
            (),
            |row| row.get(0),
        )
        .expect("meta indexes should be queryable");
    assert_eq!(meta_index_count, 3);

    let string_index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_index_list('string')",
            (),
            |row| row.get(0),
        )
        .expect("string indexes should be queryable");
    assert_eq!(string_index_count, 3);

    let sitelinks_index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_index_list('sitelinks')",
            (),
            |row| row.get(0),
        )
        .expect("sitelinks indexes should be queryable");
    assert_eq!(sitelinks_index_count, 2);

    let coordinates_index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_index_list('coordinates')",
            (),
            |row| row.get(0),
        )
        .expect("coordinates indexes should be queryable");
    assert_eq!(coordinates_index_count, 2);

    let quantity_index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_index_list('quantity')",
            (),
            |row| row.get(0),
        )
        .expect("quantity indexes should be queryable");
    assert_eq!(quantity_index_count, 2);

    let precision_index_exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'coordinates_precision_index'",
            (),
            |row| row.get(0),
        )
        .expect("index presence should be queryable");
    assert_eq!(precision_index_exists, 0);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_real_wikidata_entity_with_sitelinks_into_sqlite() {
    // Derived from WikiData dump latest-all.json.bz2 (downloaded 2026-05-30), entity Q102,
    // trimmed to selected labels, descriptions, claims, and sitelinks.
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_real_q102_sitelinks_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_real_q102_sitelinks_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE_REAL_Q102_SITELINKS)
        .expect("failed to write real sitelinks fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(output.status.success(), "wd2sql failed: {output:?}");

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");

    let label: String = connection
        .query_row("SELECT label FROM meta WHERE id = 102", (), |row| {
            row.get(0)
        })
        .expect("real entity meta row should exist");
    assert_eq!(label, "pneumonoultramicroscopicsilicovolcanoconiosis");

    let mut sitelinks_statement = connection
        .prepare("SELECT sitename, title FROM sitelinks WHERE id = 102 ORDER BY sitename")
        .expect("sitelinks query should prepare");
    let sitelinks: Vec<(String, String)> = sitelinks_statement
        .query_map((), |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("sitelinks query should run")
        .collect::<Result<Vec<_>, _>>()
        .expect("sitelinks rows should be readable");
    assert_eq!(
        sitelinks,
        vec![
            (
                "dewiki".to_string(),
                "Pneumonoultramicroscopicsilicovolcanoconiosis".to_string(),
            ),
            (
                "enwiki".to_string(),
                "Pneumonoultramicroscopicsilicovolcanoconiosis".to_string(),
            ),
            (
                "jawiki".to_string(),
                "ニューモノウルトラマイクロスコーピックシリコヴォルケーノコニオシス".to_string(),
            ),
            // ptwiki has badge Q70894304; badges are not stored, but the sitelink itself is.
            (
                "ptwiki".to_string(),
                "Pneumoultramicroscopicossilicovulcanoconiose".to_string(),
            ),
        ]
    );

    let entity_claim_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM entity WHERE id = 102 AND property_id = 1000000031 AND entity_id = 101991",
            (),
            |row| row.get(0),
        )
        .expect("entity claim count should be queryable");
    assert_eq!(entity_claim_count, 1);

    let string_claim_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM string WHERE id = 102 AND property_id = 1000000373 AND string = 'Pneumonoultramicroscopicsilicovolcanoconiosis'",
            (),
            |row| row.get(0),
        )
        .expect("string claim count should be queryable");
    assert_eq!(string_claim_count, 1);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_into_sqlite_with_safe_durability() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_safe_mode_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_safe_mode_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .arg("--durability")
        .arg("safe")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed in safe mode"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let (durability, index_strategy, options): (String, String, String) = connection
        .query_row(
            "SELECT durability_mode, index_strategy, options FROM schema_metadata",
            (),
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("schema metadata should be queryable");
    assert_eq!(durability, "safe");
    assert_eq!(index_strategy, "lean");
    assert!(options.contains("\"batch_size\":1000"));

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_parse_error_fails_without_allow_errors() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_invalid_json.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_invalid_json_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, fixture_with_parse_error(1, 0)).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(
        !output.status.success(),
        "wd2sql should fail on parse errors"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Import completed with errors. Exiting with failure."),
        "expected parse error summary: {stdout:?}"
    );

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_can_resume_from_checkpoint() {
    let base = std::env::temp_dir();
    let failing_fixture_path = base.join("wd2sql_tiny_dump_checkpoint_failure.json");
    let resumable_fixture_path = base.join("wd2sql_tiny_dump_resume_target.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_checkpoint_{}.db",
        std::process::id()
    ));

    let failing_fixture = fixture_with_parse_error(1000, 0);
    let resumable_fixture = fixture_entities(1099);

    fs::write(&failing_fixture_path, &failing_fixture)
        .expect("failed to write failing checkpoint fixture");
    fs::write(&resumable_fixture_path, &resumable_fixture).expect("failed to write resume fixture");

    let failing_output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&failing_fixture_path)
        .arg(&sqlite_path)
        .arg("--checkpoint-every")
        .arg("1000")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        !failing_output.status.success(),
        "wd2sql should fail with checkpointed parse failure"
    );

    let checkpoint_connection =
        Connection::open(&sqlite_path).expect("failed to open checkpointed sqlite output");
    let checkpoint_entities: i64 = checkpoint_connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work after checkpoint run");
    assert_eq!(checkpoint_entities, 1000);

    let checkpoint_line: i64 = checkpoint_connection
        .query_row(
            "SELECT last_processed_line FROM import_checkpoint WHERE id = 1",
            (),
            |row| row.get(0),
        )
        .expect("checkpoint row should exist");
    assert_eq!(checkpoint_line, 1001);

    let resumable_output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&resumable_fixture_path)
        .arg(&sqlite_path)
        .arg("--resume")
        .arg("--checkpoint-every")
        .arg("1000")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        resumable_output.status.success(),
        "wd2sql should succeed when resuming from checkpoint"
    );

    let resumed_connection =
        Connection::open(&sqlite_path).expect("failed to open resumed sqlite output");
    let resumed_entities: i64 = resumed_connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work after resume");
    assert_eq!(resumed_entities, 1099);

    let resumed_checkpoint_line: i64 = resumed_connection
        .query_row(
            "SELECT last_processed_line FROM import_checkpoint WHERE id = 1",
            (),
            |row| row.get(0),
        )
        .expect("checkpoint row should persist after resume");
    assert!(resumed_checkpoint_line > checkpoint_line);

    let _ = fs::remove_file(&failing_fixture_path);
    let _ = fs::remove_file(&resumable_fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_from_compressed_http_url() {
    let base = std::env::temp_dir();
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_http_compressed_{}.db",
        std::process::id()
    ));

    let mut fixtures = HashMap::new();
    fixtures.insert("/latest-all.json.bz2".to_string(), compress_bz2(FIXTURE));
    let (base_url, server_handle) = spawn_http_fixture_server(fixtures, 1);
    let json_url = format!("{base_url}/latest-all.json.bz2");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&json_url)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed when importing from a compressed HTTP URL"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let entity_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(entity_count, 1);

    server_handle
        .join()
        .expect("HTTP fixture server should exit");
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_can_resume_from_compressed_http_checkpoint() {
    let base = std::env::temp_dir();
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_http_checkpoint_{}.db",
        std::process::id()
    ));

    let mut fixtures = HashMap::new();
    fixtures.insert(
        "/failing.json.bz2".to_string(),
        compress_bz2(&fixture_with_parse_error(5, 0)),
    );
    fixtures.insert(
        "/resume.json.bz2".to_string(),
        compress_bz2(&fixture_entities(9)),
    );
    let (base_url, server_handle) = spawn_http_fixture_server(fixtures, 2);
    let failing_url = format!("{base_url}/failing.json.bz2");
    let resumable_url = format!("{base_url}/resume.json.bz2");

    let failing_output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&failing_url)
        .arg(&sqlite_path)
        .arg("--checkpoint-every")
        .arg("5")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        !failing_output.status.success(),
        "wd2sql should fail with parse errors on compressed HTTP input"
    );

    let checkpoint_connection =
        Connection::open(&sqlite_path).expect("failed to open checkpoint sqlite output");
    let checkpoint_entities: i64 = checkpoint_connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work after checkpoint run");
    assert_eq!(checkpoint_entities, 5);

    let checkpoint_line: i64 = checkpoint_connection
        .query_row(
            "SELECT last_processed_line FROM import_checkpoint WHERE id = 1",
            (),
            |row| row.get(0),
        )
        .expect("checkpoint row should exist");
    assert_eq!(checkpoint_line, 6);

    let resumable_output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&resumable_url)
        .arg(&sqlite_path)
        .arg("--resume")
        .arg("--checkpoint-every")
        .arg("5")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        resumable_output.status.success(),
        "wd2sql should resume from compressed HTTP checkpoint"
    );

    let resumed_connection =
        Connection::open(&sqlite_path).expect("failed to open resumed sqlite output");
    let resumed_entities: i64 = resumed_connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work after resume");
    assert_eq!(resumed_entities, 9);

    let resumed_checkpoint_line: i64 = resumed_connection
        .query_row(
            "SELECT last_processed_line FROM import_checkpoint WHERE id = 1",
            (),
            |row| row.get(0),
        )
        .expect("checkpoint row should persist after resume");
    assert!(resumed_checkpoint_line > checkpoint_line);

    server_handle
        .join()
        .expect("HTTP fixture server should exit");
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_parse_error_succeeds_with_allow_errors() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_invalid_json_allowed.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_invalid_json_allowed_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, fixture_with_parse_error(1, 0)).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .arg("--allow-errors")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed with --allow-errors"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Import completed with errors allowed."),
        "expected allow-errors summary: {stdout:?}"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let entity_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(entity_count, 1);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_custom_language_flags() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_localized_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_localized_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE_WITH_LOCALIZED_LABELS)
        .expect("failed to write localized fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .arg("--label-language")
        .arg("de")
        .arg("--text-language")
        .arg("en")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed with custom language flags"
    );
    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");

    let german_label: String = connection
        .query_row("SELECT label FROM meta WHERE id = 2", (), |row| row.get(0))
        .expect("meta label should be queryable");
    assert_eq!(german_label, "Testobjekt");

    let german_description: String = connection
        .query_row("SELECT description FROM meta WHERE id = 2", (), |row| {
            row.get(0)
        })
        .expect("meta description should be queryable");
    assert_eq!(german_description, "Lokalisierte Beschreibung");

    let metadata_options: String = connection
        .query_row("SELECT options FROM schema_metadata", (), |row| row.get(0))
        .expect("schema metadata should be queryable");
    assert!(metadata_options.contains("\"label_language\":\"de\""));
    assert!(metadata_options.contains("\"text_language\":\"en\""));

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_unsupported_wikibase_entity_id_succeeds() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_unsupported_entity_id_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_unsupported_entity_id_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE_WITH_UNSUPPORTED_WIKIBASE_ENTITY_ID)
        .expect("failed to write unsupported-entity-id fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed when a claim contains unsupported wikibase-entityid prefixes"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("0 parse errors"),
        "expected no parse errors in summary: {stdout:?}"
    );
    assert!(
        stdout.contains("rewritten entity-schema IDs"),
        "expected entity-schema rewrite counter in summary: {stdout:?}"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");

    let entity_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(entity_count, 1);

    let entity_claim_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM entity WHERE id = 3 AND property_id = 1000000031 AND entity_id = 3000000339",
            (),
            |row| row.get(0),
        )
        .expect("entity row count query should work");
    assert_eq!(entity_claim_count, 1);

    let unknown_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM unknown", (), |row| row.get(0))
        .expect("unknown row count query should work");
    assert_eq!(unknown_count, 0);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_entity_schema_entity_is_imported_with_encoded_id() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_entity_schema_entity_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_entity_schema_entity_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE_ENTITY_SCHEMA_ENTITY)
        .expect("failed to write entity-schema entity fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed when top-level entities are entity-schema records"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let schema_entity_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE id = 3000000010 AND label = 'EntitySchema 10'",
            (),
            |row| row.get(0),
        )
        .expect("meta row query should work");
    assert_eq!(schema_entity_count, 1);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_quiet_does_not_print_progress_lines() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_quiet_fixture.json");
    let sqlite_path = base.join(format!("wd2sql_tiny_dump_quiet_{}.db", std::process::id()));

    fs::write(&fixture_path, FIXTURE_WITH_TWO_ENTITIES).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .arg("--quiet")
        .output()
        .expect("failed to run wd2sql");

    assert!(
        output.status.success(),
        "wd2sql should succeed in quiet mode"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Import summary:"),
        "summary should still be printed: {stdout:?}"
    );
    assert!(
        !stdout.contains("\u{1B}[2K\r"),
        "quiet mode should suppress progress control-sequence updates: {stdout:?}"
    );
    assert!(
        !stdout.contains("Creating indices..."),
        "quiet mode should suppress routine index creation message: {stdout:?}"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let entity_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(entity_count, 2);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}

#[test]
fn process_tiny_dump_with_progress_every_one_prints_more_updates() {
    let base = std::env::temp_dir();
    let fixture_path = base.join("wd2sql_tiny_dump_progress_every_fixture.json");
    let sqlite_path = base.join(format!(
        "wd2sql_tiny_dump_progress_every_{}.db",
        std::process::id()
    ));

    fs::write(&fixture_path, FIXTURE_WITH_TWO_ENTITIES).expect("failed to write fixture file");

    let output = Command::new(env!("CARGO_BIN_EXE_wd2sql"))
        .arg(&fixture_path)
        .arg(&sqlite_path)
        .arg("--progress-every")
        .arg("1")
        .output()
        .expect("failed to run wd2sql");

    assert!(output.status.success(), "wd2sql should succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("\u{1B}[2K\r1 entities"),
        "expected progress update at 1 entity: {stdout:?}"
    );
    assert!(
        stdout.contains("\u{1B}[2K\r2 entities"),
        "expected final progress update at 2 entities: {stdout:?}"
    );

    let connection = Connection::open(&sqlite_path).expect("failed to open sqlite output");
    let entity_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM meta", (), |row| row.get(0))
        .expect("meta row count query should work");
    assert_eq!(entity_count, 2);

    let _ = fs::remove_file(&fixture_path);
    let _ = fs::remove_file(&sqlite_path);
}
