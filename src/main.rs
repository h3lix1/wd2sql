// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2022  Philipp Emanuel Weidmann <pew@worldwidemann.com>

mod id;
mod value;

use std::{
    fs::File,
    io::{stdin, stdout, BufRead, BufReader, Read, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use bzip2::read::BzDecoder;
use chrono::Utc;
use clap::{Parser, ValueEnum};
use humansize::{format_size, DECIMAL};
use humantime::format_duration;
use lazy_static::lazy_static;
use rusqlite::{Connection, Statement};
use serde_json::{Number, Value as JsonValue};
use wikidata::{Entity, Lang, Rank, SiteName, WikiId};

use crate::id::{e_id, l_id, p_id, q_id};
use crate::value::{IndexingStrategy, PreparedValueStatements, Value, VALUE_TYPES};

#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static ALLOCATOR: jemallocator::Jemalloc = jemallocator::Jemalloc;

lazy_static! {
    static ref ENGLISH: Lang = Lang("en".to_owned());
}

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "Transform Wikidata JSON dumps into a compact SQLite database",
    long_about = "Convert Wikidata JSON dump data into SQLite with explicit operational tradeoffs.\n\n\
The default mode (`--durability fast`) is optimized for throughput and is best for short, reliable runs.\n`--durability safe` enables stronger crash-recovery guarantees and should be used when DB integrity matters more than speed.\n\n\
Failure handling defaults to fail-fast: any parse/store/transaction/index error causes a non-zero exit code.\nUse `--allow-errors` to continue on recoverable import issues.\n\n\
Recommended usage patterns:\n- `--durability fast --progress-every 10000` for standard full-import runs.\n- `--durability safe` for pipeline stages that require restart-safe persistence.\n- `https://dumps.wikimedia.org/.../latest-all.json.bz2` can be used directly as the input source."
)]
struct Arguments {
    /// Input Wikidata JSON file, `.json.bz2` file, HTTP(S) URL, or `-` to read from stdin.
    json_file: String,

    /// Output SQLite path. The target file must not already exist.
    sqlite_file: String,

    /// Continue the import if a parse/store/transaction/index error occurs.
    /// This returns success even when errors were recorded.
    #[arg(long)]
    allow_errors: bool,

    /// Select SQLite durability/throughput tradeoff.
    /// `fast`: synchronous=OFF, journal_mode=OFF.\n`safe`: synchronous=FULL, journal_mode=WAL.
    #[arg(long, default_value = "fast", value_enum)]
    durability: DurabilityMode,

    /// Persist progress every N successfully imported entities so imports can resume from that checkpoint.
    #[arg(long, default_value = "1000", value_name = "ENTITIES")]
    checkpoint_every: usize,

    /// Resume import into an existing checkpointed database instead of creating a new file.
    /// For HTTP input, this replays from the start and skips checkpointed lines.
    #[arg(long)]
    resume: bool,

    /// Suppress periodic progress output, while still printing the final summary.
    #[arg(long)]
    quiet: bool,

    /// Print a progress line every N processed entities (set to 0 to disable).
    /// The default matches the commit batch size (1000 entities).
    #[arg(long, default_value = "1000", value_name = "ENTITIES")]
    progress_every: usize,

    /// Language code used for entity labels and descriptions.
    #[arg(long, default_value = "en", value_name = "LANG")]
    label_language: String,

    /// Language code used for multilingual claim text.
    #[arg(long, default_value = "en", value_name = "LANG")]
    text_language: String,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
#[value(rename_all = "lowercase")]
enum DurabilityMode {
    Fast,
    Safe,
}

impl std::fmt::Display for DurabilityMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fast => write!(f, "fast"),
            Self::Safe => write!(f, "safe"),
        }
    }
}

impl DurabilityMode {
    fn batch_size(&self) -> usize {
        1000
    }

    fn apply_pragmas(self, connection: &Connection) -> rusqlite::Result<()> {
        match self {
            Self::Fast => {
                connection.pragma_update(None, "synchronous", "OFF")?;
                connection.pragma_update(None, "journal_mode", "OFF")?;
            }
            Self::Safe => {
                connection.pragma_update(None, "synchronous", "FULL")?;
                connection.pragma_update(None, "journal_mode", "WAL")?;
            }
        }

        Ok(())
    }
}

const SCHEMA_VERSION: i64 = 3;

