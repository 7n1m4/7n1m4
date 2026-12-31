---
name: airi-memory-systems
description: >-
  Map native memory ownership across the Rune page and anima-runtime, including
  journal, summaries, echo chips, recall, scope transitions and cancellation.
  Distinguish Legacy daily actions, Story rebuilds and events from chat grounding.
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

- [airi-memory-ui-pages](../airi-memory-ui-pages/SKILL.md)
- [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md)
- [airi-memory-short-term](../airi-memory-short-term/SKILL.md)
- [airi-memory-echo-chips](../airi-memory-echo-chips/SKILL.md)
- [airi-memory-retrieval-engine](../airi-memory-retrieval-engine/SKILL.md)
- [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md)
