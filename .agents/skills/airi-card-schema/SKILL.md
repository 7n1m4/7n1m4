---
name: airi-card-schema
description: >-
  Extend/debug CCv2/CCv3 card serialization, CharacterCard/CardData, extensions.airi/AiriExtension/AiriCard, parse_card_json, PNG tEXt import (export is JSON-only; the former `write_card_png`/`save_card_file` PNG-write pair retired in w7409), cards.import/export wire payloads. Card editing UI uses airi-card-editor-wizard.
---

# Card Schema: Rust Core + Wire Playbook

## Ownership split

- Schema and PNG logic: `crates/anima-core/src/cards.rs`. Add fields there as typed serde structs, not in Flutter or the daemon.
- Wire DTOs: `crates/anima-channel/src/wire.rs` (`CardInfo`, `CardListReply`, `CardGetReply`, `CardImportRequest`, `CardImportReply`, `CardCreateRequest`, ...).
- Persistence and RPC: `crates/anima-daemon/src/core.rs` (`card_get`, `card_export`, `card_create`, `card_import`, `card_update`, `card_delete`) behind `crates/anima-daemon/src/gateway.rs` handlers `cards.list|get|export|import|create|update|delete|metadata|metadata.set|outfits.set`.
- Flutter is a JSON pass-through: `apps/flutter/lib/daemon_client/daemon_client.dart` (`cardsImport`) and `apps/flutter/lib/features/cards/cards_screen.dart` (`_parseImport`). Do not add schema parsing in Dart.

## Invariants

1. Canonical card is `CharacterCard { spec, spec_version?, data: CardData }`. `CardSpec::V2` is `chara_card_v2` (also legacy flat v1), `CardSpec::V3` is `chara_card_v3`.
2. `parse_card_json` accepts spec-wrapped `{spec, spec_version?, data}` and legacy flat documents (fields at top level), normalizing flat input to V2 with no `spec_version`. Unknown keys survive via `#[serde(flatten)] extra: BTreeMap<String, Value>` on `CardData` and `Extensions`; never add `deny_unknown_fields`.
3. Most `CardData` fields are `#[serde(default)]`; `name` is required. Optional fields use `skip_serializing_if = "Option::is_none"` so absent stays absent on round-trip.
4. AIRI data lives at `data.extensions.airi` (`Extensions::airi: Option<AiriExtension>`), accessed via `CharacterCard::airi_extension()`. Add new sub-objects as typed structs under `AiriExtension` in `crates/anima-core/src/cards.rs`; keep vendor/extension maps as `BTreeMap<String, serde_json::Value>` only at explicit extension boundaries.
5. `AiriCard` in `crates/anima-core/src/cards.rs` is only a camelCase serde editor-document struct (`name`, `version`, `greetings`, `extensions.airi` via `AiriCardExtensions`); its sole impl is `airi_extension()`. The struct doc comment claims CC v3 conversion, but no `From`/`Into`/conversion function exists in `crates/anima-core/src/cards.rs`. Do not cite or build on a conversion pipeline: RPC paths never convert `AiriCard`/`CharacterCard` — daemon writes/reads the stored JSON document (see invariant 6), and `cards.export` in `crates/anima-daemon/src/gateway.rs` returns `core.card_export(id)` output directly.
6. Stored document is the source of truth. `card_create`/`card_update` in `crates/anima-daemon/src/core.rs` store the document JSON (key order/spacing not preserved after serde `Value` round-trip); `card_get` returns it as opaque JSON; `card_export` returns the stored JSON text. Do not promise byte-stability across export then import: import may rename on collision (invariant 9) and re-serializes the document, and PNG import re-serializes via `card_to_json_bytes`.
7. `cards.export` reply is `{card, json, pngBase64: null}` from the gateway handler in `crates/anima-daemon/src/gateway.rs`. There is no RPC or core PNG export path: the former core-only `write_card_png`/`save_card_file` PNG-write pair retired in w7409, leaving the live PNG read path `extract_card_from_png` for import. Do not wire a Dart PNG encoder.
8. `cards.import` (`CardImportRequest`) takes exactly one of `card` (JSON document) or `pngBase64` (camelCase wire name). Both or neither is an error in `card_import`.
9. Name collision on import: `unique_name` appends ` (2)`, ` (3)`, ... and `rewrite_document_name` rewrites `data.name` (wrapped) or top-level `name` (flat) so the stored document matches the listing name. Reply carries `renamed`.
10. `cards.metadata`/`cards.metadata.set` liked/bookmarked state is daemon-side metadata (`CardMetadataReply` in `crates/anima-channel/src/wire.rs`), not part of the card document and not exported. Saved metadata is not embedded card data.