fn create_schema_metadata(
    connection: &Connection,
    durability: DurabilityMode,
    index_strategy: IndexingStrategy,
    label_language: &Lang,
    text_language: &Lang,
    checkpoint_every: usize,
) -> rusqlite::Result<()> {
    let escaped_label_language = json_escape(&label_language.0);
    let escaped_text_language = json_escape(&text_language.0);
    connection.execute_batch(
        "
        CREATE TABLE schema_metadata (
            schema_version INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            durability_mode TEXT NOT NULL,
            index_strategy TEXT NOT NULL,
            options TEXT NOT NULL
        );",
    )?;

    let created_at = Utc::now().to_rfc3339();
    let options = format!(
        "{{\"durability\":\"{}\",\"index_strategy\":\"{}\",\"batch_size\":{},\"checkpoint_every\":{},\"label_language\":\"{}\",\"text_language\":\"{}\"}}",
        durability,
        index_strategy,
        durability.batch_size(),
        checkpoint_every,
        escaped_label_language,
        escaped_text_language,
    );

    connection.execute(
        "
        INSERT INTO schema_metadata (
            schema_version, created_at, durability_mode, index_strategy, options
        )
        VALUES (?1, ?2, ?3, ?4, ?5);",
        (
            SCHEMA_VERSION,
            created_at,
            durability.to_string(),
            index_strategy.to_string(),
            options,
        ),
    )?;

    Ok(())
}

fn json_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());

    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\"' => escaped.push_str("\\\""),
            _ => escaped.push(ch),
        }
    }

    escaped
}

fn is_multiple(value: usize, divisor: usize) -> bool {
    value.checked_rem(divisor) == Some(0)
}

fn is_http_source(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://")
}

fn open_input_reader(json_file: &str) -> Result<Box<dyn Read>, String> {
    if json_file == "-" {
        return Ok(Box::new(stdin()));
    }

    if is_http_source(json_file) {
        let response = reqwest::blocking::get(json_file)
            .map_err(|error| format!("Error opening HTTP source '{}': {}", json_file, error))?
            .error_for_status()
            .map_err(|error| format!("Error opening HTTP source '{}': {}", json_file, error))?;

        if json_file.ends_with(".bz2") {
            return Ok(Box::new(BzDecoder::new(response)));
        }

        return Ok(Box::new(response));
    }

    let file = File::open(json_file)
        .map_err(|error| format!("Error opening JSON file '{}': {}", json_file, error))?;
    if json_file.ends_with(".bz2") {
        Ok(Box::new(BzDecoder::new(file)))
    } else {
        Ok(Box::new(file))
    }
}

#[derive(Default)]
struct CheckpointState {
    last_processed_line: usize,
    entities_processed: usize,
    processed_bytes: usize,
}

#[derive(Default)]
struct ImportErrorCounts {
    parse: usize,
    store: usize,
    transaction: usize,
    index: usize,
    skipped_multilingual: usize,
    normalized_entity_schema_ids: usize,
}

impl ImportErrorCounts {
    fn total(&self) -> usize {
        self.parse + self.store + self.transaction + self.index
    }

    fn has_errors(&self) -> bool {
        self.total() > 0
    }
}

fn create_tables(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "
        CREATE TABLE meta (id INTEGER NOT NULL, label TEXT, description TEXT);
        CREATE TABLE sitelinks (id INTEGER NOT NULL, sitename TEXT NOT NULL, title TEXT NOT NULL);
        ",
    )?;

    for value_type in VALUE_TYPES.iter() {
        value_type.create_table(connection)?;
    }

    Ok(())
}

fn create_indices(
    connection: &Connection,
    index_strategy: IndexingStrategy,
) -> rusqlite::Result<()> {
    index_strategy.create_indices(connection, "meta")?;
    index_strategy.create_indices(connection, "sitelinks")?;

    for value_type in VALUE_TYPES.iter() {
        value_type.create_indices(connection, index_strategy)?;
    }

    Ok(())
}

fn create_checkpoint_table(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "
        CREATE TABLE import_checkpoint (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            last_processed_line INTEGER NOT NULL,
            entities_processed INTEGER NOT NULL,
            processed_bytes INTEGER NOT NULL,
            updated_at TEXT NOT NULL
        );",
    )?;

    connection.execute(
        "
        INSERT INTO import_checkpoint (
            id, last_processed_line, entities_processed, processed_bytes, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(id) DO NOTHING
        ",
        (1, 0usize, 0usize, 0usize, Utc::now().to_rfc3339()),
    )?;

    Ok(())
}

