---
name: anima-memory-core
description: >-
  Map native memory ownership across the Rune Memory page and anima-runtime, then build and debug that page: journal, summaries, echo chips, recall, scope modes, coherent snapshots, scope transitions, cancellation, stale-result rejection and user-safe failure rendering. Trace the append-only text journal with Unicode-safe search, bounded scans, explicit deletion, opaque embedding privacy and stale-request guards; verify explicitly created echo chips, character/universe scope and opaque payloads. Distinguish Legacy daily actions, Story rebuilds and events from chat grounding.
---

# Native memory systems map

Rune (`apps/anima`) owns view state and user actions; `anima-runtime` owns
profile operations. Core supplies storage services and chat grounding. No
internal IPC or Flutter fallback is involved. Follow
[AGENTS.md](../../../AGENTS.md).

## Pillar map

| Pillar | Native owner | Rune surface | Current status |
| --- | --- | --- | --- |
| Journal | `crates/anima-runtime/src/memory.rs`: `append_journal`, `search_journal`, `delete_journal` | `append_journal`, `journal_view`, `confirm` for `Confirmation::Delete` in `apps/anima/src/memory.rs` | Active, append-only storage with explicit deletion |
| Summaries | `summaries`, `upsert_summaries`, `delete_summary` in `crates/anima-runtime/src/memory.rs`; `rebuild_summaries` in `crates/anima-runtime/src/story.rs` | Memory edits rows; Legacy → Summaries confirms daily generation; Story rebuilds its selected scope | Rebuild validates source and scope before commit |
| Echo chips | `echo_chips`, `upsert_echo_chip`, `delete_echo_chip` | `chips_view`, `save_chip` | Active manual opaque chips |
| Recall | `retrieve_memories` and `RetrievalResult` | `recall_view` | Typed seam active; current page supplies no backend, so it reports unavailable |
| Events | `EventLogService` via `crates/anima-runtime/src/story.rs` | Story event history, confirmed clear | In memory, newest first, profile-wide, 500 entries |
| Prompt grounding | `crates/anima-runtime/src/chat.rs` → `crates/anima-core/src/chat.rs` | Send in Chat | Recent summaries, optional retrieval and recent topics use the admitted session scope |

The Memory page is not the sole consumer. Look in Story for rebuilds and event
history, and inspect the outgoing provider request for prompt behavior. Neither
an unavailable Recall tab nor an empty journal rules out scoped chat grounding.

## Scope model

`apps/anima/src/memory.rs` uses three explicit modes:

- `Conversation`: `Source::current` carries the selected card and session. The
  loader reads session metadata, rejects a session whose `characterId` conflicts
  with the selected card, and derives the universe from `universeId`.
- `Character`: the selected card is retained while the session dimension is
  absent, so journal and summary reads cover that character's universes.
- `Legacy`: no character or universe is selected. Journal search matches
  NULL-character rows across universes; do not infer the same filter for recall.
  Rebuild Today and Ensure Yesterday instead require **both** dimensions to be
  unassigned. A global summary can inform other chats without granting the
  rebuild access to their history.

`MemoryScope` trims identifiers, turns empty values into NULL, and rejects
identifiers over 128 characters. Null is a deliberate owner/filter state; it
never means “all characters.” Journal queries use exact character matching and
an optional universe filter. Summary and chip visibility retain their existing
NULL-global behavior. Mutations require exact ownership.

## Request and mutation flow

1. `refresh` or a scope/search action creates a revisioned `Request` with a
   `MemoryCancellation` token.
2. `load` performs the selected journal read, then summaries, chips, and recall
   for one coherent `Snapshot`.
3. `Memory::complete` accepts a result only when request version and `Source`
   still match; a journal-only search replaces only the journal portion of the
   existing snapshot.
4. `mutation` captures the scope revision and write version, invokes one typed
   runtime method, then refreshes the complete snapshot on success. A stale or
   closed page cannot paint a late result.
5. `MemoryChanged` is a runtime notification after durable writes; it is not a
   memory data channel and must not become an event-log substitute.

## Invariants and failure boundaries

- A successful empty list is different from `MemoryError`, `Cancelled`, or
  retrieval `Unavailable`. Keep those states visible to the user.
- Scope changes clear rows, confirmation, search, and unsent drafts immediately.
  This prevents an outgoing character/universe from appearing under a new one.
