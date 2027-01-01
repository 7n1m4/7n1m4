---
name: anima-memory-grounding
description: >-
  Trace manual summary edits, confirmed Legacy daily actions in Rune Memory, Story rebuilds, local dates, retention, stale commits and chat grounding. Trace typed memory retrieval in anima-runtime and the Rune recall section: lexical search, optional embeddings, scope filtering, cancellation, unavailable-versus-empty results and the separate chat grounding path.
---

# Short-term memory in the native app

Memory edits stored summaries and offers daily generation in Legacy mode.
Story rebuilds for its selected scope. Chat can use the resulting rows. Follow
[AGENTS.md](../../../AGENTS.md); do not restore daemon verbs or a second cache.

## Source map

- `crates/anima-runtime/src/memory.rs`: `RuntimeHandle::summaries`,
  `upsert_summaries`, and `delete_summary`, plus `normalize_summary`,
  `require_owner`, and the `MemoryError` variants used for bounded validation.
- `apps/anima/src/memory.rs`: `load` reads summaries into `Snapshot`; `summaries_view`
  renders rows; `save_summary`, `save_summary_edit` and `confirm` for `Confirmation::Delete`
  change stored rows without invoking a provider.
- `crates/anima-runtime/tests/memory.rs`:
  `summary_batch_is_atomic_authoritative_and_durable`,
  `summary_globals_are_visible_but_foreign_or_global_ids_cannot_be_overwritten`,
  `summary_validation_applies_before_writes_and_accepts_exact_boundaries`, and
  `summary_listing_has_finite_defaults_and_scope_precedes_limit`.
- `apps/anima/tests/memory.rs`: `summary_form_validates_calendar_days_and_saves_a_real_scoped_summary`
  covers the Rune form and exact scope.

`apps/anima/src/story.rs` and the Legacy daily actions in `apps/anima/src/memory.rs`
call `RuntimeHandle::rebuild_summaries` in `crates/anima-runtime/src/story.rs`.
It uses `summarize_day_scoped` in `crates/anima-core/src/memory/short_term.rs`.

## Storage contract

- `MemoryScope` is the owner/filter. Listing a character admits matching rows
  and existing NULL-global rows; a concrete universe admits the matching
  universe and NULL-global rows. The legacy scope selects NULL dimensions only.
- Upserts require one to one hundred rows and validate the entire batch before
  opening the write transaction. IDs are trimmed and bounded, days must be
  real `YYYY-MM-DD` calendar dates, content is non-blank and bounded to 64 KiB,
  negative token estimates become zero, and source session IDs are capped at 32.
- A row's ID is the replacement key. Multiple rows for one day remain valid;
  there is no one-row-per-day claim. An existing ID cannot change owner, and a
  failed row rolls back the whole batch.
- Deletes require an exact owner and return `true` only when a row was removed.
  A false result is an already-absent row, not a runtime failure. Successful
  writes publish `AppEvent::MemoryChanged` and the page refreshes its snapshot.
- `save_summary` trims the submitted day/content for the write but keeps the
  editor draft if a mutation fails. It creates a row with empty provenance and
  does not call a model.

## Generation and continuity

Memory → Legacy → Summaries requires confirmation and a selected provider and
model. `MemoryScope::default()` here admits only history with both character
and universe unassigned. Malformed ownership is not unassigned. Generated
rows are global and may inform other chats.

Story → Daily summaries offers **Rebuild today**, **Fill yesterday if missing**
and **Rebuild all days**. Shared rows can appear in the list, but approval
covers only the chosen range and the character and universe from `story_scope`.
Refresh or a changed scope invalidates the review. A press begun on a dismissed
dialog cannot approve a replacement, even for the same range.

- `SummaryRange::Today` appends a block on eligible activity. An updated day
  in the result does not mean the old block was replaced. Retention counts
  distinct days for that exact owner and only runs after generation.
