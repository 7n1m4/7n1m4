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
- `VaultSelection::parse`/`all()`: `characters|chats|memory|providers|backgrounds`.
  Core can export `providers` (keys) and card files from given `card_dirs`; gateway forbids it.
- `backgrounds` is present-but-empty (`backgrounds/.unsupported` only) — no files archived.
- `inspect_archive`/`InspectionReport`: read-only manifest check, `includes_secrets`, counts.
  Errors: `archive has no manifest.json`, `not an airi-vault archive`.
- `commit_archive`/`CommitReport`: manifest validated pre-write; only `chats`+`memory`
  applied via `INSERT OR IGNORE` (existing wins, nothing deleted). `not_applied` lists
  only present `providers/`/`characters/` prefixes; `backgrounds` is neither applied nor listed.
- `stats`/`VaultStats`/`DomainStats`/`VaultRowCounts` feed `vault.status`.
- `scrub_session_media`: extracts `data:image/*;base64,…` to `<dir>/scrubbed/<fnv>.<ext>`,
  rewrites to `airi-asset://…`; optional pre-scrub archive in `scrub-backups/`.

## Gateway (`crates/anima-daemon/src/gateway.rs`)
- `VAULT_ARCHIVE_DOMAINS=[characters,chats,memory,backgrounds]`; `providers` excluded
  (credentials). `vault_archive_selection` rejects unknown/credential domains, never drops.
- `collect` passes `&[]` card_dirs: gateway `characters` carries no card bytes — do not
  overclaim character file export.
- `collect`/`apply` are `gated(...)`; `status`/`inspect`/`secret_key_policy` read-only.
  `apply` rejects archives whose manifest advertises `includes_secrets`
  (`archive contains provider credentials`) before `commit_archive` runs.
- `VAULT_ARCHIVE_MAX_BYTES` (channel `MAX_WS_PAYLOAD_BYTES` − 8192, ×3/4) enforced pre-parse.
  `CoreService::db()` = `None` → `core unavailable`.

## Flutter (`apps/flutter/lib/features/data/data_screen.dart`)
- `_archiveDomains` mirrors gateway (no `providers`); defaults all-selected, order kept;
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
- From repo root: `cargo test -p anima-daemon vault_status_golden_execution_replays_through_real_handler`
  (`crates/anima-daemon/src/vault_execution_tests.rs`; fixture
  `crates/anima-channel/fixtures/golden/vault_status.reply.json`): exact key-set parity.
- In `apps/flutter`: `flutter test test/data_export_selection_test.dart test/vault_status_golden_execution_test.dart`
  (injected fake client/ports): allowlist/order/empty-selection cases pass.
