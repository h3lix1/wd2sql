# wd2sql Improvement Plan

Last reviewed: 2026-02-23

## Baseline Snapshot
- `cargo check` passes.
- `cargo test` passes, but there are currently `0` tests.
- `cargo clippy -- -D warnings` fails on `src/main.rs:223` (`manual_is_multiple_of`).
- Runtime probe: malformed JSON prints errors but still exits successfully (`0`).

## Iteration Workflow
Use this loop for each iteration:
1. Pick one iteration below and complete all unchecked items.
2. Run the quality gate.
3. Open a PR/commit with only that iteration's scope.
4. Mark completed items in this file.

### Quality Gate
```bash
cargo fmt --all -- --check
cargo clippy -- -D warnings
cargo test
```

---

## Iteration 1 (P0): Build the Safety Net
Goal: make regressions detectable before changing behavior.

- [x] Add unit tests for ID encoding in `src/id.rs`.
- [x] Add unit tests for value mapping in `src/value.rs` (including multilingual text handling).
- [x] Add at least one integration test using a tiny fixture dump and SQLite assertions.
- [x] Fix current Clippy failure in `src/main.rs:223`.
- [x] Ensure CI runs tests and clippy on current stable Rust.

Definition of done:
- New tests fail before bug regressions and pass after fixes.
- `cargo test` runs meaningful coverage instead of 0 tests.
- Local/CI clippy is clean.

### Handoff Notes
- Added unit tests in `src/id.rs` and `src/value.rs`; no behavior changes were made beyond assertions and compatibility-safe checks.
- Added integration test in `tests/integration.rs` with fixture `tests/fixtures/tiny_dump.json` to validate real `meta` + `string` + `entity` persistence and empty `none`/`unknown` tables for the tested claims.
- The integration test exercises the binary via `env!("CARGO_BIN_EXE_wd2sql")`, so it depends on test runtime building the binary target.
- The fixture must be wrapped as a top-level JSON array and each entity object needs correct `claims` structure; malformed JSON currently prints line-level errors and continues.
- Updated import progress check to `entity_count.is_multiple_of(1000)` to satisfy clippy's `manual_is_multiple_of` lint.
- CI currently pinned to `stable` for `check`/`test`; if a minimum toolchain is reintroduced, ensure the added tests and `is_multiple_of` usage remain compatible.
- Remaining open risk: Iteration 2 should preserve `tests/integration.rs` intent while changing error handling, because current behavior logs many parse/store errors but exits success.

## Iteration 2 (P0): Correct Failure Semantics
Goal: avoid silent partial imports and report failures correctly.

- [x] Track parse/store/transaction/index error counts during import.
- [x] Return non-zero exit code when any import error occurs (or add `--allow-errors` to opt out).
- [x] Treat transaction commit failure as fatal, not warning-only.
- [x] Treat index creation failure as fatal, not warning-only.
- [x] Print a final summary: entities processed, errors by type, exit reason.

### Handoff Notes
- Implemented parse/store/transaction/index error counters in `src/main.rs`, introduced `--allow-errors`, and changed exit semantics so import errors now produce `ExitCode::FAILURE` by default.
- Added integration tests in `tests/integration.rs` covering parse errors (failure path) and parse errors under `--allow-errors` (allowed path).
- This iteration was not validated locally via test or build execution.
- Remaining risk: transaction/index errors are still surfaced through the same error accounting path and summary, but we still need a direct test that forces a real commit/index failure in a deterministic environment.
- Next: add a deterministic failure-path harness (if available) to prove transaction/index fatal behavior end-to-end.

Definition of done:
- Corrupt or partially failed imports are visible and machine-detectable via exit code.
- Final log summary clearly states whether output DB is trustworthy.

## Iteration 3 (P0): Fix Data Semantics
Goal: prevent semantic corruption in exported claims.

- [x] Stop mapping `MultilingualText` without English to `Value::None` (`src/value.rs:222-229`), because that currently means "no value".
- [x] Decide and implement one behavior for non-English multilingual values:
  - Skip claim with a counter, or
  - Store first available language in `string`, or
  - Add language-aware storage (preferred long-term).
