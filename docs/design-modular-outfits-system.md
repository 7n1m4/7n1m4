# Design: Modular Outfits & Accessories System

> **wave58 rewrite pointer:** Live homes: daemon outfit metadata (`crates/anima-core/src/cards.rs`, `cards.outfits.set`); Flutter cards/stage (`apps/flutter/lib/features/cards/`, `apps/flutter/lib/features/stage/`). Deleted `packages/stage-ui` schema/store paths below are historical (web-death C3, 2026-12-13).

> Architecture pointer. The **in-code schema and store are the source of truth**
> for the outfit data model and switching logic; this doc only maps the parts.
> The `AiriOutfit` shape lives verbatim in the JSDoc of the files below.

## Where the truth lives (live homes first; deleted TS sources are historical)

| Concern | Live source (current tree) | Historical deleted TS source (reference only — paths do not exist) |
| :--- | :--- | :--- |
| Outfit schema / runtime type | `AiriOutfit` / `AiriOutfitType` in `crates/anima-core/src/cards.rs`; written via `cards.outfits.set` (daemon gateway) | `packages/stage-ui/src/types/card.schema.ts` (`AiriOutfitSchema`); `packages/stage-ui/src/stores/modules/airi-card.ts` (`applyOutfit(id)`) |
| Wardrobe editor UI | Flutter model customizer `apps/flutter/lib/features/models/model_customizer_screen.dart`; cards UI `apps/flutter/lib/features/cards/cards_screen.dart` | `packages/stage-ui/src/components/scenarios/settings/model-settings/` (`vrm-expressions.vue`, `ModelCustomizer.vue`) |
| Stage wardrobe view | Flutter stage/control strip `apps/flutter/lib/features/stage/stage_control_strip.dart` | `packages/stage-ui/src/components/scenarios/layout/ControlStrip.vue` |

## Model (see JSDoc for fields)

An outfit is a named bundle of blendshape weights (`expressions: Record<string, number>`)
with `type: 'base' | 'overlay'`.

- **Base** outfits are *exclusive*: applying one zeroes the expressions of every
  other base outfit first ("net zero"), preventing overlapping-clothes artifacts.
- **Overlay** outfits are *additive*: they toggle on top of the current state.

## Related

- Card schema & `extensions.airi.outfits`: [`design-airi-card.md`](./design-airi-card.md)

## Relevant Skills

- [[airi-modular-outfits-system]]