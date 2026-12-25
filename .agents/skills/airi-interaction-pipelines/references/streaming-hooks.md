# Streaming: recover from state, not event replay

`crates/anima-runtime/src/chat.rs` owns the latest accepted turn per session. The view is `apps/anima/src/chat/mod.rs`; the host subscription is in `apps/anima/src/shell.rs`. Follow [AGENTS.md](../../../../AGENTS.md).

## Ordering and recovery

1. `accept` publishes a turn invalidation at revision zero. The effective session and assistant ID come from the typed send reply. A completion may precede the first paint; a later event must not revive an earlier generation.
2. `crates/anima-core/src/chat.rs` appends ordered text to `TurnBuffer`. Its synchronous `TurnObserver` calls `Turn::produced` once per delta. `AppEvent::Turn` identifies changed state; it carries no text to concatenate. Preserve text even in a chunk with a finish reason.
3. For a single conversation `RuntimeHandle::subscribe_turn` subscribes before snapshot. `TurnSubscription::changed` refreshes on newer invalidations, lag or core resync; `resync` rereads on demand. Compare revisions **within a message ID**. A new message starts its own sequence. A deleted session must not retain its old reply after resync.
4. Rune `refresh` reads `turn` before `history_page` so a terminal snapshot's prior commit can replace a partial. It coalesces refreshes and fences by generation/request. `Chat::apply_turn` ignores another session and non-advancing same-ID revisions. `merge_latest`, `row_count` and `history_row` keep one bubble per ID. Failed reads are not proof a turn ended.
5. Core writes a nonempty assistant row as `pending` for observed turns. `Turn::finish` resolves cancellation, seals `turnOutcome`, advances the revision and invalidates. `run` publishes `TurnFinished`. Never permit generated controls from an unsealed, cancelled or failed answer.

## Side effects

`Turn::produced` parses transient [ACT cues](../../airi-acting-cue-act-tokens/SKILL.md) at production, never on display. For missing speech, trace `State::apply_events` from `TurnFinished`: selected session, visibility, outcome, enabled speech, message identity and nonempty answer. Do not enqueue a historical reply during repaint. See [speech runtime](../../airi-speech-runtime/SKILL.md).

`apps/flutter/lib/features/chat/chat_screen.dart` handled replays and reconnects because it consumed network frames. Preserve the visible result, not the old frame cap, buffering or cursor machinery.

```sh
cargo test --locked -p anima-runtime --test chat early_completion_and_lagged_subscribers_recover_authoritative_text_without_replay
cargo test --locked -p anima-app --features ui-test --test chat more_than_sixty_four_deltas_and_repeated_refreshes_show_one_complete_tail_without_markers
```
