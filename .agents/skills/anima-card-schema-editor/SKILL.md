---
name: anima-card-schema-editor
description: >-
  Trace CCv2, CCv3 and flat character documents from Rune through local card import, parsing and export, and create or edit a character in the Rune library CardEditor. Diagnose PNG metadata, collision renames, opaque numeric IDs, stale card writes, field loss when a typed CharacterCard or JSON projection replaces the stored source, raw JSON versus identity, greetings, generation and compaction drafts, rejected saves, lost extensions and edits applied too early.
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
- Typed [Library forms](../anima-card-schema-editor/SKILL.md), outfits, models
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

See [editor](../anima-card-schema-editor/SKILL.md) for typed draft precedence,
[library](../anima-card-manager-hub/SKILL.md) for picker behavior and
[outfits](../anima-modular-outfits-system/SKILL.md) for selective mutation.

## Focused coordinator check

```sh
cargo test --locked -p anima-runtime --test cards
```

Check a flat card with vendor `data`, a wrapped rename collision, a real
pre-IDAT metadata chunk, and reopen/export after edits. Confirm unknown JSON
survives where promised and invalid sources create no rows.

## Merged from anima-card-editor-wizard

## Character editor

Start in `apps/anima/src/library.rs`: `card_form` renders `CardEditor`,
`CardEditor::open` seeds the controls, `prepare` composes a candidate document,
and `save_card` calls `RuntimeHandle::create_card` or `update_card_if_unchanged` in
`crates/anima-runtime/src/cards.rs`. Follow [AGENTS.md](../../../AGENTS.md)
for ownership and verification. The first-run starter instead goes through
[onboarding](../anima-onboarding-v3/SKILL.md).

### Trace an edit

The Settings editors for Emotion Calibration and The Dream State use
`crates/anima-runtime/src/cards/preferences.rs`, not an unsaved Library draft.
Exercise both a card switch and a competing edit. Saving one field must not
replace unrelated metadata or restore dream chips already consumed by chat.

1. `card-new` opens a draft. `card-save` requires a trimmed listing name and an
   object document. Use the stored row ID for updates, never a JSON `id` or a
   name. Creation and a changed name also set the name on the identity object.
2. Identify the wrapper from the original source. Without a spec, vendor
   `data` stays flat. Repair a malformed declared payload or duplicate keys on
   an edited path before applying form changes. A raw-only save of an existing
   card retains the draft text. Compare controls with their opened values and
   use `CardFormEdits::apply` on the current raw draft for changed fields only
   (also the name on create). Verify with the
   [source-token comparison](../anima-card-schema-editor/SKILL.md#check-what-the-writer-preserves).
3. Use a string `systemPrompt` even when empty; otherwise use `system_prompt`.
   Preserve the inactive key. Only absent `greetings` uses `first_mes`. An
   empty list opens blank and accepts a first entry. Repair a malformed list
   or first slot before editing it. Replacing the first greeting keeps the tail.
4. **Use generation overrides** edits the draft until Save or Create. A missing
   `extensions.airi.generation.enabled` opens Off. Editing numbers never turns
   it on. Turning it off keeps the numbers editable and saves `false` when the
   card opened On. If the checkbox is untouched or returned to its opening
   state, leave `CardFormEdits::generation_enabled` unset. The raw JSON then
   decides the flag, even when another form field changes. Import JSON creates
   a separate card from the raw document, not the form controls.
5. `GENERATION_NUMBERS` maps the numeric controls to
   `extensions.airi.generation.known.{maxTokens,temperature,topP,contextWidth}`.
   With overrides On, Chat requests use valid saved values for Maximum tokens
   (a positive whole `u32`), Temperature and Top P. Off leaves those options
   to the normal chat settings. Check the outgoing request in
   `crates/anima-runtime/tests/chat.rs`: the profile still selects the account
   and model, and the checkbox grants no tool access. Saving `contextWidth`
   does not establish that an inference backend uses it.
   Reject invalid numbers. Validate `compaction.strategy` with the core
   `AiriCompactionStrategy` (`none`, `prune`, `winnow`, `distill`). Clearing a
   control removes its key, not unrelated options, `minKeepTurns`, vendor data
   or a tool allowlist. Don't reconstruct the document from a typed view.
6. `begin_write` invalidates older list work. Send the opened `StoredCard` as
   the update baseline. A changed stage background or consumed dream can make
   the draft stale; retain it for explicit reconciliation, never replay it
   against the newer row automatically. On success reopen the committed
   `StoredCard`; on failure keep the form editable with `library-error` and no
   stale success message. Refreshing rows, liking a card, selecting an
   [outfit](../anima-modular-outfits-system/SKILL.md) or exporting saved JSON
   must not submit the draft.

For format details see [card schema](../anima-card-schema-editor/SKILL.md); for list
and selection see [card library](../anima-card-manager-hub/SKILL.md).
`apps/flutter/lib/features/cards/cards_screen.dart` is comparison evidence
for field coverage, not an implementation target or a save protocol.

### Focused coordinator check

```sh
cargo test --locked -p anima-app --features ui-test --test library
```

Exercise a wrapped card with vendor fields, an invalid number followed by a
corrected save, and an independent raw change. Inspect the reopened document
by ID, not just the status label.