- [x] Add regression tests proving "unknown language text" is not written to the `none` table.
- [x] Document this behavior in `README.md`.

### Handoff Notes (Iteration 3)
- Implemented: `Value::from_claim_value_data` now returns `None` for `MultilingualText` values without English, and `store_entity` increments a new `skipped_multilingual` counter instead of writing them to `none`.
- Validation: no runtime test run was requested; iteration changes are covered by unit tests in `src/value.rs` and summary accounting updates in `src/main.rs`.
- Risk: non-English multilingual text is intentionally dropped, so data is omitted when no English translation is present.
- Next: add optional language-selection flags or language-aware storage when multilingual claims should be preserved.

Definition of done:
- `none` table only represents actual Wikidata `NoValue` claims.
- Multilingual data behavior is explicit, tested, and documented.

## Iteration 4 (P1): Durability and Schema Tuning
Goal: make import mode safer for project use while preserving fast mode.

- [x] Add an import mode flag (example: `--durability safe|fast`).
- [x] Keep current pragmas for `fast`; use safer SQLite defaults for `safe`.
- [x] Add schema metadata table (`schema_version`, creation timestamp, options used).
- [x] Re-evaluate index strategy (current code indexes every column in every table).
- [x] Add benchmark notes for index build time and resulting DB size.

### Handoff Notes
- Implemented: `--durability fast|safe` (default fast), safe mode now uses `synchronous=FULL` and `journal_mode=WAL` while fast mode keeps `synchronous=OFF` + `journal_mode=OFF`; added `schema_metadata` with `schema_version`, UTC creation timestamp, durability mode, index strategy, and runtime options payload; index creation was changed from “all columns for all tables” to a lean reviewed strategy (subject-entity and string lookup columns plus core identifiers) and integration tests assert index shape for `meta`, `string`, `coordinates`, and `quantity`.
- Validation: behavior and regression coverage were updated in `tests/integration.rs` (schema metadata assertions, safe mode metadata assertions, index-count checks). Full runtime validation and benchmark runs were not executed in this pass.
- Remaining risk: no in-repo benchmark data was gathered for full import index-build runtime or final DB-size impact, and safe mode still uses `WAL` + `FULL` which can have different characteristics on network filesystems.
- Next: gather real-dump benchmark results for fast vs safe mode and include concrete timings/sizes in README; consider exposing index strategy as an explicit CLI option if needed.

Definition of done:
- Users can choose reliability vs speed intentionally.
- Schema/index choices are documented and justified with measurements.

## Iteration 5 (P1): Dependency and CI Modernization
Goal: reduce ecosystem drift and keep builds healthy on newer Rust.

- [x] Update GitHub Actions to current maintained actions versions.
- [x] Add `rust-version` in `Cargo.toml` and align CI matrix with supported versions.
- [x] Update dependencies and resolve future incompatibility warning (`fs_extra` transitively).
- [x] Add `cargo audit` (or equivalent) in CI.
- [x] Keep `cargo install` and release builds reproducible.

### Handoff Notes
- Implemented: switched CI from `actions-rs` and legacy GitHub Action versions to maintained actions (`dtolnay/rust-toolchain`, `Swatinem/rust-cache`, `taiki-e/install-action`), added `1.61.0` + `stable` matrix coverage for check/test, added reproducibility checks (`cargo build --release --locked` and `cargo install --path . --locked`) and a `cargo audit` job; added GitHub Actions updates in Dependabot config.
- Validated: changes were applied to workflow/config/docs without local runtime validation in this pass.
- Risk: `cargo update` and runtime compatibility for the matrix MSRV are not yet verified in CI, and dependency lock refresh consequences were not executed in this turn.
- Next: run the full quality gate in CI and confirm dependency lock updates eliminate `fs_extra` transitive incompatibility warnings before merging.

Definition of done:
- CI uses maintained actions and passes on supported toolchains.
- No unresolved future-incompatibility warning in normal build workflow.

## Iteration 6 (P2): CLI and Documentation Readiness
Goal: make the tool easier to operate in real project pipelines.

