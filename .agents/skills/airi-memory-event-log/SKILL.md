---
name: airi-memory-event-log
description: >-
  Trace Story event history, explicit append and confirmed clear through the
  profile-local in-memory event ledger. Distinguish its lifetime and scope from
  durable memory, chat history and AppEvent notifications.
---

# Event history in Story

Start at `apps/anima/src/story.rs`, not the Memory tabs. `load_events` asks for
100 entries, `events_view` renders them, and `Confirmation::ClearEvents` gates
the explicit clear. This is one profile-wide list, not one list per character.
Changing the selected Story character does not change the ledger's owner.

## Ownership and lifetime

- `crates/anima-runtime/src/lib.rs` owns one `EventLogService` per open profile.
  `crates/anima-core/src/event_log.rs` assigns missing IDs and times, inserts
  newest first and retains up to 500 events. Nothing here survives a new runtime.
- `crates/anima-runtime/src/story.rs` exposes `append_event`, `recent_events`,
  `recent_event_text` and `clear_events`. Appending or clearing publishes
  `AppEvent::MemoryChanged`. An invalidation is not itself a ledger entry.
- Clearing removes only this list, not journal rows, summaries, chips, messages
  or saved Story choices. A blank list after reopening is not database loss.
  Do not promise automatic capture of every turn or every provider event.
- The [Memory page](../airi-memory-ui-pages/SKILL.md) has no event tab. The
  old daemon verbs and Flutter panel are comparison material, not a transport
  for the Rune app. Follow [AGENTS.md](../../../AGENTS.md).

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test story event_history_clear_requires_confirmation_and_does_not_change_saved_story
cargo test --locked -p anima-runtime --test story actual_event_ledger_is_newest_first_bounded_and_clear_preserves_memory
cargo test --locked -p anima-runtime --test memory-legacy-c all_memory_pillars_stay_scoped_and_global_event_clear_empties_log
```

Distinguish a successful read of an empty ledger from a closed runtime or failed
read. Check the actual confirmation action as well as the remaining durable
rows. See the [memory ownership map](../airi-memory-systems/SKILL.md).
