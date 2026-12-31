---
name: airi-memory-text-journal
description: >-
  Implement and debug the native append-only text journal through
  anima-runtime and Rune, including exact scope, Unicode-safe search, bounded
  scans, explicit deletion, opaque embedding privacy, and stale-request guards.
---

# Text journal in the native app

The journal is durable user text owned by `anima-runtime`; Rune only edits and
renders it. Follow [AGENTS.md](../../../AGENTS.md). The old daemon `journal.*`
verbs and Flutter client are historical comparison material, not development
surfaces.

## Source map

- `crates/anima-runtime/src/memory.rs`: `RuntimeHandle::append_journal`,
  `search_journal`, and `delete_journal`; `MemoryScope`, `MemoryCancellation`,
  `JournalSearch`, and `MemoryError` define the typed contract.
- `apps/anima/src/memory.rs`: `load`, `journal_view`, `append_journal`,
  `visible_journal`, `ask_delete`, and `confirm` trace the actual Rune actions.
  `confirm` checks the confirmation generation. For `Confirmation::Delete`,
  it calls `delete_journal` for `RowKind::Journal` only if the source and scope
  revision still match. Kind filtering is presentation-only.
- `apps/anima/tests/memory.rs`: `journal_search_clear_append_and_confirmed_delete_use_the_conversation_scope`,
  `character_search_clears_the_conversation_universe_and_blank_query_restores_its_entries`,
  `scope_changes_clear_loaded_rows_confirmation_and_unsent_memory_text`, and
  `a_failed_journal_write_keeps_the_draft_and_hides_database_details_on_retry`.
- `crates/anima-runtime/tests/memory.rs`:
  `journal_scope_search_and_explicit_delete_survive_reopen`,
  `journal_queries_are_independent_and_blank_query_restores_scoped_rows`,
  `journal_scan_finds_old_match_and_filters_scope_before_limit`,
  `normalized_unicode_scope_round_trips_without_prefix_or_case_matches`, and
  `invalid_append_and_closed_runtime_are_errors_not_empty_libraries`.

`crates/anima-core/src/memory/journal.rs` is a comparison facade for the
append-only kind contract. It is not a reason to add a second runtime service
or transport path.

## Journal contract

- `append_journal` rejects blank text and non-finite or over-dimension vectors,
  then calls the existing typed journal service. It preserves content verbatim,
  accepts the four `JournalKind` values, and performs no provider call when the
  embedding argument is absent.
- Journal search trims and lowercases the query for Unicode substring matching,
  filters exact character ownership and an optional universe before scanning,
  orders newest first, and returns only display fields. Stored vectors never
  leave the runtime. `JournalSearch::truncated` signals the row/byte scan cap;
  an empty `entries` vector means no match.
- A character with no universe searches all universes for that character. A
  concrete universe narrows the search. The legacy scope selects NULL-character
  rows across universes. Deletion still requires the exact row owner.
- `delete_journal` is the explicit user deletion exception to append-only
  editing. It requires the exact owner, removes the matching retrieval index in
  the same transaction, and returns `false` for a missing or foreign ID.
- Rune keeps the original draft on a failed write, clears it only when the
  submitted text still matches after success, and reloads the authoritative
  snapshot. Delete always asks for confirmation.

## Search and stale-result behavior

`Memory::begin_search` captures the current snapshot scope and a new request
version. `MemoryCancellation` stops the old operation; `Memory::complete` also
rejects an old version or source. `visible_journal` applies the current kind
filter and a temporary lowercase substring filter while a new query is pending,
so old rows cannot masquerade as fresh matches.

Do not move filtering after a bounded scan, reuse a prior query's entries for a
blank query, or replace a failed search with an empty list. Those changes hide
scope and persistence failures.

## Failure checks

- Cross-character/universe result: inspect the `MemoryScope` passed to
  `search_journal` and the SQL filter before changing UI code.
- Missing old match: inspect `JOURNAL_SCAN_ROWS` and `JOURNAL_SCAN_BYTES` and
  the `truncated` flag; narrow scope or query before changing limits.
- Embedding exposed in Rune: inspect `StoredJournalEntry` construction in
  `search_journal`; results must set `embedding: None`.
- Draft lost after a write error: inspect `mutation` and `append_journal`; do
  not clear text on failure or expose raw database details.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for typed journal behavior
and `cargo test --locked -p anima-app --features ui-test --test memory` for Rune
search, append, scope, and deletion actions.

## Related native guides

- [airi-memory-systems](../airi-memory-systems/SKILL.md)
- [airi-memory-ui-pages](../airi-memory-ui-pages/SKILL.md)
- [airi-memory-retrieval-engine](../airi-memory-retrieval-engine/SKILL.md)
