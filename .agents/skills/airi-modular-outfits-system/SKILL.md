---
name: airi-modular-outfits-system
description: >-
  Investigate Rune card outfit selection, AiriOutfit validation, exclusive
  defaultEnabled persistence and unsaved JSON. Distinguish a card's saved
  default from display-model wardrobe configuration and native playback.
---

# Card outfit defaults

Trace `card_form` → `choose_outfit` in `apps/anima/src/library.rs`, then
`RuntimeHandle::set_card_outfit` → `select_outfit` in
`crates/anima-runtime/src/cards.rs`. Follow [AGENTS.md](../../../AGENTS.md).
A selection is an explicit write of a card default, not a request to load
an asset, alter a model catalog or run expression code.

## Locate and validate the list

1. `outfit_path` and runtime selection must agree. Use the first AIRI **object**
   under `data.extensions.airi`, then `extensions.airi`. Only if its `outfits`
   is absent or null use root `outfits`. A malformed canonical list must not
   silently redirect the write to a shadow list.
2. In `crates/anima-core/src/cards.rs`, `AiriOutfit` maps `type` to
   `outfit_type` (`base` or `overlay`), `defaultEnabled` to `default_enabled`,
   and carries meshes, expression weights and extension data. Require an
   actual JSON object for each row, not a positional array. Reject unreadable
   rows, blank or duplicate IDs, and a missing selection. Match exact IDs,
   never labels, radio position or trimmed aliases.
3. The Rune draft and latest saved document are independent inputs. Check the
   draft locally; send **only** the card and outfit IDs to the runtime. It
   patches `defaultEnabled` on the saved list, preserving all other fields and
   sibling lists. Only after success reflect that exclusive selection in the
   draft, clearing competing defaults even on newly drafted rows. Unsaved
   additions and edits stay local until `card-save`.
4. `card-outfit-{index}` renders a radio using saved flags. A rejected write
   must leave the saved selection and draft untouched. When diagnosing a
   restart, inspect the stored source path by card ID, not the stage image.

A persisted radio selection doesn't prove mesh or expression playback. Route
model authoring to [model customizer](../airi-model-customizer/SKILL.md),
playback to [character rendering](../airi-character-rendering/SKILL.md), and
other field edits to [card editor](../airi-card-editor-wizard/SKILL.md).

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test library outfit
cargo test --locked -p anima-runtime --test cards outfit
```

Check a draft-only enabled row, malformed entries, competing saved paths,
write failure and reopening the card after a successful choice.
