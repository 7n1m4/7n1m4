# AIRI Character Card Architecture & Import/Export

> **wave58 rewrite pointer:** Live homes: daemon card schema/CRUD (`crates/anima-core/src/cards.rs`, `cards.*` RPC in `crates/anima-daemon/src/gateway.rs`); Flutter cards screen (`apps/flutter/lib/features/cards/cards_screen.dart`). Deleted `packages/stage-ui` paths below are historical (web-death C3, 2026-12-13).

> Architecture pointer. The **in-code schema is the source of truth** for card
> structure and business detail; this doc only maps the moving parts and links
> the canonical code. Examples and code live verbatim in the JSDoc of the files
> below.

## Where the truth lives (live homes first; deleted TS sources are historical)

| Concern | Live source (current tree) | Historical deleted TS source (reference only — paths do not exist) |
| :--- | :--- | :--- |
| Card schema / `extensions.airi` types incl. outfits | `AiriCard`/`AiriExtension`/`AiriOutfit` in `crates/anima-core/src/cards.rs` | `packages/stage-ui/src/types/card.schema.ts` — `AiriCardSchema`, `AiriExtensionSchema`, `AiriOutfitSchema` |
| Card CRUD / import-export state | Daemon `cards.*` RPCs in `crates/anima-daemon/src/gateway.rs`; Flutter `apps/flutter/lib/features/cards/cards_screen.dart` | `packages/stage-ui/src/stores/modules/airi-card.ts` (Pinia store, `applyOutfit`) |
| CCv2/V3 codec | Daemon card schema/serialization in `crates/anima-core/src/cards.rs` | `packages/ccc/src/` — `exportToJSON` in `export/json.ts` |
| Image journal config types | `AiriImageJournal` in `crates/anima-core/src/cards.rs` | `packages/stage-ui/src/types/image-journal.ts` |

## Shape (see JSDoc for the full field list)

An `AiriCard` is a SillyTavern / Character Card Spec V2/V3 `Card` (from
`@proj-anima/ccc`) with AIRI features under `extensions.airi` (`AiriExtension`).
`AiriExtension` groups: `modules` (consciousness / speech / display-model /
background bindings), `cognition`, `heartbeats`, `dreamState`,
`shortTermMemory`/`lifetimeMemory`, `screenWatching`, `textJournal`, `sandbox`,
`toolCallReflection`, grounding flags, `generation`, `acting`
(+ pacing / cadence / cue allowlist / stickers), `stickers`, `outfits`,
`artistry`, `agents`, `imageJournal`, `visual_assets`, `active_concepts`,
`active_state`, `voice_profiles`, `rwkv`. Both the schema and the store are
**loose** — unknown keys survive import/export round-trips.

## Import / export pipeline

- **PNG (SillyTavern V2)** and **JSON (AIRI v1 / CCv2 / CCv3)**: import parses
  the `chara` tEXt chunk or JSON, normalizes greetings/`messageExample`, then
  validates through `AiriCardSchema`; export builds CCv3 via `exportToJSON()`
  (never hand-rolled) and embeds it.
- **ZIP package (v1 upstream / v2 fork)**: `manifest.json` + `card.json`
  (CCv3 via `exportToJSON`) + `models/` + optional `voices/`, `states/`,
  `memories/`. v1 (`format: "airi-character-card"`) stays clean CCv3 for
  upstream; v2 (`format: "airi-card-package"`) is fork-only multi-model. Built
  with `jszip`. Tachie portraits are **not** bundled. Live2D, Spine and MMD are
  not avatars any more; see the [Open Avatar Stage](./design-vrm-only-build.md).
- **Live snapshot**: PNG export composites a live VRM or Inochi2D preview into a
  fixed framed canvas.

## Related

- Modular outfits & accessories: [`design-modular-outfits-system.md`](./design-modular-outfits-system.md)
- Avatar formats: [`design-vrm-only-build.md`](./design-vrm-only-build.md)
- Image journal storage: [`design-image-journal-storage.md`](./design-image-journal-storage.md)
- Storage layer detail: [`data-catalog.md`](./data-catalog.md)

## Relevant Skills

- [[airi-card-editor-wizard]]
- [[airi-card-schema]]
- [[airi-modular-outfits-system]]