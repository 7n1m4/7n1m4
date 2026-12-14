# Spine Model Architecture & Integration

> **wave58 rewrite pointer:** Live home: Flutter native Spine channel (`packages/flutter_anima_render`, Linux) + `crates/anima-render/src/spine/`. Deleted `stage-ui-spine` Vue paths below are historical (web-death C3, 2026-12-13).

> Architecture pointer. The **in-code types and loaders are the source of truth**
> for the Spine package manifest, hit-area schema, and gesture engine; this doc
> only maps the parts. The `model0.json` schema and `SpineHitArea` shape live
> verbatim in the JSDoc of the files below.

## Where the truth lives

| Concern | Canonical source |
| :--- | :--- |
| Package / variant layout (`SpineModelLayout`, `SpineModelVariant`, `detectAllSpineLayouts`) | [`packages/stage-ui-spine/src/utils/spine-zip-loader.ts`](packages/stage-ui-spine/src/utils/spine-zip-loader.ts) |
| Interaction manifest (`SpineHitArea`: `spring`/`limits`/`follower`/`audio`) + gesture state machine | [`packages/stage-ui-spine/src/composables/spine/gesture-interaction.ts`](packages/stage-ui-spine/src/composables/spine/gesture-interaction.ts) |
| Scene model (parses `model0.json` `hit_areas`/`motions`/`options.scale_factor`) | [`packages/stage-ui-spine/src/components/scenes/spine/Model.vue`](packages/stage-ui-spine/src/components/scenes/spine/Model.vue) |
| Store (`availableVariants`/`availableSkins`, `hitDetectionMode`, `radialHitRadius`) | [`packages/stage-ui-spine/src/stores/spine.ts`](packages/stage-ui-spine/src/stores/spine.ts) |
| Emotion ↔ animation mapping | [`packages/stage-ui-spine/src/constants/emotions.ts`](packages/stage-ui-spine/src/constants/emotions.ts) |

## Model

A Spine character is a single ZIP with one subdirectory per **outfit/variant**
(skeleton `.skel`/`.json` + `.atlas` + textures + an optional `model0.json`
manifest) and shared root-level audio. Internal **skins** (attachments/weapons)
are compiled into the skeleton and exposed via `availableSkins`.

`model0.json` (parsed at runtime by `Model.vue`) declares `hit_areas[]`
(per-bone interaction zones with spring-damper `limits` and `follower` bones)
and `motions` (interaction → animation clip + SFX). The gesture engine resolves
`pull` / `tap` / `pat` / `tickle` / `smash` from `hit_area.type` and name, using
`hitDetectionMode` (`bounds` | `radial`) and `radialHitRadius` from the store.

AI actors drive the model via `<|ACT: ...|>` tokens (emotion / motion / vfx),
mapped to animations by `constants/emotions.ts` and played through the store's
one-shot / idle tracks.

## Native runtime (Flutter/Linux)

The native Spine path is separate from the web/stage-ui Spine above. The
`flutter_anima_render` Linux plugin registers
`org.moeru.airi/anima/model/spine` backed by `AIRI_RENDER_KIND_SPINE` in
`crates/anima-render/cpp/render_contract.cpp`, which drives the vendored
spine-cpp runtime through `cpp/spine_shell.{h,cpp}` (`airi_spine_create`,
`airi_spine_load`, `airi_spine_update`, `airi_spine_collect_draws`,
`airi_spine_destroy`). Assets arrive as a single bundle blob whose first byte
is `AIRI_RENDER_KIND_SPINE` (`0x01`), followed by an `skel_is_binary` flag,
the little-endian `.skel`/`.json` length and bytes, then the `.atlas` length
and bytes. The plugin mints one platform texture per atlas page plus the
shaded output page; Dart holds only the opaque texture id. The Spine channel
is wired but has no end-to-end desktop integration coverage yet; the web
runtime remains the reference for hit-testing and gesture semantics.

Live2D is not part of this document; see `design-live2d-legal-gate.md` and
`live2d-integration-notes.md`.

## Related

- Card schema & `extensions.airi`: [`design-airi-card.md`](./design-airi-card.md)

## Relevant Skills

- [[airi-character-rendering]]
- [[airi-vrm-vhack-studio]]