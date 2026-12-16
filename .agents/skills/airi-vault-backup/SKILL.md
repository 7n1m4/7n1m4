---
name: airi-vault-backup
description: >-
  Export, inspect, import, and scrub local vault data: plain ZIP domains,
  provider-secret exclusion, archive size limits, INSERT OR IGNORE restore.
  Remote/cloud sync and BYOS upload are out of scope.
---
# Vault Backup (local export/import)
Local vault only; remote/cloud sync is separate and unstarted.

## Boundaries
- Core: `crates/anima-core/src/vault.rs`; daemon handlers in
  `crates/anima-daemon/src/gateway.rs`: `vault.status`, `vault.secret_key_policy`,
  `vault.archive.collect`/`inspect`/`apply`.
- Client: `apps/flutter/lib/daemon_client/daemon_client.dart`
  (`vaultStatus`, `vaultSecretKeyPolicy`, `vaultArchiveCollect/Inspect/Apply`); wire in
  `crates/anima-channel/src/wire.rs`.
- UI/files: `apps/flutter/lib/features/data/data_screen.dart`; `VaultFilePorts`
  (`pickJsonl`/`saveJsonl`/`pickZip`/`saveZip`) in
  `apps/flutter/lib/features/data/daemon_vault_ports.dart`.
- Peers: [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md),
  [airi-data-persistence](../airi-data-persistence/SKILL.md).

## Core (`crates/anima-core/src/vault.rs`)
- Stored ZIP via `zip_stored`/`zip_read`; `/` entries, never absolute/`..`;
  `manifest.json` (`format:"airi-vault"`, `version`, `created_at`, `includes_secrets`).
- `VaultSelection` fields: `characters`, `chats`, `memory`, `providers` — no
  `backgrounds` field. `parse`/`all()` accept only
  `characters|chats|memory|providers`; unknown ids (including `backgrounds`)
  are ignored in core. Core can export `providers` (keys) and card files from
  given `card_dirs`; gateway forbids it.
- There is no `backgrounds` vault domain: backgrounds are Flutter
  client-local state (`scenes.json`, written by
  `apps/flutter/lib/features/stage/stage_scene_manager.dart`); the daemon
  keeps no background store, so the gateway rejects the domain outright
  (Gateway section below) instead of archiving an empty placeholder.
- `inspect_archive`/`InspectionReport`: read-only manifest check, `includes_secrets`, counts.
  Errors: `archive has no manifest.json`, `not an airi-vault archive`.
- `commit_archive`/`CommitReport`: manifest validated pre-write; only `chats`+`memory`
  applied via `INSERT OR IGNORE` (existing wins, nothing deleted). `not_applied` lists
  only present `providers/`/`characters/` prefixes.
- `stats`/`VaultStats`/`DomainStats`/`VaultRowCounts` feed `vault.status`.
- `scrub_session_media`: extracts `data:image/*;base64,…` to `<dir>/scrubbed/<fnv>.<ext>`,
  rewrites to `airi-asset://…`; optional pre-scrub archive in `scrub-backups/`.

## Gateway (`crates/anima-daemon/src/gateway.rs`)
- `VAULT_ARCHIVE_DOMAINS=[characters,chats,memory]`; `providers` excluded
  (credentials). `vault_archive_selection` rejects any other domain —
  including `backgrounds`, which lives client-side in Flutter `scenes.json` —
  with `unsupported vault archive domain: <domain>`, never silently drops it.
- `collect` passes `&[]` card_dirs: gateway `characters` carries no card bytes — do not
  overclaim character file export.
- `collect`/`apply` are `gated(...)`; `status`/`inspect`/`secret_key_policy` read-only.
  `secret_key_policy` also publishes `argv_secret_flags` (from `SECRET_ARGV_FLAG_SUBSTRINGS` in
  `anima-core::providers`, the same constant the shared argv masker uses). `settings/mcp/server-args`
  stays a syncable key; secret-flag argv values are scrubbed value-aware at export via `mask_argv`
  (exact `${VAR}` values pass through unmasked). No settings/sync export exists yet, so the scrub
  call-site lands with that future feature.
  `apply` rejects archives whose manifest advertises `includes_secrets`
  (`archive contains provider credentials`) before `commit_archive` runs.
- `VAULT_ARCHIVE_MAX_BYTES` (channel `MAX_WS_PAYLOAD_BYTES` − 8192, ×3/4) enforced pre-parse.
  `CoreService::db()` = `None` → `core unavailable`.

## Flutter (`apps/flutter/lib/features/data/data_screen.dart`)
- `_archiveDomains` mirrors gateway (no `providers`, no `backgrounds` —
  client-local `scenes.json`); defaults all-selected, order kept;
  empty selection never calls client; counts only for daemon-reported domains.
- Export: `vaultArchiveCollect(domains)` → reject `bytes.length > _maxArchiveBytes` (unsaved) → `saveZip`.
- Import: `pickZip` → reject picked `size` > limit → inspect → reject `includesSecrets`/
  `format != 'airi-vault'` → `AlertDialog` confirm → only then `vaultArchiveApply`.
  Cancel applies nothing. JSONL session export is separate from vault ZIP.

## Symptoms
- `invalid vault archive`: core manifest/ZIP failure. `archive collection/apply failed`:
  daemon masks core error — reproduce via `collect_archive`/`commit_archive`.
- `characters` (when its prefix is present) lands in `not_applied`: surface it, never fake-apply.
  Via the gateway/UI, `providers` is never offered or expected, and advertised-secret
  archives are rejected at apply (above), so it should not appear there.

## Verification (unexecuted)

**Red→Green TDD:** any vault bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-daemon vault_status_golden_execution_replays_through_real_handler` red → minimal fix → same green; Dart anchors `apps/flutter/test/tdd/w196_daemon_vault_ports_tdd_test.dart`, `apps/flutter/test/tdd/w289_data_screen_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- From repo root: `cargo test -p anima-daemon vault_status_golden_execution_replays_through_real_handler`
  (`crates/anima-daemon/src/vault_execution_tests.rs`; fixture
  `crates/anima-channel/fixtures/golden/vault_status.reply.json`): exact key-set parity.
- In `apps/flutter`: `flutter test test/data_export_selection_test.dart test/vault_status_golden_execution_test.dart`
  (injected fake client/ports): allowlist/order/empty-selection cases pass.
