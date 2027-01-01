---
name: anima-modular-outfits-system
description: >-
  Trace Rune card outfit radios through select_outfit_document, AiriOutfit
  validation and exclusive defaultEnabled writes. Diagnose stale saves, draft
  loss or rounded vendor IDs separately from model wardrobe and playback.
---

# Card outfit defaults

Trace `card_form` → `choose_outfit` in `apps/anima/src/library.rs` and
`RuntimeHandle::set_card_outfit_if_unchanged` → `save_outfit` in
`crates/anima-runtime/src/cards.rs`. Both sides call `select_outfit_document`
on **different source documents**. Follow [AGENTS.md](../../../AGENTS.md).
A selection is an explicit write of a card default, not a request to load
an asset, alter a model catalog or run expression code.

## Locate and validate the list

1. `outfit_path` and runtime selection must agree. Use the first **`airi` object**
   under `data.extensions.airi`, then `extensions.airi`. Only if its `outfits`
   is absent or null use root `outfits`. A malformed canonical list must not
   silently redirect the write to a shadow list.
2. In `crates/anima-core/src/cards.rs`, `AiriOutfit` maps `type` to
   `outfit_type` (`base` or `overlay`), `defaultEnabled` to `default_enabled`,
   and carries meshes, expression weights and extension data. Require an
   actual JSON object for each row, not a positional array. Reject unreadable
   rows, blank or duplicate IDs, and a missing selection. Match exact IDs,
   never labels, radio position or trimmed aliases.
3. `card-outfit-{index}` displays a draft row but reads the checked flag by ID
   from the saved list. Prepare the patched draft locally, clearing competing
   defaults even on newly drafted rows. Send the **original saved `StoredCard`**
   and selected ID, never the unsaved draft. The runtime checks the original
   against the latest row, then patches the saved list independently. The
   unguarded `set_card_outfit(id, outfit_id)` instead targets the latest row;
   it cannot protect an open editor from an intervening stage change.
4. Both patches use `Edit::Outfits` to change `defaultEnabled` without
   re-encoding sibling fields or opaque numbers. See [card schema](../anima-card-schema-editor/SKILL.md)
   for the source-token and conflict rules. Apply the prepared draft and
   replace `editor.saved` with the committed row only after matching success.
   A rejected write leaves both inputs intact. Draft-only edits stay local
   until `card-save`; an ID existing only in the draft cannot be selected yet.

A persisted radio selection doesn't prove mesh or expression playback. Route
model authoring to [model customizer](../anima-model-customizer/SKILL.md),
playback to [character rendering](../anima-stage-rendering/SKILL.md), and
other field edits to [card editor](../anima-card-schema-editor/SKILL.md).

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test library outfit
cargo test --locked -p anima-runtime --test cards outfit
```

In `library`, inspect `choosing_an_outfit_keeps_other_json_edits_local_and_rejects_unreadable_entries`
for a draft-only default and exact numeric token after a later raw save, and
`stage_changes_block_stale_outfit_and_editor_writes_without_discarding_the_draft`
for conflict recovery. In `cards`, check competing saved paths, write failure
and reopening by card ID, not the stage image.
