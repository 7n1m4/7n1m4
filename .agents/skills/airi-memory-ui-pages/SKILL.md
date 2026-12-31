---
name: airi-memory-ui-pages
description: >-
  Build and debug the native Rune Memory page: explicit scope modes, coherent
  snapshots, journal search, Legacy daily rebuilds, summary and echo edits, recall,
  cancellation, stale-result rejection, and user-safe failure rendering.
---

# Rune Memory page

The active memory UI is `apps/anima/src/memory.rs`. It is a Rune view over typed
`anima-runtime` operations, not a Flutter screen and not an RPC client. Follow
[AGENTS.md](../../../AGENTS.md). The old Flutter `MemoryScreen` and
`MemorySignalsScreen` are comparison history; do not add daemon calls or port
those widgets into the native page.

## Source map

- `Memory`, `ScopeMode`, `Section`, `Source`, `Request`, `Snapshot`, and
  `MemoryCancellation` define page state and request identity.
- `load` reads one scope snapshot: journal, summaries, character chips, and
  recall. `refresh`, `leave`, `request`, `set_scope`, and `Memory::complete`
  control lifecycle and stale-result handling.
- `mutation`, `append_journal`, `save_summary`, `save_chip`, `ask_delete`, and
  `confirm` for `Confirmation::Delete` are the user mutation paths.
- `journal_view`, `summaries_view`, `chips_view`, `recall_view`, and `view`
  render the four current sections and their empty/unavailable states.
- `apps/anima/tests/memory.rs` is the focused UI target. Key cases are
  `journal_search_clear_append_and_confirmed_delete_use_the_conversation_scope`,
  `scope_changes_clear_loaded_rows_confirmation_and_unsent_memory_text`,
  `character_search_clears_the_conversation_universe_and_blank_query_restores_its_entries`,
  `unavailable_semantic_recall_is_not_reported_as_an_empty_success`, and
  `a_failed_journal_write_keeps_the_draft_and_hides_database_details_on_retry`.

## Scope actions

- Conversation mode uses the selected card and active session. `load` reads the
  session metadata and rejects a mismatched `characterId`; the session's
  `universeId` becomes the universe filter.
- Character mode retains the card and drops the session dimension, allowing all
  universes for that character.
- Legacy mode uses `MemoryScope::default()`. Journal rows must have no character;
  the absent universe does not narrow this search. This is not a missing-card fallback.
- `set_scope` calls `clear_scope` before the new async load. This cancels the
  old request, clears rows, confirmation, search, and drafts, increments the
  scope revision, and prevents outgoing data from painting under the new mode.

## Request and mutation rules

- `Memory::begin` increments the request version and cancels any prior token.
  `Memory::complete` accepts only a matching version and `Source`. A stale
  success or error is ignored.
- A successful journal-only search changes only `Snapshot::journal`; summaries,
  chips and recall remain coherent for that source. A failed search invalidates
  the snapshot. For the same owner, keep the keyed query editable and Search
  available across repeated failures. Hide stale data, empty-success text and
  mutation controls until a retry revalidates ownership and reloads the snapshot.
  `Source` alone cannot prove the universe still matches. Full refresh, rejected
  ownership or a scope change invalidates this retry state.
  If a detached Like or Bookmark clears the query, follow `CardFlagsChanged`
  in `shell.rs`. Only Chat and Library need flag reads. Do not treat a flag
  write as a document change (`CardsChanged`) or a full resync.
  On recovery, check the first frame as well as the settled view. An exiting
  `memory-error` can still paint over Refresh after the data returns.
- `mutation` captures both `write_version` and `scope_revision`. It refuses to
  apply a completion after the page closes, scope changes, or another write
  supersedes it. Success refreshes the complete snapshot; failure keeps the
  editor draft and uses a static user-safe error.
- Delete confirmation stores the row owner and source. `confirm` for `Confirmation::Delete`
  rechecks both before calling the runtime and reports a false result as
  already removed.
- `view` suppresses the snapshot whenever the current shell selection differs
  from the stored source. `memory_row` renders the owner returned by runtime;
  never reconstruct it from the active card.

## Section behavior

- Journal search is debounced for typed changes and explicit on the Search
  button. Query matching and kind filtering are view concerns; runtime still
  owns scope and bounded scanning.
- Summary save validates a real calendar day and non-blank content before any
  runtime call. It is a manual row write, not a generation or rebuild action.
- Echo chips require a character scope and preserve opaque `chip_json`; malformed
  display payloads fall back to raw text.
- Recall has three meaningful states: no snapshot, `Unavailable` because no
  backend was supplied, and `Available` with zero or more hits. Do not render
  unavailable recall as an empty successful search.
- Legacy → Summaries offers **Rebuild Today** and **Ensure Yesterday**.
  Only chats with neither character nor universe qualify, unlike Legacy journal
  search. Explain the selected provider and global visibility before Confirm.
  Cancel, Escape, BrowserBack or a committed Back gesture dismisses the modal
  without starting work or leaving Memory. A held press must not approve a
  replacement review. Stop requests cancellation of running generation via
  `StoryCancellation`; it cannot recall history already sent to a provider or
  undo a committed write. Leaving Memory or changing scope retires the job.
  Refreshing the same scope invalidates an open review, not a running job.
- Story keeps its own scoped rebuilds and [event history](../airi-memory-event-log/SKILL.md).
  For the shared runtime's date, retention and no-change rules, see
  [short-term memory](../airi-memory-short-term/SKILL.md#generation-and-continuity).

## Failure checks

- Old rows flash after switching scope: inspect `clear_scope`, `Source::current`,
  `view` coherence, and request cancellation together.
- Search failure from scope A appears under scope B: inspect request version and
  source checks before changing error rendering.
- Spinner/status gets stuck: inspect `loading`, `writing`, and their guarded
  completion paths; do not introduce a second local cache.
- A success label lacks durable evidence: inspect the runtime row after the
  post-mutation refresh. Labels alone are not acceptance.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-app --features ui-test --test memory` for Rune
behavior and `cargo test --locked -p anima-runtime --test memory` for the typed
operations behind the page.
For typing through repeated failures and explicit Search recovery, use
`failed_debounced_journal_search_keeps_query_and_retries_from_search`.
For scope isolation, use
`failed_journal_search_retry_does_not_carry_the_query_across_scope_changes`.
`failed_journal_search_preserves_query_hides_details_and_refresh_recovers`
checks the separate Refresh path.
Filter the Rune Memory target to `legacy_rebuild_` for exact-owner writes,
repeat Ensure Yesterday, fresh consent on narrow and wide desktop fixtures, stopping a
provider stream and keeping saved rows when the provider is unavailable.

## Related native guides

- [airi-memory-systems](../airi-memory-systems/SKILL.md)
- [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md)
- [airi-memory-short-term](../airi-memory-short-term/SKILL.md)
- [airi-memory-echo-chips](../airi-memory-echo-chips/SKILL.md)
- [airi-memory-retrieval-engine](../airi-memory-retrieval-engine/SKILL.md)