- Rows render their returned owner after `MemoryScope::new`; the view does not
  reconstruct ownership from the active selection.
- Journal content is immutable after append. Summary and chip writes are
  explicit user mutations with exact-owner checks.
- Daily actions use `StoryCancellation`, not the snapshot's `MemoryCancellation`.
  Neither Legacy nor Story schedules background generation. Event history is
  not durable storage. Verify chat grounding with
  a captured provider request, not a list of rows visible in Memory.

## Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-app --features ui-test --test memory` for Rune
scope/snapshot actions and
`cargo test --locked -p anima-runtime --test memory` for typed storage and
retrieval. The named tests in the pillar guides are the narrow follow-ups.

## Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-grounding](../anima-memory-grounding/SKILL.md)
- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-grounding](../anima-memory-grounding/SKILL.md)
- [anima-prompt-builder-engine](../anima-prompt-builder-engine/SKILL.md)

## Merged from anima-memory-ui-pages

## Rune Memory page

The active memory UI is `apps/anima/src/memory.rs`. It is a Rune view over typed
`anima-runtime` operations, not a Flutter screen and not an RPC client. Follow
[AGENTS.md](../../../AGENTS.md). The old Flutter `MemoryScreen` and
`MemorySignalsScreen` are comparison history; do not add daemon calls or port
those widgets into the native page.

### Source map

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

### Scope actions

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

### Request and mutation rules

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

### Section behavior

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
- Story keeps its own scoped rebuilds and [event history](../anima-memory-event-log/SKILL.md).
  For the shared runtime's date, retention and no-change rules, see
  [short-term memory](../anima-memory-grounding/SKILL.md#generation-and-continuity).

### Failure checks

- Old rows flash after switching scope: inspect `clear_scope`, `Source::current`,
  `view` coherence, and request cancellation together.
- Search failure from scope A appears under scope B: inspect request version and
  source checks before changing error rendering.
- Spinner/status gets stuck: inspect `loading`, `writing`, and their guarded
  completion paths; do not introduce a second local cache.
- A success label lacks durable evidence: inspect the runtime row after the
  post-mutation refresh. Labels alone are not acceptance.

### Focused checks for the coordinator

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

### Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-grounding](../anima-memory-grounding/SKILL.md)
- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-grounding](../anima-memory-grounding/SKILL.md)


## Merged from anima-memory-text-journal

## Text journal in the native app

The journal is durable user text owned by `anima-runtime`; Rune only edits and
renders it. Follow [AGENTS.md](../../../AGENTS.md). The old daemon `journal.*`
verbs and Flutter client are historical comparison material, not development
surfaces.

### Source map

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

### Journal contract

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

### Search and stale-result behavior

`Memory::begin_search` captures the current snapshot scope and a new request
version. `MemoryCancellation` stops the old operation; `Memory::complete` also
rejects an old version or source. `visible_journal` applies the current kind
filter and a temporary lowercase substring filter while a new query is pending,
so old rows cannot masquerade as fresh matches.

Do not move filtering after a bounded scan, reuse a prior query's entries for a
blank query, or replace a failed search with an empty list. Those changes hide
scope and persistence failures.

### Failure checks

- Cross-character/universe result: inspect the `MemoryScope` passed to
  `search_journal` and the SQL filter before changing UI code.
- Missing old match: inspect `JOURNAL_SCAN_ROWS` and `JOURNAL_SCAN_BYTES` and
  the `truncated` flag; narrow scope or query before changing limits.
- Embedding exposed in Rune: inspect `StoredJournalEntry` construction in
  `search_journal`; results must set `embedding: None`.
- Draft lost after a write error: inspect `mutation` and `append_journal`; do
  not clear text on failure or expose raw database details.

### Focused checks for the coordinator

Do not run checks in this lane. Use
`cargo test --locked -p anima-runtime --test memory` for typed journal behavior
and `cargo test --locked -p anima-app --features ui-test --test memory` for Rune
search, append, scope, and deletion actions.

### Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-core](../anima-memory-core/SKILL.md)
- [anima-memory-grounding](../anima-memory-grounding/SKILL.md)


## Merged from anima-memory-echo-chips

## Echo chips in the native app

