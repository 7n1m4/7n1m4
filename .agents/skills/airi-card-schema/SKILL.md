---
name: airi-card-schema
description: >-
  Trace CCv2, CCv3 and flat character documents from Rune through local card
  import, parsing and export. Diagnose JSON field loss, collision renames,
  PNG metadata extraction and typed CharacterCard versus stored document use.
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

## Inspect a rejected PNG

Pass the original bytes, not a string. Core inspects `tEXt`, `zTXt` and `iTXt`
before the first `IDAT`. The case-insensitive `ccv3` keyword wins over `chara`.
The embedded payload may be standard or URL-safe base64, padded or unpadded,
or raw JSON if base64 decoding fails. The library keeps the validated embedded
JSON, not just the `CharacterCard` projection. Re-serializing the projection
would discard unknown envelope and nested fields. A collision may rewrite the
canonical name. Keep the original JSON tokens elsewhere: re-encoding a large
numeric vendor ID can round it. Validate CRCs, reject corrupt preferred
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
