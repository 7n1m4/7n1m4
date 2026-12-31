---
name: airi-card-schema
description: >-
  Trace CCv2, CCv3 and flat character documents from Rune through local card
  import, parsing and export. Diagnose PNG metadata, collision renames,
  opaque numeric IDs, stale card writes and field loss when a typed
  CharacterCard or JSON projection replaces the stored source.
---

# Character document formats

The Rune library (`apps/anima/src/library.rs`) passes one `CardImport` to
`crates/anima-runtime/src/cards.rs`. Use `crates/anima-core/src/cards.rs` for
`CharacterCard`, `CardData`, `Extensions`, `AiriExtension`, `parse_card_json`
and the PNG document extractor. Follow [AGENTS.md](../../../AGENTS.md). These are
durable file formats, not a reason to introduce a second internal protocol.

## Pick the right representation

- `RuntimeHandle::card` returns the complete `StoredCard` or absence. Its
  `document` retains extension and envelope data outside the typed schema.
  `card_document` / `parse_document` produce a typed view; invalid JSON, a
  non-object, schema errors and blank names are failures, not blank cards.
- Core tries `WrappedCard { spec, spec_version, data }` before flat `CardData`.
  The spec values are `chara_card_v2` and `chara_card_v3`. Legacy flat input
  normalizes to V2 without a spec version **in the view**, not in storage.
- Add domain fields to their core owner, preserving optional/absent semantics
  and flattened extension maps. Not every nested struct captures unknown keys.
  Patch edited leaves on the original JSON instead of round-tripping through
  a typed projection. Do not treat an editor-specific `AiriCard` as a
  conversion pipeline. Liked/bookmarked metadata lives outside the document.
- `create_card` / `update_card` validate the submitted document; the listing
  name is separate. `import_card` serializes collision resolution and insertion.
  On a collision `rename_document` updates the correct wrapped or flat name
  and returns `CardImportOutcome::Renamed`. `export_card` returns stored JSON
  text verbatim; do not assume input bytes survive a rename or a PNG import.

## Check what the writer preserves

- A collision rename uses `member_span` and `rename_document` to replace just
  the name token, including when keys are escaped. For typed Library edits,
  identify the wrapper from the source before projecting it: a malformed
  `chara_card_v2` or `chara_card_v3` payload must not redirect edits to a
  vendor name at the root. Without a spec, vendor `data` stays on a flat card.
- Typed [Library forms](../airi-card-editor-wizard/SKILL.md), outfits, models
  and backgrounds use `Edit::write` and `visit_members` to copy untouched
  source spans and encode new values. Reject duplicate keys on edited paths,
  including differently escaped spellings of the same key. Separators can
  change; typed edits do not promise a byte-identical document. Replacing a
  model descriptor differs from editing a leaf. Emotion and Dream State use
  a separate source-preserving `merge` in `cards/preferences.rs`.
- A raw-only save of an existing Library card retains its draft text. For a
  typed edit, seed raw JSON with `18446744073709551617` inside an unrelated
  extension or an edited outfit. Compare the exact number token at that key
  after save and reopen/export, not two `Value` projections that can round
  the same way. Check the intended field also changed.
- For open editors, `update_card_if_unchanged` and `set_card_outfit_if_unchanged`
  pass the saved baseline to `current_card`. Compare ID, creation time, name
  and full document, not just `updated_at`. `commit_card` checks the same row
  in SQL: chat may consume a pending dream outside the writer gate. A conflict
  (`CardError::Changed`) must not overwrite the newer row or publish success.

## Inspect a rejected PNG

Pass the original bytes, not a string. Core inspects `tEXt`, `zTXt` and `iTXt`
before the first `IDAT`. The case-insensitive `ccv3` keyword wins over `chara`.
The embedded payload may be standard or URL-safe base64, padded or unpadded,
or raw JSON if base64 decoding fails. The library keeps the validated embedded
JSON, not just the `CharacterCard` projection. Re-serializing the projection
would discard unknown envelope and nested fields. Validate CRCs, reject corrupt preferred
metadata and enforce 8 MiB on the source, expanded text and final renamed
document. Export is JSON only. Keep parser detail,
paths and private document contents out of user errors. Imported extensions
are data, never permission to load a model or invoke a tool.

See [editor](../airi-card-editor-wizard/SKILL.md) for typed draft precedence,
[library](../airi-card-manager-hub/SKILL.md) for picker behavior and
[outfits](../airi-modular-outfits-system/SKILL.md) for selective mutation.

## Focused coordinator check

```sh
cargo test --locked -p anima-runtime --test cards
```

Check a flat card with vendor `data`, a wrapped rename collision, a real
pre-IDAT metadata chunk, and reopen/export after edits. Confirm unknown JSON
survives where promised and invalid sources create no rows.
