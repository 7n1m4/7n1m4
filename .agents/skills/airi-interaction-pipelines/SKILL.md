---
name: airi-interaction-pipelines
description: >-
  Trace Rune text, image and microphone input through Rust turn admission,
  provider streaming, cancellation, authoritative snapshots, ACT and speech.
  Diagnose lost replies, duplicate turns, stale Stop and retry behavior.
---

# One local chat turn

Start with `apps/anima/src/chat/mod.rs` and `crates/anima-runtime/src/chat.rs`. Rune edits and presents; one runtime owns admission, cancellation, persistence and provider context. Follow [AGENTS.md](../../../AGENTS.md).

| Question | Reference |
| --- | --- |
| Did a draft, image, suggestion or transcript become a send? | [Input routes](references/input-routes.md) |
| Where did text, cues or completion go? | [Streaming and hooks](references/streaming-hooks.md) |
| Did Stop interrupt the correct work? | [Cancellation](references/cancellation.md) |

## Trace by identity

1. `send` captures `Submission` and a shared `anima_types::ChatSendRequest`. `RuntimeHandle::send` validates before admission. Do not infer tool consent from a card, stored peer or request flag; `tools_enabled` is refused without local authority.
2. `accept` resolves provider, saved character, profile and scope, reserves one turn per session and persists the ordinary user row. `ChatSendReply` identifies the effective session and assistant message; acceptance does not imply an answer. Never add an empty assistant to the prompt.
3. `generate` waits for capacity or cancellation. `crates/anima-core/src/chat.rs::send_accepted_message_with_attachments` reuses the existing user ID. The producer appends to `TurnBuffer` before notifying the runtime. `Turn::finish` seals one outcome, even on cancellation or provider failure.
4. `apps/anima/src/shell.rs::apply_events` requests fresh state. Match session, assistant ID and revision; replace text from the current `TurnSnapshot`, never reconstruct history from notifications. Speech and stage effects are not history replay.

If the draft survives a refusal, fix the admission cause. If the question was saved but inference failed, use **Try reply again** (`trigger_only`) instead of duplicating it. A missing provider is actionable setup, not a transport outage. The old Flutter pre-ack, socket reconnect and delta sequence logic is comparison evidence only; do not add an internal protocol.

## Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test chat split_tokens_keep_identity_cues_and_persisted_history_across_reopen
cargo test --locked -p anima-runtime --test chat interleaved_sessions_cannot_exchange_text_or_terminal_state
cargo test --locked -p anima-app --features ui-test --test chat provider_failure_is_actionable_without_displaying_upstream_diagnostics_or_resending_user_text
```

See [Rune chat](../airi-desktop-chatbox/SKILL.md) for view details and [ACT markers](../airi-acting-cue-act-tokens/SKILL.md) for cue grammar.