- `SummaryRange::Yesterday` uses `previous_local_day_key`, as does core's
  `ensure_yesterday_scoped`. Subtract a calendar day, not 24 hours across a
  clock change. Generate only for a missing day with eligible activity. Never
  prune, even on creation. No new block does not prove the day already exists.
- Neither daily action writes or publishes `MemoryChanged` on an idle day.
  Story's `SummaryRange::All` can still apply retention independently.

Rebuild stages local-day inputs for the selected owner. It checks cancellation,
provider success, source history and previous summaries before committing new
blocks and retention changes together. A failed provider call must not prune
records. This is an explicit operation, not an automatic nightly scheduler.
`build_system_prompt_inner` in `crates/anima-core/src/chat.rs` selects recent
UTC day keys and filters by the turn scope before formatting continuity. Check
both day boundaries when investigating an apparently missing summary.

## Failure checks

- A stale summary reappears: inspect `Memory::complete`, mutation revision
  guards, and the authoritative post-write `refresh`; do not patch a local list.
- A foreign summary is visible or overwritten: inspect both `summaries` scope
  SQL and `require_owner`; never solve this with view filtering.
- A malformed day is accepted: inspect `SummaryDraft::validated` in Rune and
  `normalize_summary` in runtime; both protect different entry points.
- A save success message has no row: inspect the persisted result after
  `upsert_summaries`; a label alone is not evidence of a successful mutation.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for storage semantics and
`cargo test --locked -p anima-app --features ui-test --test memory` for the Rune
summary form. For the provider path run `cargo test --locked -p anima-app --features ui-test --test story rebuilding_uses_the_selected_story_universe_and_renders_the_saved_real_summary`.
For Story consent, use the same `--test story` target with
`held_confirm_cannot_rebuild_a_remounted_summary_range` and
`refreshing_the_story_disarms_summary_consent`.
For local clock changes, filter `anima-core --lib` to
`previous_local_day_key_tracks_short_and_long_days`. In `anima-runtime --test story`,
use `daily_no_activity_keeps_excess_history_and_embeddings_but_all_still_prunes`,
`legacy_today_excludes_malformed_and_owned_sessions_and_retains_only_its_days`
and `yesterday_rebuild_is_idempotent_and_unavailable_provider_never_prunes`.

## Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md) for the pillar map.
- [anima-memory-core](../anima-memory-core/SKILL.md) for snapshot and
  mutation behavior.
- [anima-prompt-builder-engine](../anima-prompt-builder-engine/SKILL.md) for the
  chat consumer and prompt budget.

## Merged from anima-memory-retrieval-engine

## Retrieval in the native app

Retrieval is a typed in-process operation. The runtime owns candidate reads and
scope enforcement; Rune renders the result. There is no `retrieval.*` wire
surface. Follow [AGENTS.md](../../../AGENTS.md) and keep provider or embedding
choices in typed runtime code.

### Source map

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

### Current behavior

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

### Scope and ranking pitfalls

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

### Failure checks

- Recall says unavailable: check whether a typed caller supplied an embedding
  backend. This is not an empty-library result.
- Recall is empty with a backend: check scope, query, kind, and index rows before
  changing ranking.
- Old results appear after scope/query changes: inspect `MemoryCancellation`,
  `Memory::version`, `Source`, and `Memory::complete` together.
- A deleted row still retrieves: inspect the source/index transaction covered
  by `editing_or_deleting_summary_invalidates_existing_retrieval_index_durably`;
  do not hide the stale hit in Rune.

### Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for typed retrieval and
`cargo test --locked -p anima-app --features ui-test --test memory` for the Rune
recall/unavailable behavior.

### Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md) for lexical
  journal search and deletion.
- [anima-memory-core](../anima-memory-core/SKILL.md) for scope ownership.
- [anima-prompt-builder-engine](../anima-prompt-builder-engine/SKILL.md) for the
  separate scoped grounding and recent-topic paths.

