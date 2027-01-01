# Select the right conversation

Use `apps/anima/src/shell.rs` for `State` navigation, `apps/anima/src/chat/mod.rs` for chat actions and `apps/anima/src/adaptive.rs` for the mobile contact list. Follow [AGENTS.md](../../../../AGENTS.md). There is no tab-index protocol between these surfaces.

## Entry points

- `State::navigate(Screen::Chat)` displays the conversation. `chat::view` includes a character rail, header and optional Classic session column; `chat::body` is shared with mobile. Floating, Classic and Fullscreen are layouts, not separate runtime owners. `chat-fold` returns to Stage; changing placement must not move a draft to a new profile.
- `State::start_chat(card_id)` on the character rail opens an existing matching conversation or creates one. **New conversation** (`chat-new`) is different: `create_conversation` calls `create_session_with_metadata` for a fresh session with the selected `characterId`.
- `chat-fork` copies all stored rows; `chat-fork-{id}` uses `ForkPoint::ThroughMessage` inclusively. A visible list index is not a durable cutoff. While creating, block duplicate actions; a new screen, session generation or send must not be overridden by the late result. Successful current actions open the new ID, not the source. A failed fork must not clear the source draft or transcript.
- `State::open_session` selects locally via `choose_session`, then requests `RuntimeHandle::activate_session`. A failure to remember selection is not permission to silently switch back. `apps/anima/src/library.rs` distinguishes **Open chat** from **Make active**.

## Diagnose stale state

1. Compare the session's saved `characterId` with the speaker in the assistant bubble. Do not derive a persona from a label, or replace a scoped conversation's character merely because the stage changes.
2. `switch_session` parks text and files, cancels draft dictation, resets transient history, suggestions, reply and Enter timing, then refreshes. A same-ID refresh is not a new conversation. It must not cancel an unrelated runtime generation.
3. `State::refresh` coalesces profile snapshots. `chat::refresh` guards conversation reads independently. `older` must reject the previous session's cursor result. Inspect both paths for a rapid A→B→A sequence.

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat changing_the_stage_character_keeps_the_open_conversations_speaker
cargo test --locked -p anima-app --features ui-test --test chat new_conversation_does_not_reopen_an_existing_chat_for_the_same_character
cargo test --locked -p anima-app --features ui-test --test chat chat_forks_open_the_selected_prefix_or_whole_conversation_and_keep_the_source_draft
```

For persistence, scope changes and manual transfers use [chat sessions](../../anima-memory-chat-sessions/SKILL.md).
