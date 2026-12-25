---
name: airi-memory-retrieval-engine
description: >-
  Trace typed memory retrieval in anima-runtime and the Rune recall section,
  including lexical search, optional embeddings, scope filtering, cancellation,
  unavailable-versus-empty results, and the separate chat grounding path.
---

# Retrieval in the native app

Retrieval is a typed in-process operation. The runtime owns candidate reads and
scope enforcement; Rune renders the result. There is no `retrieval.*` wire
surface. Follow [AGENTS.md](../../../AGENTS.md) and keep provider or embedding
choices in typed runtime code.

## Source map

- `crates/anima-runtime/src/memory.rs`: `MemorySource`, `RetrievalResult`,
  `MemoryCancellation`, and `RuntimeHandle::retrieve_memories`. An absent
  backend returns `RetrievalResult::Unavailable`; a supplied backend delegates
  hybrid ranking to the existing core retrieval service while retaining the
  runtime operation guard and cancellation.
- `apps/anima/src/memory.rs`: `load` requests recall for the current
  `MemoryScope`; `recall_view` distinguishes unavailable recall from an
  available empty result and from returned `RetrievedMemory` rows.
- `crates/anima-runtime/tests/memory.rs`:
  `retrieval_distinguishes_unavailable_empty_and_scoped_semantic_hits`,
  `retrieval_lexical_fallback_skips_unneeded_provider_and_keeps_live_text`,
  `cancelled_query_cannot_publish_old_results_and_next_query_is_independent`,
  `retrieval_null_dimensions_are_global_only_and_never_all_characters`, and
  `editing_or_deleting_summary_invalidates_existing_retrieval_index_durably`.

`crates/anima-core/src/memory/retrieval.rs` and its embedding module are
comparison roots for the retained hybrid algorithm. The old Flutter and daemon
retrieval clients are retired transport history; do not restore their stubs or
invent a new IPC adapter.

## Current behavior

- `RuntimeHandle::search_journal` is a separate lexical journal operation. It
  lowercases a trimmed query, filters the exact character and optional universe
  before the bounded scan, omits stored vectors from returned rows, and returns
  `JournalSearch { entries, truncated }`.
- `retrieve_memories` is explicit about backend availability. It never selects a
  provider implicitly and never writes memory. With a backend, core ranking can
  use stored vectors plus lexical overlap; an embedding failure degrades to
  lexical scoring. Database/runtime errors remain errors.
- Empty query and zero `top_k` produce no hits. A successful empty result means
  the selected scope had no matching records; `Unavailable` means no backend
  was supplied. Do not show these as the same state.
- `MemoryCancellation` cancels an in-flight provider/search operation. The Rune
  request version and source checks additionally prevent a late result from
  replacing a newer scope snapshot.
- The current Rune `load` calls `retrieve_memories` with `backend: None`, so the
  Recall tab is intentionally unavailable while journal search remains useful.
  Chat independently checks card opt-in and a usable embedding backend in
  `crates/anima-core/src/chat.rs`. An unavailable Recall tab does not prove
  that chat omitted all memory context.

## Scope and ranking pitfalls

- `MemoryScope::default()` is the explicit legacy/global owner. It must not
  become “all characters.” Null dimensions in core retrieval admit only the
  corresponding global rows.
- A character scope with no universe searches all universes for that character;
  a concrete universe narrows both dimensions. Keep the SQL/repository filter
  before the result limit.
- Do not attach vectors, provider errors, paths, or credentials to a Rune row.
  The runtime result carries only the display fields required by the page.
- Do not reintroduce 5W expansion, a background indexer, or an automatic
  embedding call on journal append. The current runtime accepts an optional
  caller-supplied vector and otherwise preserves lexical behavior.

## Failure checks

- Recall says unavailable: check whether a typed caller supplied an embedding
  backend. This is not an empty-library result.
- Recall is empty with a backend: check scope, query, kind, and index rows before
  changing ranking.
- Old results appear after scope/query changes: inspect `MemoryCancellation`,
  `Memory::version`, `Source`, and `Memory::complete` together.
- A deleted row still retrieves: inspect the source/index transaction covered
  by `editing_or_deleting_summary_invalidates_existing_retrieval_index_durably`;
  do not hide the stale hit in Rune.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for typed retrieval and
`cargo test --locked -p anima-app --features ui-test --test memory` for the Rune
recall/unavailable behavior.

## Related native guides

- [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md) for lexical
  journal search and deletion.
- [airi-memory-systems](../airi-memory-systems/SKILL.md) for scope ownership.
- [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md) for the
  separate scoped grounding and recent-topic paths.
