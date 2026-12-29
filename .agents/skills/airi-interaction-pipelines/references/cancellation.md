# Stop the intended work

Start at `apps/anima/src/chat/mod.rs::stop` and `crates/anima-runtime/src/chat.rs::RuntimeHandle::stop`. Follow [AGENTS.md](../../../../AGENTS.md). A Stop is an interrupt, not a request queued behind generation or a database write.

## Chat turn

- While `SavedDraft.submitting` is set, Stop records `cancel_requested` on that draft. After acceptance, target the **returned** session and assistant ID even if the user has since opened another conversation. Do not stop the newly visible session.
- Once bound, Stop captures the IDs from the active `TurnSnapshot`. An ordinary submit gesture while busy means Stop, not a duplicate send. Keep edits for the next question. A delayed response cannot release a newer turn's ownership.
- `RuntimeHandle::stop` checks the current assistant ID. `Turn::request_cancel` shares the terminal lock, sets the atomic flag and wakes queued work. `false` means no matching live turn; it is not evidence of a successful cancellation. Refresh authoritative state instead of fabricating a terminal.
- `generate` races capacity with cancellation and checks the flag before provider work. `crates/anima-core/src/chat.rs::cancellable` interrupts setup and inference. `Turn::finish` seals one outcome. A stop before text leaves no assistant row. A produced prefix remains visible and durable as `cancelled`, never an executable completed response.
- `delete_session` requests cancellation and returns `SessionError::Busy` while work is active. Retry deletion after terminal; do not delete history underneath inference. Clear the runtime reply only after deletion succeeds.

## Separate lifetimes

`apps/anima/src/voice.rs` owns capture tickets and playback. Sending or switching invalidates draft dictation; a late transcript must not populate a replacement draft. `RuntimeHandle::stop_speech` is not a generation cancellation. `apps/anima/src/shell.rs::apply_events` handles terminal speech effects for the selected conversation. Do not replay them from history. The old empty-ID cancel echo and socket acknowledgments are not native state transitions.

## Coordinator checks

```sh
cargo test --locked -p anima-runtime --test chat stop_before_delta_is_terminal_once_and_stale_stop_cannot_cancel_replacement
cargo test --locked -p anima-runtime --test chat setup_cancellation_and_serialized_storage_do_not_block_stop
cargo test --locked -p anima-runtime --test chat deleting_a_conversation_forgets_its_reply_only_after_the_turn_has_stopped
cargo test --locked -p anima-app --features ui-test --test chat enter_while_streaming_stops_the_reply_without_sending_the_next_draft
```
