# Text Journal Storage (pointer)

> **wave58 rewrite pointer:** Live homes: daemon journal (`crates/anima-core/src/memory/journal.rs`, `journal.append`/`journal.search`); Flutter memory screen. The `packages/stage-ui` repo README pointer below was deleted (web-death C3, 2026-12-13). Sacred Journal Rule (append-only) retained.

**Status:** accepted proposal, implemented; the technical content moved into code.

The `text_journal` capability — `TextJournalEntry` record shape, per-user IndexedDB
storage, merge/LWW persistence, the `write`/`search` tool surface, keyword + layered
semantic retrieval, proactivity and UI rules, and the phase plan — is documented in
[`packages/stage-ui/src/database/repos/README-text-journal.md`](../packages/stage-ui/src/database/repos/README-text-journal.md).

Persisted key and merge inventory: [`docs/data-catalog.md`](./data-catalog.md) §1.6.

Skills: `airi-data-persistence`, `airi-memory-text-journal`.