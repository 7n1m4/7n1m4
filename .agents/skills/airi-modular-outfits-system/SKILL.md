---
name: airi-modular-outfits-system
description: >-
  Implement/debug card outfits and display-model wardrobe slots: AiriOutfit
  persistence via cards.outfits.set, outfit expression transitions (retired Rust transition helper; verb remains live),
  meshes/expressions/defaultEnabled authoring, saved metadata versus active
  playback. Mesh authoring UI uses airi-model-customizer; Live2D change_cos
  execution uses airi-live2d-dsl-interpreter.
---

# Modular Outfits System

Rust daemon owns outfit data; Flutter is the sole UI. Two distinct stored
surfaces — do not conflate them, and check which one a symptom names first.

## 1. Card outfits (`extensions.airi.outfits[]`)

- Schema `AiriOutfit` / `AiriExtension::outfits` in
  `crates/anima-core/src/cards.rs`: `id`, `name`, camelCase `icon`, `tag`,
  `meshes`, `expressions`, `defaultEnabled` — and wire key `type`, which maps
  to Rust field `outfit_type` (`base`|`overlay`). Unknown keys survive via
  `#[serde(flatten)] extra`; there is no typed `displayModelId` field.
- Write verb: gated `cards.outfits.set` (`crates/anima-daemon/src/gateway.rs`)
  → `CoreService::card_outfits_set` (`crates/anima-daemon/src/core.rs`).
  Rejects non-array/non-object `outfits` or a missing card before any write.
  It splices only the outfits array, preserving sibling keys at the original
  location: first AIRI object (`/data/extensions/airi` before
  `/extensions/airi`), else a top-level `/outfits` array only when the
  canonical list is absent/null. **An existing `extensions` object is
  required** on that path (`card has no extensions object` otherwise); only
  `airi` itself is auto-created.
- Flutter caller `CardsScreen._selectOutfit`
  (`apps/flutter/lib/features/cards/cards_screen.dart`) →
  `DaemonClient.cardsOutfitsSet`
  (`apps/flutter/lib/daemon_client/daemon_client.dart`, `{id, outfits}`).
  Selection persists only `defaultEnabled` flags (chosen `true`, others
  `false`) — no separate active-outfit field. Guards: silent return while
  busy, on null/empty outfit or card id, or undecodable draft; refuses the
  call (`Fix and save the outfit list before selecting an outfit.`) unless
  `_outfitList(_detail)?.length == _outfits.length` (saved detail vs loaded
  list), the draft outfit list is non-null with every entry a
  `Map<String, dynamic>`, and the chosen id occurs exactly once in both the
  draft and `_outfits` — an unreadable entry blocks rather than drops.
  On success only the draft's outfit flags are rewritten and re-encoded, so
  unsaved JSON edits stay in the editor, out of the payload and storage,
  until an explicit save; state refreshes from `_initialActiveOutfit(applied)`.

## 2. Display-model wardrobe slots

`outfits[]` on a catalog row in the `stage-model` settings section, authored
in `apps/flutter/lib/features/models/model_customizer_screen.dart`
(`_addOutfit`, `_deleteOutfit`, `_outfitRows`): max 8 slots, VRM rows only.
Edits write the whole section via `settings.set`, reverting on failure;
wrong-typed fields fail closed and write nothing. Independent of card outfits.

## 3. Active playback (separate from saved metadata)

The former Rust outfit transition helper in `crates/anima-core/src/cards.rs`
retired with no live successor; saved outfit metadata persists via the
`cards.outfits.set` verb above. No consumer was found in
`apps/flutter/lib/features/stage/` or `crates/anima-render/src/vrm/` — runtime
mesh switching is unconfirmed, not implied by saved state.

## Invariants

Index by stable `id`, never name/position. Preserve wrapped vs flat paths and
apply order (clear other-base before target). Selection ≠ save: unsaved draft
edits must survive outfit selection locally.

## Verify

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchor: `apps/flutter/test/tdd/w240_model_customizer_screen_tdd_test.dart` (wardrobe slots; card outfits stay on `cards_crud_test.dart` below).

- Repo root: `cargo test --locked -p anima-daemon card_outfits_set` (outfit persistence; the former transition-helper test retired with the helper)
- Repo root: `cargo test --locked -p anima-daemon card_outfits_set_reopens_at_the_original_source`
- `apps/flutter`: `flutter test test/cards_crud_test.dart --name outfit`
  (reopen survival, draft preservation, unreadable-entry guard)
- `apps/flutter`: `flutter test test/model_customizer_screen_test.dart`

## Peers

`../airi-card-schema/SKILL.md` · `../airi-model-customizer/SKILL.md` ·
`../airi-card-manager-hub/SKILL.md` · `../airi-character-rendering/SKILL.md` ·
`../airi-live2d-dsl-interpreter/SKILL.md`
