# Chat-legacy-f gap audit

Scope: the `test:chat-legacy-f` behavior family — Flutter composer attachment picker, MIME inference, rejection handling, and malformed persisted chat-values cases that map to `apps/flutter/test/settings_chat_editor_test.dart` (rows 4085–4107 plus 2923–2924) — and the Rune port in `apps/anima/tests/chat-legacy-f.rs` plus the chat source (`apps/anima/src/chat/mod.rs` `pick_images`, `crates/anima-types/src/media.rs` `AttachmentDescriptor::validate` / `validate_chat_attachments`).

## Evidence base

Source ledger: `docs/rune-test-parity.jsonl.swarm2`, filtered to `binary: test:chat-legacy-f`.

Family table (from `apps/gap/audit/apps-gap.md`): chat-legacy-f = **224** legacy cases across 9 flutter files → `apps/anima/tests/chat-legacy-f.rs` = **4** anima tests, delta −220 (thin).

## Result

- Behaviors found in ledger: **14**
- Distinct test names: **4**
- Action counts: `adapt` 8, `keep` 5, `merge` 1

## Behavior inventory

| # | Ledger index | Action | Behavior |
|---|---|---|---|
| 1 | 2923 | merge | timeout 18446744073709551616 overflow fails closed and the stored row is untouched |
| 2 | 2924 | keep | overflowing timeout and shift-enter fail with a fixed generic SettingsError that never echoes the offending values |
| 3 | 4085 | adapt | photo.gif is inferred image/gif with original bytes and name, sent then cleared |
| 4 | 4086 | adapt | PHOTO.JPG is inferred image/jpeg case-insensitively |
| 5 | 4087 | adapt | photo.jpeg is inferred image/jpeg |
| 6 | 4088 | adapt | photo.jpg is inferred image/jpeg |
| 7 | 4089 | adapt | PHOTO.PnG is inferred image/png case-insensitively |
| 8 | 4090 | adapt | photo.png is inferred image/png |
| 9 | 4091 | adapt | photo.webp is inferred image/webp |
| 10 | 4092 | adapt | explicit IMAGE/JPEG is lowercased to image/jpeg for the send |
| 11 | 4093 | keep | noext filename with no known extension is refused while the draft stays intact |
| 12 | 4094 | keep | explicit image/bmp with a png filename is refused while the draft stays intact |
| 13 | 4096 | keep | named png with no bytes is refused while the draft stays intact |
| 14 | 4107 | keep | unknown attachment types and blank URLs leave attachments unchanged |

## Ported behaviors (14)

`apps/anima/tests/chat-legacy-f.rs` — 4 tests:

- `overflowing_timeout_values_fail_closed_and_never_rewrite_storage` (L95) — maps to ledger rows 2923 (merge) and 2924 (keep): `streamIdleTimeoutMs` of `18446744073709551616` fails `serde_json` deserialization into `ChatSettings`, read returns `SettingsError::Storage`, and the raw stored row is never rewritten.
- `picked_images_infer_mime_by_case_insensitive_extension_before_sending` (L111) — maps to rows 4085–4091 (adapt): extension-based MIME inference is case-insensitive for gif/jpg/jpeg/png/webp, bytes and file name preserved through the send, editor cleared.
- `picked_images_honor_explicit_uppercase_mime_override` (L138) — maps to row 4092 (adapt): explicit `IMAGE/JPEG` is lowercased to `image/jpeg` on the typed send service.
- `rejected_picked_images_keep_the_draft_and_existing_selection` (L155) — maps to rows 4093–4096 (keep): unknown/no-extension picks and explicit MIME/filename mismatches (e.g. `.png` with `image/bmp`) are refused while the draft text stays intact and no attachment preview is added.

Source correspondence in `apps/anima/src/chat/mod.rs` (`pick_images`) and `crates/anima-types/src/media.rs`: extension-based MIME inference (`image/png`, `image/jpeg`, `image/webp`, `image/gif`), case-insensitive MIME validation on `AttachmentDescriptor::validate_metadata`, size/file-name/URL limits on `validate`, and `pick_images` draft-preserving failure paths ("draft has not changed", error overlay on rejection).

## Absent (210)

210 of the 224 legacy cases have no coverage in `apps/anima/tests/chat-legacy-f.rs`; thin port per `apps-gap.md`. Within the 14-behavior ledger slice, two behaviors are asserted in Flutter but have no direct Rust assertion:

- row 4096: "named png with no bytes is refused while the draft stays intact" — the port covers `noext` and `.png`+`image/bmp`, but not an empty-byte payload under a valid extension.
- row 4107: "unknown attachment types and blank URLs leave attachments unchanged" — not asserted by any Rune test; `AttachmentDescriptor::validate` rejects unknown MIME types, and URL length is capped, but blank-URL/unknown-type draft-preservation is untested.

Real work items: add Rune assertions in `apps/anima/tests/chat-legacy-f.rs` covering (a) empty-byte payload under `.png` refused with draft intact, and (b) unknown MIME type / blank URL attachment leaves existing attachments unchanged, mirroring the Flutter `w212` cases. Remaining legacy cases (behaviors 15–224 across the 9 flutter files, e.g. `settings_chat_editor_test.dart` multi-field round trips, `stage_parity_test.dart` caption/model/control-strip cases, `w186`/`w193`/`w208`/`w211`/`w212` surfaces) remain unmapped to this Rust test family.

Gap verdict: family remains **thin** — 4 anima tests versus 224 flutter legacy cases.

{"status":"done","behaviors":14,"absent":210}
