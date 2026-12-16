---
name: airi-binary-safety
description: >-
  Prevent/debug binary corruption at Rust/Flutter boundaries: base64 wire payloads,
  Uint8List picker bytes, ZIP vault archives, scrubbed inline images, model-asset
  cache writes. Storage design uses airi-data-persistence; wire verbs use airi-daemon-rpc.
---

# Binary Safety

Corruption happens when bytes are text-decoded, base64-ed twice, or renamed
into a cache before complete. Daemon owns stored bytes; Flutter carries bytes
only at an explicit boundary. Keep bytes as `Uint8List`/`Vec<u8>`/`&[u8]`;
base64 only for the JSON wire field, `utf8` only for proven-text payloads.

## Boundaries

- Asset DTOs: retired. `crates/anima-channel/src/asset.rs` (`AssetCatalogEntry`,
  `AssetCatalogManifest`, `AssetDownloadMetadata`, `ASSET_METADATA_*`) was
  deleted in w7380 Ra with its two golden fixtures; no daemon verb or Dart
  codec consumed it, so there is no asset-metadata budget to apply. If an
  `asset.*` verb is ever ratified, reintroduce DTO + fixtures as one unit.
  Symptom: a metadata reply exceeding one frame is a
  `MAX_WS_PAYLOAD_BYTES` (`crates/anima-channel/src/ws.rs`) breach.
- Encoding: `crates/anima-channel/src/base64.rs` — `base64_encode(&[u8])`
  only (RFC 4648, padded); no decoder there. Decode at the receiver; verify
  decoded length/hash at the boundary that produced the bytes.
- Daemon vault (daemon-owned storage, not Flutter cache):
  `crates/anima-core/src/vault.rs` — `zip_stored`, `zip_read`,
  `collect_archive`, `inspect_archive`, `commit_archive`. Stored ZIP of
  `[u8]`; names use `/`, never absolute or `..`. `commit_archive`:
  `INSERT OR IGNORE`, existing rows win; providers/characters → `not_applied`.
- Media scrub (verified): `scrub_session_media` in
  `crates/anima-core/src/vault.rs` decodes inline base64 image spans
  (`base64_image_spans`, `STANDARD.decode(payload.trim())`), hashes decoded
  bytes with `fnv1a(&decoded)`, writes `<backgrounds>/scrubbed/{hash:016x}.<ext>`,
  rewrites message to `![image](airi-asset://<file>)` (replaced back-to-front);
  bad base64 is skipped. `create_backup=true` writes a pre-scrub vault ZIP to
  `<backgrounds>/scrub-backups/pre-scrub-<millis>.zip` first.
- Flutter cards import: `apps/flutter/lib/features/cards/cards_screen.dart` —
  `_pickCardFile` → `CardFileSelection(name, bytes)` via `readAsBytes()`;
  `_importFile` base64-encodes PNG (`base64Encode(selection.bytes)`) or
  `utf8.decode`s JSON. Never `utf8.decode` PNG/model bytes.
- Flutter vault ports: `apps/flutter/lib/features/data/daemon_vault_ports.dart`
  — `VaultFilePorts`/`NativeVaultFilePorts` carry `Uint8List` through picker
  `saveFile(bytes: …)`. Pass bytes, not a text-decoded string.
- Flutter model cache (device cache, distinct from daemon vault):
  `apps/flutter/lib/features/stage/model_asset_resolver.dart` —
  `ModelAssetResolver.resolve`, `ResolvedModelAsset`, `modelCacheDirectory`.
  Local `file:` resolves in place, never copied. Remote downloads as
  `List<int>`, writes `<key>.bin.tmp` (`flush:true`) under `path_provider`
  application-cache `model-cache/`, then renames to `<key>.bin`; on error temp
  cleanup is best-effort and the typed error surfaces. Codes: `missing-asset`, `no-downloader`,
  `download-failed`, `cache-failed`, `cache-directory`. Never `systemTemp`.
  FNV-1a fingerprints (`_defaultFingerprint`) are cache keys, not security hashes.

## Verification (narrow, unexecuted)

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test --locked -p anima-channel base64_rfc4648_vectors` for encoding, `flutter test test/cards_file_import_test.dart` for picker bytes) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- Repo root: `cargo test --locked -p anima-channel base64_rfc4648_vectors` — RFC 4648 vectors pass.
- Repo root: `cargo test --locked -p anima-core scrub_extracts_inline_image_and_records_run` — decoded-byte hash, `airi-asset://` pointer, no `base64` left, valid backup ZIP.
- `apps/flutter`: `flutter test test/cards_file_import_test.dart test/stage_asset_resolver_test.dart` — exact picked bytes base64-ed; local in-place, one download serves repeats, failed download leaves no cache entry.

Peers: [airi-data-persistence](../airi-data-persistence/SKILL.md),
[airi-daemon-rpc](../airi-daemon-rpc/SKILL.md).