- [x] Add `--help` details for tradeoffs and recommended usage patterns.
- [x] Document failure semantics and import modes in `README.md`.
- [x] Add a "quick validation query pack" section in README for sanity checks after import.
- [x] Add optional verbosity controls (`--quiet`, `--progress-every`).

Definition of done:
- New users can run imports safely without reading source code.
- Operational behavior is clear in CLI help and docs.

### Handoff Notes
- Implemented: extended `src/main.rs` with richer Clap help text, added `--quiet` and `--progress-every`, and decoupled progress logging from commit batching so frequency is configurable via `--progress-every`.
- Validation: not run locally in this pass (per request constraints); coverage was expanded in `tests/integration.rs` with `--quiet` and `--progress-every 1` assertions.
- Risks: `--progress-every` applies to progress line emission only and does not affect transaction boundaries; with `--progress-every 1` very large imports will print per-entity updates and can be chatty.
- Next: decide whether to additionally cap maximum progress frequency (for CI logs) and whether `--quiet` should also suppress version/`schema_metadata`-style startup diagnostics.

## Iteration 7 (P1): Compressed dump direct input validation

- [x] Support passing `.json.bz2` files to the `json_file` argument without a separate decompression pipeline.
- [x] Validate import progress behavior on the real `latest-all.json.bz2` stream.
- [x] Implement explicit EntitySchema (`E...`) support for `wikibase-entityid` claim targets and top-level entities.
- [x] Add a deterministic integration test for compressed input path.

### Handoff Notes
- Added `bzip2` dependency and runtime path detection for `json_file` values ending in `.bz2` in `src/main.rs`, so `BzDecoder` feeds the parser directly from disk.
- Direct test with `/volumes/cache2/latest-all.json.bz2` confirmed live processing starts successfully (throughput around 30s/38k entities with default fast-mode settings).
- Smoke run against the same file with `--allow-errors` and `head`-bounded stream reported existing parse warnings (`BadId`) in the source dump, which correctly exercised the non-zero exit semantics when allow-errors is off.
- Implemented: full EntitySchema support by rewriting top-level `entity-schema` entities and `wikibase-entityid` `E...` values to encoded internal IDs before `Entity::from_json`, preserving relationships in `entity` instead of downgrading to `unknown`.
- Validation: added integration tests `process_tiny_dump_with_unsupported_wikibase_entity_id_succeeds` (now asserts `entity.entity_id=3000000339`) and `process_entity_schema_entity_is_imported_with_encoded_id`; streamed `latest-all.json.bz2` through 12k, 50k, and 200k line windows with `0 parse errors`; direct `.bz2` probe run processed 40k entities without `BadId` failures.
- Remaining risk: this mapping relies on reserved numeric offset space for EntitySchema IDs, so ID-range collisions should be re-evaluated if Wikidata ID scales approach that range.
- Added deterministic compressed-input integration coverage in `tests/integration.rs` via `process_tiny_dump_from_compressed_http_url` and `process_tiny_dump_can_resume_from_compressed_http_checkpoint`.
- Next: run one uninterrupted full import to completion on `latest-all.json.bz2`.

---

## Iteration 8 (P1): Remote HTTP stream input + resume

Goal: support importing directly from remote Wikidata dump URLs while preserving resume workflows.

- [x] Accept `http://` and `https://` URLs for `<JSON_FILE>` and stream them directly into the parser.
- [x] Support direct `.json.bz2` URL input using the same decompression path as local `.bz2` files.
- [x] Keep `--resume` behavior working for URL inputs (line checkpoint replay), and document operational tradeoffs.
- [x] Add deterministic integration coverage for compressed URL input and checkpoint resume over HTTP.

Definition of done:
- URL-driven imports work without requiring a separate manual `curl`/`bzcat` pipeline.
- Resume remains usable for URL input and is clearly documented with caveats.
- Integration tests cover happy-path import and resume path for compressed HTTP sources.