fn load_checkpoint_state(connection: &Connection) -> rusqlite::Result<Option<CheckpointState>> {
    let mut statement = connection.prepare(
        "SELECT last_processed_line, entities_processed, processed_bytes
         FROM import_checkpoint
         WHERE id = 1",
    )?;

    match statement.query_row((), |row| {
        Ok(CheckpointState {
            last_processed_line: row.get(0)?,
            entities_processed: row.get(1)?,
            processed_bytes: row.get(2)?,
        })
    }) {
        Ok(state) => Ok(Some(state)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_checkpoint_state(
    connection: &Connection,
    state: &CheckpointState,
) -> rusqlite::Result<()> {
    connection.execute(
        "
        UPDATE import_checkpoint
        SET last_processed_line = ?1,
            entities_processed = ?2,
            processed_bytes = ?3,
            updated_at = ?4
        WHERE id = 1",
        (
            state.last_processed_line,
            state.entities_processed,
            state.processed_bytes,
            Utc::now().to_rfc3339(),
        ),
    )?;

    Ok(())
}

fn parse_entity_schema_id(id: &str) -> Option<u64> {
    id.strip_prefix('E')?.parse().ok()
}

fn entity_schema_proxy_qid(schema_id: u64) -> u64 {
    e_id(schema_id)
}

fn rewrite_entity_schema_snak_value(snak: &mut JsonValue) -> bool {
    if snak.get("snaktype").and_then(JsonValue::as_str) != Some("value") {
        return false;
    }
    if snak
        .get("datavalue")
        .and_then(|data| data.get("type"))
        .and_then(JsonValue::as_str)
        != Some("wikibase-entityid")
    {
        return false;
    }

    let id = match snak
        .get("datavalue")
        .and_then(|data| data.get("value"))
        .and_then(|value| value.get("id"))
        .and_then(JsonValue::as_str)
    {
        Some(id) => id,
        None => return false,
    };
    let schema_id = match parse_entity_schema_id(id) {
        Some(schema_id) => schema_id,
        None => return false,
    };
    let proxy_qid = entity_schema_proxy_qid(schema_id);
    let proxy_qid_text = format!("Q{}", proxy_qid);

    let datavalue_value = match snak
        .get_mut("datavalue")
        .and_then(|data| data.get_mut("value"))
        .and_then(JsonValue::as_object_mut)
    {
        Some(datavalue_value) => datavalue_value,
        None => return false,
    };

    datavalue_value.insert("id".to_owned(), JsonValue::String(proxy_qid_text));
    datavalue_value.insert(
        "entity-type".to_owned(),
        JsonValue::String("item".to_owned()),
    );
    datavalue_value.insert(
        "numeric-id".to_owned(),
        JsonValue::Number(Number::from(proxy_qid)),
    );

    true
}

fn rewrite_entity_schema_ids_in_entity_json(entity_json: &mut JsonValue) -> usize {
    let mut rewritten_count = 0;

    if entity_json.get("type").and_then(JsonValue::as_str) == Some("entity-schema") {
        let maybe_schema_id = entity_json
            .get("id")
            .and_then(JsonValue::as_str)
            .and_then(parse_entity_schema_id);
        if let Some(schema_id) = maybe_schema_id {
            let proxy_qid = entity_schema_proxy_qid(schema_id);
            let proxy_qid_text = format!("Q{}", proxy_qid);
            if let Some(entity_object) = entity_json.as_object_mut() {
                entity_object.insert("id".to_owned(), JsonValue::String(proxy_qid_text));
                entity_object.insert("type".to_owned(), JsonValue::String("item".to_owned()));
                rewritten_count += 1;
            }
        }
    }

    let claims = match entity_json
        .get_mut("claims")
        .and_then(JsonValue::as_object_mut)
    {
        Some(claims) => claims,
        None => return rewritten_count,
    };

    for claim_list in claims.values_mut() {
        let claim_array = match claim_list.as_array_mut() {
            Some(claim_array) => claim_array,
            None => continue,
        };

        for claim in claim_array.iter_mut() {
            if let Some(mainsnak) = claim.get_mut("mainsnak") {
                if rewrite_entity_schema_snak_value(mainsnak) {
                    rewritten_count += 1;
                }
            }

            if let Some(qualifiers) = claim
                .get_mut("qualifiers")
                .and_then(JsonValue::as_object_mut)
            {
                for qualifier_list in qualifiers.values_mut() {
                    let qualifier_array = match qualifier_list.as_array_mut() {
                        Some(qualifier_array) => qualifier_array,
                        None => continue,
                    };

                    for qualifier in qualifier_array.iter_mut() {
                        if rewrite_entity_schema_snak_value(qualifier) {
                            rewritten_count += 1;
                        }
                    }
                }
            }

            if let Some(references) = claim
                .get_mut("references")
                .and_then(JsonValue::as_array_mut)
            {
                for reference in references.iter_mut() {
                    if let Some(snaks) = reference
                        .get_mut("snaks")
                        .and_then(JsonValue::as_object_mut)
                    {
                        for snak_list in snaks.values_mut() {
                            let snak_array = match snak_list.as_array_mut() {
                                Some(snak_array) => snak_array,
                                None => continue,
                            };

                            for snak in snak_array.iter_mut() {
                                if rewrite_entity_schema_snak_value(snak) {
                                    rewritten_count += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    rewritten_count
}

#[derive(Debug)]
enum StoreEntityError {
    Sqlite(rusqlite::Error),
    UnsupportedEntityId(WikiId),
}

impl From<rusqlite::Error> for StoreEntityError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl std::fmt::Display for StoreEntityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(error) => write!(f, "{}", error),
            Self::UnsupportedEntityId(id) => write!(f, "unsupported entity ID type: {:?}", id),
        }
    }
}

impl std::error::Error for StoreEntityError {}

fn entity_id_to_u64(id: WikiId) -> Result<u64, StoreEntityError> {
    use WikiId::*;

    match id {
        EntityId(id) => Ok(q_id(id)),
        PropertyId(id) => Ok(p_id(id)),
        LexemeId(id) => Ok(l_id(id)),
        unsupported => Err(StoreEntityError::UnsupportedEntityId(unsupported)),
    }
}

fn store_entity(
    meta_statement: &mut Statement,
    prepared_value_statements: &mut PreparedValueStatements<'_>,
    entity: Entity,
    skipped_multilingual: &mut usize,
    label_language: &Lang,
    text_language: &Lang,
) -> Result<(), StoreEntityError> {
    let id = entity_id_to_u64(entity.id)?;

    meta_statement.execute((
        id,
        entity.labels.get(label_language),
        entity.descriptions.get(label_language),
    ))?;

    for (pid, claim_value) in entity.claims {
        if claim_value.rank != Rank::Deprecated {
            let value = match Value::from_claim_value_data(claim_value.data, text_language) {
                Some(value) => value,
                None => {
                    *skipped_multilingual += 1;
                    continue;
                }
            };

            value.store(prepared_value_statements, id, p_id(pid))?;
        }
    }

    for (site_name, sitelink_value) in entity.sitelinks {
        let SiteName(name) = site_name;
        prepared_value_statements.store_sitelink(id, &name, &sitelink_value.title)?;
    }

    Ok(())
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let checkpoint_every = arguments.checkpoint_every;
    let source_is_http = is_http_source(&arguments.json_file);

    if checkpoint_every == 0 {
        eprintln!("--checkpoint-every must be at least 1");
        return ExitCode::FAILURE;
    }

    if arguments.resume {
        if !Path::new(&arguments.sqlite_file).exists() {
            eprintln!(
                "The database '{}' does not exist. Use --resume only with an existing checkpointed database.",
                arguments.sqlite_file,
            );
            return ExitCode::FAILURE;
        }
    } else if Path::new(&arguments.sqlite_file).exists() {
        eprintln!(
            "The database '{}' already exists. Updating an existing database is not supported. Choose a new filename for the database.",
            arguments.sqlite_file,
        );
        return ExitCode::FAILURE;
    }

    let start_time = Instant::now();
    let print_progress = |entity_count, byte_count, finished| {
        print!(
            "\x1B[2K\r{} entities, {} processed in {}{}",
            entity_count,
            format_size(byte_count, DECIMAL),
            format_duration(Duration::new(start_time.elapsed().as_secs(), 0)),
            ".".repeat(if finished { 1 } else { 3 }),
        );

        let _ = stdout().flush();
    };

    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));

    let connection = match Connection::open(&arguments.sqlite_file) {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!(
                "Error opening SQLite database '{}': {}",
                arguments.sqlite_file, error,
            );
            return ExitCode::FAILURE;
        }
    };

    let durability = arguments.durability;
    let label_language = Lang(arguments.label_language);
    let text_language = Lang(arguments.text_language);
    let index_strategy = IndexingStrategy::Lean;

    let mut import_checkpoint = CheckpointState::default();

    if let Err(error) = durability.apply_pragmas(&connection) {
        eprintln!("Error applying durability settings: {}", error);
        return ExitCode::FAILURE;
    }

    if arguments.resume {
        match load_checkpoint_state(&connection) {
            Ok(Some(state)) => {
                import_checkpoint = state;
            }
            Ok(None) => {
                eprintln!(
                    "The database '{}' has no checkpoint state. Run a non-resume import first to create resume state.",
                    arguments.sqlite_file,
                );
                return ExitCode::FAILURE;
            }
            Err(error) => {
                eprintln!(
                    "Error reading checkpoint state from '{}': {}",
                    arguments.sqlite_file, error
                );
                return ExitCode::FAILURE;
            }
        }
    } else {
        if let Err(error) = create_tables(&connection) {
            eprintln!("Error creating tables: {}", error);
            return ExitCode::FAILURE;
        }

        if let Err(error) = create_schema_metadata(
            &connection,
            durability,
            index_strategy,
            &label_language,
            &text_language,
            checkpoint_every,
        ) {
            eprintln!("Error creating schema metadata table: {}", error);
            return ExitCode::FAILURE;
        }

        if let Err(error) = create_checkpoint_table(&connection) {
            eprintln!("Error creating checkpoint table: {}", error);
            return ExitCode::FAILURE;
        }
    }

    if arguments.resume
        && source_is_http
        && import_checkpoint.last_processed_line > 0
        && !arguments.quiet
    {
        println!(
            "Resume mode on HTTP input replays and skips {} lines before new processing.",
            import_checkpoint.last_processed_line
        );
    }

    let reader = match open_input_reader(&arguments.json_file) {
        Ok(reader) => reader,
        Err(error) => {
            eprintln!("{}", error);
            return ExitCode::FAILURE;
        }
    };
    let reader = BufReader::new(reader);

    if let Err(error) = connection.execute_batch("BEGIN TRANSACTION;") {
        eprintln!("Error starting transaction: {}", error);
        return ExitCode::FAILURE;
    }

    let mut line_number = import_checkpoint.last_processed_line;
    let mut entity_count = import_checkpoint.entities_processed;
    let mut byte_count = import_checkpoint.processed_bytes;
    let mut checkpoint_line = import_checkpoint.last_processed_line;
    let mut errors = ImportErrorCounts::default();
    let mut import_failed = false;
    let mut meta_statement =
        match connection.prepare("INSERT INTO meta (id, label, description) VALUES (?1, ?2, ?3)") {
            Ok(statement) => statement,
            Err(error) => {
                eprintln!("Error preparing meta statement: {}", error);
                return ExitCode::FAILURE;
            }
        };
    let mut prepared_value_statements = match PreparedValueStatements::prepare(&connection) {
        Ok(statements) => statements,
        Err(error) => {
            eprintln!("Error preparing value statements: {}", error);
            return ExitCode::FAILURE;
        }
    };

    let progress_every = arguments.progress_every;
    let is_quiet = arguments.quiet;

    let mut lines = if arguments.resume {
        Box::new(reader.lines().skip(import_checkpoint.last_processed_line))
            as Box<dyn Iterator<Item = std::io::Result<String>>>
    } else {
        Box::new(reader.lines()) as Box<dyn Iterator<Item = std::io::Result<String>>>
    };

    for line in lines.by_ref() {
        line_number += 1;

        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("\nError reading line {}: {}", line_number, error);
                errors.parse += 1;
                continue;
            }
        };

        let mut line = line.into_bytes();
        let line_length = line.len();
        byte_count += line_length;

        // Skip array delimiters at beginning and end of dump.
        if line.is_empty() || line == b"[" || line == b"]" {
            continue;
        }

        // Remove trailing comma.
        if line.ends_with(b",") {
            line.pop();
        }

        let mut value: JsonValue = match simd_json::from_slice(&mut line) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("\nError parsing JSON at line {}: {}", line_number, error);
                errors.parse += 1;
                continue;
            }
        };

        errors.normalized_entity_schema_ids += rewrite_entity_schema_ids_in_entity_json(&mut value);

        let entity = match Entity::from_json(value) {
            Ok(entity) => entity,
            Err(error) => {
                eprintln!(
                    "\nError parsing entity from JSON at line {}: {:?}",
                    line_number, error,
                );
                errors.parse += 1;
                continue;
            }
        };

        if let Err(error) = store_entity(
            &mut meta_statement,
            &mut prepared_value_statements,
            entity,
            &mut errors.skipped_multilingual,
            &label_language,
            &text_language,
        ) {
            eprintln!("\nError storing entity at line {}: {}", line_number, error);
            errors.store += 1;
        }

        entity_count += 1;
        checkpoint_line = line_number;

        if !is_quiet && progress_every > 0 && is_multiple(entity_count, progress_every) {
            print_progress(entity_count, byte_count, false);
        }

        if is_multiple(entity_count, checkpoint_every) {
            if let Err(error) = connection.execute_batch(
                "
                END TRANSACTION;
                BEGIN TRANSACTION;
                ",
            ) {
                eprintln!(
                    "\nError committing transaction at line {}: {}",
                    line_number, error,
                );
                errors.transaction += 1;
                if !arguments.allow_errors {
                    import_failed = true;
                    break;
                }
            }

            let checkpoint_state = CheckpointState {
                last_processed_line: checkpoint_line,
                entities_processed: entity_count,
                processed_bytes: byte_count,
            };

            if let Err(error) = write_checkpoint_state(&connection, &checkpoint_state) {
                eprintln!(
                    "\nError writing checkpoint state at line {}: {}",
                    line_number, error,
                );
                errors.transaction += 1;
                if !arguments.allow_errors {
                    import_failed = true;
                    break;
                }
            }
        }

        if import_failed {
            break;
        }
    }

    if let Err(error) = connection.execute_batch("END TRANSACTION;") {
        eprintln!("\nError committing transaction: {}", error);
        errors.transaction += 1;
        import_failed = true;
    }

    let checkpoint_state = CheckpointState {
        last_processed_line: checkpoint_line,
        entities_processed: entity_count,
        processed_bytes: byte_count,
    };
    if let Err(error) = write_checkpoint_state(&connection, &checkpoint_state) {
        eprintln!(
            "\nError writing final checkpoint state at line {}: {}",
            line_number, error,
        );
        errors.transaction += 1;
        import_failed = true;
    }

    if !is_quiet {
        print_progress(entity_count, byte_count, true);
    }

    if !is_quiet {
        println!("\nCreating indices...");
    }

    if let Err(error) = create_indices(&connection, index_strategy) {
        eprintln!("Error creating indices: {}", error);
        errors.index += 1;
        import_failed = true;
    }

    println!(
        "\nImport summary: {} entities, {} parse errors, {} store errors, {} transaction errors, {} index errors, {} skipped multilingual-value claims (no text in language {}), {} rewritten entity-schema IDs, schema v{}, mode {}, index strategy {}, labels {}, text {}",
        entity_count,
        errors.parse,
        errors.store,
        errors.transaction,
        errors.index,
        errors.skipped_multilingual,
        text_language.0,
        errors.normalized_entity_schema_ids,
        SCHEMA_VERSION,
        durability,
        index_strategy,
        label_language.0,
        text_language.0,
    );

    if !arguments.allow_errors && import_failed {
        println!("Import completed with transaction/index errors. Exiting with failure.");
        println!("Finished.");
        return ExitCode::FAILURE;
    }

    if !arguments.allow_errors {
        if errors.has_errors() {
            println!("Import completed with errors. Exiting with failure.");
            return ExitCode::FAILURE;
        }

        println!("Import completed successfully.");
    } else if errors.has_errors() {
        println!("Import completed with errors allowed.");
    } else {
        println!("Import completed successfully.");
    }

    println!("Finished.");

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use wikidata::{Lid, Pid, Qid};

    #[test]
    fn maps_supported_entity_ids() {
        assert_eq!(
            entity_id_to_u64(WikiId::EntityId(Qid(42))).expect("item ID should be supported"),
            42
        );
        assert_eq!(
            entity_id_to_u64(WikiId::PropertyId(Pid(31))).expect("property ID should be supported"),
            1_000_000_031
        );
        assert_eq!(
            entity_id_to_u64(WikiId::LexemeId(Lid(7))).expect("lexeme ID should be supported"),
            2_000_000_007
        );
    }
}
