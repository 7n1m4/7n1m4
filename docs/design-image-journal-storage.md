# Image Journal Storage

> **wave58 rewrite pointer:** Live homes: daemon card image-journal types (`crates/anima-core/src/cards.rs` `AiriImageJournal`); Flutter chat/composer (`apps/flutter/lib/features/chat/chat_composer_controller.dart`). AI image generation is disabled/stubbed (deprecated 2026-11-25); the journal is read-only history plus live apply/storage. Deleted `packages/stage-ui`/`stage-tamagotchi` paths below are historical (web-death C3, 2026-12-13).

> Architecture pointer. The **in-code types are the source of truth** for the
> journal record shape; this doc only maps the parts. The `ImageJournalEntry`
> fields live verbatim in the JSDoc of the type file.

## Where the truth lives (live homes first; deleted TS sources are historical)

| Concern | Live source (current tree) | Historical deleted TS source (reference only — paths do not exist) |
| :--- | :--- | :--- |
| Card flag (`extensions.airi.imageJournal.selfie`) | `AiriImageJournal` in `crates/anima-core/src/cards.rs`; Flutter chat/composer in `apps/flutter/lib/features/chat/chat_composer_controller.dart` | `packages/stage-ui/src/types/card.schema.ts` |
| Entry types / gallery / `image_journal` tool | No direct live equivalent verified in the Rust/Flutter tree beyond the card flag above; AI image generation is disabled/stubbed and the journal is read-only history plus live apply/storage per the pointer at top | `packages/stage-ui/src/types/image-journal.ts`; `packages/stage-ui/src/stores/background.ts`; `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/image-journal.ts` |

## Model

The image journal is a durable, append-only, per-character (`activeCardId`) art
history; the on-screen widget is a **viewport** into it, not the source of truth.
Entries are stored as background-store `journal` entries (blob-backed);
`image_journal.create` appends a new entry and `image_journal.apply` (or its
alias `set_as_background`) promotes one to the stage background (surfacing the active
background back into the proactivity/sensor layer as ambient self-context).

> Note: in-code `image_journal.create` image generation is currently gated off
> (deprecated); existing journal images remain and `apply` still switches to
> them. See `stores/modules/artistry.ts`.

## Related

- Card schema (`extensions.airi.imageJournal`): [`design-airi-card.md`](./design-airi-card.md)

## Relevant Skills

- [[airi-data-persistence]]
- [[airi-memory-image-journal]]
- [[airi-scenes-backgrounds]]