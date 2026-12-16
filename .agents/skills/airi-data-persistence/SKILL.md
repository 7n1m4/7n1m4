---
name: airi-data-persistence
description: >-
  Design/debug local SQLite persistence, typed repositories, vault archive,
  settings and session storage in the Rust daemon. Archive/backup flows use
  airi-vault-backup; binary corruption uses airi-binary-safety.
---

# AIRI Data Persistence

Boundary: the Rust daemon owns durable state (`crates/anima-daemon/`); Flutter
is a client and never opens the database. Storage here is local SQLite only.

## Surface map

- Store: `crates/anima-store/src/lib.rs` — `Database`, typed repos.
- Core: `crates/anima-core/src/vault.rs`, `crates/anima-core/src/settings.rs`, `crates/anima-core/src/sessions.rs`.
- Daemon: `crates/anima-daemon/src/core.rs` (`CoreService`), gateway verbs in `crates/anima-daemon/src/gateway.rs`.
- Flutter consumption: `apps/flutter/lib/daemon_client/daemon_client.dart`; UI in `apps/flutter/lib/features/data/data_screen.dart`; file-picker seam `apps/flutter/lib/features/data/daemon_vault_ports.dart` (`VaultFilePorts`, `NativeVaultFilePorts`).
- Peers: [`airi-vault-backup`](../airi-vault-backup/SKILL.md) for archive/backup flows, [`airi-binary-safety`](../airi-binary-safety/SKILL.md) for binary corruption.

## Store lib (`crates/anima-store/src/lib.rs`)

- `Database::open(path)` creates parent dirs, enables WAL and foreign keys, sets a busy timeout, then `migrate()` against `SCHEMA_VERSION` via `PRAGMA user_version`. Migrations are additive; never edit a shipped version.
- Repos clone `Database`: `SettingsRepo`, `ProviderRepo`, `SessionRepo`, `MessageRepo`, `CardRepo`, `CardMetadataRepo`, `StickerRepo`, `JournalRepo`, `SummaryRepo`, `MemoryEmbeddingRepo`, `EchoChipRepo`, `DatingSimStateRepo`, `ScrubRunRepo`.
- `Database::with_connection` is the cross-repo/transaction escape hatch; compose transactions on the caller's connection rather than opening nested ones in repos.
- `SettingsRepo::set_if_unchanged` is compare-and-swap for raced writes; plain `set` is last-write-wins.
- Scope semantics differ by repo: `JournalScope` filters by exact match, `SummaryScope` treats NULL scope as global. Do not unify them.
- `retag_universe` moves scoped artifacts between universes touching only the scoping column; journal `updated_at == created_at` append-only invariant is preserved.

## Core

- `settings.rs`: `SettingsStore` wraps `SettingsRepo` and emits a broadcast event on save; use its `save_pair`/`save_section` for atomic related keys.
- `sessions.rs`: `export_bounded` (live; former unbounded JSONL export retired)/`import_jsonl` with `EXPORT_MAX_BYTES` and `ImportOutcome`; JSONL is plain text end-to-end.
- `vault.rs`: `stats`/`stats_with_counts` → `VaultStats`; `collect_archive` → ZIP via `zip_stored` (rejects absolute/`..` entry names), `inspect_archive` → `InspectionReport`, `commit_archive` → `CommitReport`, selected by `VaultSelection`. Media scrub (`scrub_session_media`) extracts inline images to files and logs a `ScrubRunRepo` row.

## Daemon wiring

- `CoreService::open(profile)` resolves the profile dir or platform data dir `airi-slint/` and opens `airi.sqlite` once; opening failure yields an unavailable service, not a panic. `CoreService::vault_status` projects core vault stats for the gateway.
- Gateway verbs: `vault.status`, `vault.secret_key_policy`, `vault.archive.collect`, `vault.archive.inspect`, `vault.archive.apply`, `sessions.media.scrub`.

## Flutter consumption (not storage generation)

- `daemon_client.dart` carries typed replies such as `VaultArchive` (base64 `archive` string), `VaultArchiveInspection`, `VaultArchiveApplyResult`.
- Decoding happens in `data_screen.dart`: vault ZIP is `base64.decode(archive.archive)` there before `VaultFilePorts.saveZip`; session JSONL stays text (`utf8.encode` on save, `utf8.decode` on import). Keep file IO behind `VaultFilePorts` so widget tests inject fakes.

## Failure symptoms → first check

- `database is locked` → concurrent openers; check `Database::open` busy handling, not caller retry loops.
- Daemon reports store unavailable / zero counts → profile/data dir unwritable or migration failure in `CoreService::open`.
- Archive rejected → credential/secret domain in `VaultSelection`, or unsafe ZIP entry name in `zip_stored`/`inspect_archive`.
- Settings silently overwritten → plain `set` used where `set_if_unchanged` or `SettingsStore::save_pair` was needed.
- Journal rows missing under a scope → exact-match `JournalScope` vs NULL-global `SummaryScope`.

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-store --test journal_scoping --locked` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

Repo root, scoped to this surface:

```bash
cargo test -p anima-store --test journal_scoping --locked
```

Expected: `scoped_insert_search_filtered_and_unfiltered`, `legacy_null_rows_returned_by_unfiltered_search`, `legacy_and_scoped_filters_apply_before_limit`, `migration_preserves_rows_with_none_scopes` pass in `crates/anima-store/tests/journal_scoping.rs`.

```bash
flutter test test/data_screen_test.dart
```

(cwd `apps/flutter/`) Expected: data screen export/import flows pass against fake `VaultFilePorts`.