Echo chips are durable, user-authored fragments. The active implementation is a
single Rust process: Rune owns the page state and `anima-runtime` owns the
SQLite operation. There is no `echo.*` transport or client/server boundary.
Follow [AGENTS.md](../../../AGENTS.md) for the native app protocol and scope
rules.

### Source map

- `crates/anima-runtime/src/memory.rs`: `MemoryScope`, `echo_chips`,
  `upsert_echo_chip`, and `delete_echo_chip`. These methods use
  `EchoChipRepo`, validate ownership in the same transaction as an upsert, and
  publish `AppEvent::MemoryChanged` after a successful write.
- `apps/anima/src/memory.rs`: `save_chip`, `chips_view`, `ask_delete`,
  `confirm` for `Confirmation::Delete`, and `memory_row`. `Memory::load` reads chips as part of a
  scope snapshot; the page decodes only the display `content` and `type` keys.
- `apps/anima/tests/memory.rs`: `echo_create_and_confirmed_delete_keep_other_chips_and_universes_intact`
  and `confirmed_deletion_of_the_only_entry_and_chip_restores_their_empty_states`.
- `crates/anima-runtime/tests/memory.rs`: `echo_chips_preserve_opaque_payload_and_scope_and_delete_durably`.
  `memory-legacy.rs`, `memory-legacy-b.rs`, and `memory-legacy-c.rs` contain
  additional scoped and deletion cases.

`crates/anima-core/src/chat.rs` reads chips through `EchoService` when recent
topics are enabled. Unlike the character-wide editor, an unscoped universe in
a chat turn admits only global chips. The ranking input uses the `content`
string when present, otherwise the original payload. Do not add IPC wrappers.

### Behavior and invariants

- A chip requires a non-empty character owner. `MemoryScope::default()` cannot
  list, insert, or delete chips.
- A chip's `chip_json` is stored verbatim. The Rune form creates a compact
  `{content, type}` document, while `chips_view` falls back to raw text for
  malformed or non-string payload fields. Do not normalize vendor fields or
  silently discard opaque data.
- Listing a character with a universe admits that universe and legacy rows with
  a NULL universe. Listing with no universe admits all universes for that
  character. A different character never appears.
- Upsert and delete use an exact `(character_id, universe_id)` owner. Reusing an
  ID from another owner returns `ForeignScope`; deleting it is a harmless false
  miss. `created_at == 0` is stamped by the store, while a positive timestamp
  is retained.
- The page has no automatic producer. `save_chip` is the only native producer
  in this lane and requires non-blank text. Prompt or intrusion consumption is
  not implemented by the Rune memory page.

### Trace a user action

1. `chips_view` renders rows from the current `Snapshot` and creates a delete
   confirmation through `ask_delete`.
2. `save_chip` builds a `StoredEchoChip` from the snapshot scope and calls
   `RuntimeHandle::upsert_echo_chip` through `mutation`.
3. `confirm` checks the confirmation generation. For `Confirmation::Delete`,
   it calls `RuntimeHandle::delete_echo_chip` for `RowKind::Chip` only if the
   source and scope revision still match.
4. Successful mutations refresh the complete snapshot; a false delete reports
   that the record was already removed. Failed writes keep the draft and expose
   the page's user-safe error text.

### Failure checks

- Chips missing after a scope change: inspect `Source::current`, `load`, and
  the exact `MemoryScope`; the page deliberately clears the outgoing snapshot.
- A chip from another universe appears: inspect `EchoChipRepo` visibility and
  the scope passed by `save_chip`; do not filter rows by parsing payload text.
- An opaque payload changed: inspect `StoredEchoChip::chip_json` and the
  upsert transaction before changing the view decoder.
- A chip is reported as unavailable: distinguish `CharacterRequired` from an
  empty list and from a runtime failure; these are different user states.

### Focused checks for the coordinator

Do not run checks in this lane. For a UI change, use
`cargo test --locked -p anima-app --features ui-test --test memory`; for a
runtime change, use `cargo test --locked -p anima-runtime --test memory` and the
specific test names above.

### Related native guides

- [anima-memory-core](../anima-memory-core/SKILL.md) for the cross-pillar
  scope and snapshot map.
- [anima-memory-core](../anima-memory-core/SKILL.md) for Rune actions and
  stale-result handling.
- [anima-memory-core](../anima-memory-core/SKILL.md) for the
  separate append-only journal.