## PNG import/export

- Import: `extract_card_from_png` scans `tEXt`/`iTXt`/`zTXt` chunks before the first `IDAT` for case-insensitive keyword `ccv3` (wins) or `chara`. Payload tries standard/no-pad/URL-safe base64, then falls back to raw UTF-8 JSON. Errors list the keywords actually found.
- Limit: keywords after `IDAT` are invisible (the `png` crate reads metadata up to first `IDAT` in `read_info`). Symptom: valid third-party PNG imports as "no character card chunk" - check chunk placement before changing the parser.
- Export to PNG: none. The former `write_card_png` (fresh `tEXt` chunk before the first `IDAT`, keyword `ccv3` for V3 else `chara`) and `save_card_file` (extension dispatch via `write_card_png`, else pretty JSON through `atomic_write`) retired in w7409; `cards.export` stays `{card, json, pngBase64: null}` and the live PNG path is the import-side `extract_card_from_png` read.
- `card_import` PNG path decodes `pngBase64` with the standard alphabet only, then `extract_card_from_png`, then re-serializes with `card_to_json_bytes`. Any failure surfaces as the flat error `invalid pngBase64`: check `extract_card_from_png` directly when debugging.

## Add or change a schema field

1. Add the field to the right struct in `crates/anima-core/src/cards.rs` (`CardData`, `Extensions`, `AiriExtension`, or a new typed sub-struct) with `#[serde(default)]` and `skip_serializing_if` for optionals.
2. If the field must cross the wire as a typed DTO, add it to `crates/anima-channel/src/wire.rs` and decode it at the gateway boundary in `crates/anima-daemon/src/gateway.rs` (see `cards.metadata.set`); missing-key and wrong-type then fail as `invalid request`.
3. Update the shared golden fixtures replayed by `apps/flutter/test/cards_golden_execution_test.dart` and the Rust leg `cards_golden_execution_replays_through_real_handlers` in `crates/anima-daemon/src/stmm_upsert_tests.rs`. Flutter and Rust must agree on the JSON shape.
4. Keep unknown fields round-tripping: verify `extra` flatten maps capture new vendor keys instead of dropping them.

## Symptoms

- Imported card loses fields: field is modelled without `#[serde(flatten)] extra` coverage or a typed struct drops it; check `crates/anima-core/src/cards.rs` round-trip tests.
- `cards.import` rejects a valid document: `card_name_from_document` in `crates/anima-daemon/src/core.rs` serializes the `card` value and runs `anima_core::cards::parse_card_json` on it to derive the name (`invalid card document` on failure), or both `card` and `pngBase64` were sent. Exactly one source is required.
- Export then re-import changes the name: expected after a collision rename (` (2)` suffix plus document rewrite), not a bug.
- Third-party PNG has no card: keyword after `IDAT`, unknown keyword, or payload is neither base64 nor raw JSON. `extract_card_from_png` error lists found keywords.
- PNG re-save corrupt: no PNG write path survives (the former `write_card_png` retired in w7409); a corrupt PNG now fails on the import read in `extract_card_from_png`.

## Verify

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test -p anima-core cards --locked` for schema/PNG round-trip, `flutter test test/cards_golden_execution_test.dart` for the wire shape) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

Rust, from repo root:

```bash
cargo test -p anima-core cards --locked
cargo test -p anima-daemon card_ --locked
```

Flutter, from `apps/flutter`:

```bash
flutter test test/cards_golden_execution_test.dart test/e2e_cards_export_test.dart test/cards_file_import_test.dart test/cards_crud_test.dart --no-pub
```

Expected: core schema/PNG round-trip tests pass; daemon `card_create_get_list_round_trip_full_fidelity`, `card_import_renames_on_collision_and_rewrites_document_name`, `card_import_from_png_extracts_embedded_card` pass; Flutter golden replay emits exact `cards.create` payloads and export round-trips `jsonDecode(exported) == card`.

## Peers

- Card editing UI: `../airi-card-editor-wizard/SKILL.md`
- Card library UI: `../airi-card-manager-hub/SKILL.md`
- Outfits stored on cards: `../airi-modular-outfits-system/SKILL.md`
- Wire/RPC mechanics: `../airi-daemon-rpc/SKILL.md`, `../airi-gateway-websocket-protocol/SKILL.md`