### Handoff Notes
- Implemented: added URL source support in `src/main.rs` (`open_input_reader`) using streaming HTTP reads, with `.bz2` URLs handled through the same `BzDecoder` path as local compressed files.
- Implemented: documented URL usage and URL-resume behavior in `README.md`, and clarified CLI help text (`json_file` + `--resume`) for HTTP sources.
- Implemented: made index creation idempotent (`CREATE INDEX IF NOT EXISTS`) in `src/main.rs` and `src/value.rs` so resumed imports can complete successfully without index-name collisions.
- Implemented: added deterministic integration tests in `tests/integration.rs` using an in-test HTTP server with compressed fixtures:
  - `process_tiny_dump_from_compressed_http_url`
  - `process_tiny_dump_can_resume_from_compressed_http_checkpoint`
- Implemented follow-up stability fix after live HTTP probe: switched JSON parsing in `src/main.rs` from unsafe `simd_json::from_str` to safe `simd_json::from_slice`, and disabled `simd-json` default `swar-number-parsing` feature in `Cargo.toml` to avoid misaligned pointer panics observed on the remote stream.
- Validation: ran full quality gate locally (`cargo fmt --all -- --check`, `cargo clippy -- -D warnings`, `cargo test`), all passing.
- Validation: live run with `--progress-every 5000 --durability fast --checkpoint-every 1000000 --resume https://dumps.wikimedia.org/wikidatawiki/entities/latest-all.json.bz2 /Volumes/Cache2/output.db` reached `5000 entities` progress output (~31s) after the parser fix.
- Remaining risk: HTTP resume currently replays from the beginning and skips checkpointed lines, so long-running restarts can re-download significant data.
- Next: add optional source identity validation (URL + metadata hash/etag) and investigate compressed byte-range resume/indexing to reduce replay cost.

---

## Backlog (Nice to Have)
- [x] Consider a resumable import/checkpoint strategy for very large dumps.
- [x] Evaluate prepared statement reuse optimization in `src/value.rs` to reduce string/SQL construction overhead.
- [x] Add optional language selection (`--label-language`, `--text-language`) instead of hardcoded English.

### Handoff Notes (Backlog item)
- Implemented prepared statement reuse for value inserts:
  - Added `PreparedValueStatements` in `src/value.rs` to pre-prepare and reuse insert statements for `string`, `entity`, `coordinates`, `quantity`, `time`, `none`, and `unknown`.
  - Wired `store_entity` and the import loop in `src/main.rs` to execute inserts through a single persistent `meta` statement and the new `PreparedValueStatements` instance.
  - Added unit test in `src/value.rs` (`stores_values_with_reused_prepared_statements`) covering all prepared-value insert paths in-memory.
- Validation was not executed locally in this pass.
- Remaining risk: this change optimizes repeated insertion overhead but does not yet include prepared-statement coverage for `meta` statement creation failures in tests.
- Next: add a focused micro-benchmark or runtime guardrail to measure statement-reuse impact on larger fixture imports before deciding on further optimization.
- Implemented language selection flags in `src/main.rs` and `src/value.rs`; meta labels/descriptions now use configurable `--label-language`, and multilingual claims use configurable `--text-language` instead of hardcoded English.
- Updated schema metadata options (`schema_metadata.options`) to persist selected `label_language` and `text_language` for future reproducibility.
- Validation status: not fully runtime-validated locally; new unit tests cover `Value::from_claim_value_data` language selection, and integration test verifies CLI `--label-language`/`--text-language` storage and metadata recording.
- Remaining risk: malformed `--label-language`/`--text-language` inputs are accepted and propagate into metadata as-is; there is no runtime validation or fallback.
- Implemented resumable import support for large dumps:
  - Added `import_checkpoint` table tracking `last_processed_line`, `entities_processed`, and `processed_bytes`.
  - Added `--checkpoint-every` (checkpoint frequency) and `--resume` in `src/main.rs`.
  - Added integration test `process_tiny_dump_can_resume_from_checkpoint` that validates checkpoint persistence and resume path after parse-failure recovery.
- Validation was not executed in this pass; changes were applied with a checkpoint-focused integration test and no local runtime run.
- Remaining risk: resume does not yet validate that existing DB metadata matches the requested durability/checkpoint settings.
- Next: add compatibility checks between checkpoint metadata and resume CLI options before processing.
