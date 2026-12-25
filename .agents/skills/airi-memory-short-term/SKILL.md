---
name: airi-memory-short-term
description: >-
  Trace scoped daily-summary editing in Rune Memory, explicit provider-backed
  Story rebuilds, retention, stale commits and recent summary context in chat.
---

# Short-term memory in the native app

Memory edits stored summaries. Story can explicitly rebuild summaries from chat
history. Chat can consume the resulting rows on later turns. Follow
[AGENTS.md](../../../AGENTS.md); do not restore daemon verbs or a second cache.

## Source map

- `crates/anima-runtime/src/memory.rs`: `RuntimeHandle::summaries`,
  `upsert_summaries`, and `delete_summary`, plus `normalize_summary`,
  `require_owner`, and the `MemoryError` variants used for bounded validation.
- `apps/anima/src/memory.rs`: `load` reads summaries into `Snapshot`; `summaries_view`
  renders rows; `save_summary`, `valid_day`, and `delete_confirmed` are the
  manual actions. `save_summary` explicitly says it does not run a generation
  job.
- `crates/anima-runtime/tests/memory.rs`:
  `summary_batch_is_atomic_authoritative_and_durable`,
  `summary_globals_are_visible_but_foreign_or_global_ids_cannot_be_overwritten`,
  `summary_validation_applies_before_writes_and_accepts_exact_boundaries`, and
  `summary_listing_has_finite_defaults_and_scope_precedes_limit`.
- `apps/anima/tests/memory.rs`: `summary_form_validates_calendar_days_and_saves_a_real_scoped_summary`
  covers the Rune form and exact scope.

`apps/anima/src/story.rs` invokes `RuntimeHandle::rebuild_summaries` in
`crates/anima-runtime/src/story.rs`. That path calls the provider-backed
`summarize_day_scoped` service in `crates/anima-core/src/memory/short_term.rs`.
The manual Memory form does not call it.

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
- A malformed day is accepted: inspect `valid_day` in Rune and
  `normalize_summary` in runtime; both protect different entry points.
- A save success message has no row: inspect the persisted result after
  `upsert_summaries`; a label alone is not evidence of a successful mutation.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for storage semantics and
`cargo test --locked -p anima-app --features ui-test --test memory` for the Rune
summary form. For the provider path run `cargo test --locked -p anima-app --features ui-test --test story rebuilding_uses_the_selected_story_universe_and_renders_the_saved_real_summary`.

## Related native guides

- [airi-memory-systems](../airi-memory-systems/SKILL.md) for the pillar map.
- [airi-memory-ui-pages](../airi-memory-ui-pages/SKILL.md) for snapshot and
  mutation behavior.
- [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md) for the
  chat consumer and prompt budget.
