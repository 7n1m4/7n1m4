---
name: airi-interaction-pipelines
description: >-
  Trace/debug end-to-end interaction pipelines: Flutter composer/mic-to-draft ingestion, daemon chat.send/chat.cancel routing, core streaming, token-delta handling in chat_screen, conditional speech enqueue, stop/cancel. Chat UI uses [airi-desktop-chatbox](../airi-desktop-chatbox/SKILL.md); speech queues use [airi-speech-runtime](../airi-speech-runtime/SKILL.md).
---

# Interaction Pipelines

Own the seams between ingestion, daemon dispatch, core streaming, and Flutter feed/speech. Start at the failing boundary; load only the matching reference.

| Task | Reference |
| --- | --- |
| Typed text and mic-draft routing into chat | [Input routes](references/input-routes.md) |
| Token deltas, chat_screen apply path, conditional speech enqueue | [Streaming and hooks](references/streaming-hooks.md) |
| Stop, partial replies, cancel propagation, cleanup | [Cancellation](references/cancellation.md) |

## Live route

1. Typed input: `apps/flutter/lib/features/chat/chat_composer_controller.dart` `handleSend()` calls `_client.chatSend(...)` directly (daemon client RPC), after persona/selection refresh. On ack it binds `ack.sessionId`/`ack.messageId`, adopts the session for a no-session chat, and flushes early frames buffered before the ack. (The former `chat_transport.dart` `ChatTransportAdapter` seam retired in w7380 Da; `handleSend` calls the daemon client directly.)
2. Mic input: `apps/flutter/lib/features/speech/stt_session_controller.dart` `SttSessionController` streams chunks, but `ChatScreenState._onMicTranscript` in `apps/flutter/lib/features/chat/chat_screen.dart` only updates the composer draft (`_dictationInterim`/`_dictationCommitted` via `_updateDictationDraft`). It never sends; the user still sends via `handleSend`.
3. Daemon `chat.send`: `crates/anima-daemon/src/gateway.rs` mints `session_id` (if empty) and `assistant_message_id` (`uuid_v4`), calls `core.ensure_chat_session`, registers the per-turn cancel flag (`svc.register_cancel`), spawns the generation pump (`chat_runtime().spawn(... send_message_with_attachments ...)`), and only then returns `ChatSendReply { session_id, message_id, accepted: true }`. Early deltas can therefore reach Flutter before the ack is processed; the composer buffers real-id frames (`bufferEarlyFrame`) and replays them once its own ack binds the turn.
4. Core: `crates/anima-core/src/chat.rs` `ChatService::send_message_with_attachments` streams provider deltas as `ChatEvent::Delta` and finishes with `ChatEvent::MessageDone`; the gateway pump relays only events whose session matches the turn, assigning zero-based per-message `index` values. The pump publishes the `MessageDone` terminal as an empty delta with `reason: "complete"`; error/no-provider paths publish `reason: "error"`.
5. Wire: `crates/anima-channel/src/wire.rs` `TokenDeltaData` (`session_id`, `message_id`, `index`, `final_`, `reason`, `seq`) over `GatewayServerFrame` on topic `token.delta`.
6. Flutter apply path (the chat screen, not a feed controller): `ChatScreenState._onEvent` in `apps/flutter/lib/features/chat/chat_screen.dart` subscribes via `widget.client.onEvent(_onEvent)`. It drops deltas for other sessions, adopts `session_id` from the stream when the composer has none, buffers pre-ack frames, drops empty-`message_id` terminals while composing (the session-level `chat.cancel` echo), gates replays/stale frames in `_acceptTokenFrame` (finalized-id set `_finalizedMessageIds`, monotonic `seq`/`index` per message), and applies accepted frames in `_applyTokenFrame` (append delta to the open assistant bubble, finalize exactly once on attributed terminal). `isTerminalTokenFrame` in `apps/flutter/lib/features/chat/chat_terminal_frame.dart` treats `final == true`, `reason == "cancelled"`, or `reason == "error"` as terminal.
7. Reconnect: on a disconnect-to-connected transition the screen calls `_reconcileReconnectedTurn()`, which re-reads history via `chatHistoryPage(sid)`, pairs the last user turn by row order, and fills the open assistant bubble from the persisted history row (same id as `token.delta`), finalizing that id so late replays are dropped. It repairs view state only.
8. Speech has two independent paths: (a) `chat_screen` `_enqueueCompletedAnswer()` via the optional injected `widget.speechQueue` (no-ops when queue is null, text empty, or filler playing); (b) production listener `speakCompletedTurns` in `apps/flutter/lib/main.dart`, which subscribes to `token.delta` itself, buffers per bound session, and enqueues on terminal via its own `SpeechIntentQueue` (or injected `queue`). Debuggers must check both. Speech internals: [airi-speech-runtime](../airi-speech-runtime/SKILL.md).

## Invariants

- Filter deltas by `session_id`, and bind turns only by the owning send's ack `message_id`; deltas/terminals never bind a turn id (a stale delta must not pin its dead id onto a newer turn). Interleaved turns stay separate; see `deltas_match_terminal_request_interleaved_chats`.
- Terminal means `isTerminalTokenFrame`: `final == true` OR `reason` is `"cancelled"`/`"error"` (gateway marks cancelled/error terminal even when not final). Preserve a nonempty tail: `_applyTokenFrame` appends the terminal frame's delta before finalizing, so a terminal may carry text. An empty terminal delta is only the fixture/gateway `MessageDone` expectation, not a client invariant.
- Session cancel is legal and distinct: `chat.cancel` publishes a terminal with empty `message_id`; while composing the screen drops it (no turn identity), because `stopGeneration()` already released the lock on the cancel ack. A stopped turn with no content emits no `MessageDone` at all (`crates/anima-daemon/src/gateway.rs`, `outcome.assistant_message_id.is_none()` stops the pump), so never assume an attributed final follows a cancel.
- Pre-ack frames are expected, not an error: gateway spawns generation before returning the ack, so early real-id deltas are buffered by the composer and replayed through the same `_acceptTokenFrame` gate.
- Cancel is session-scoped via the gateway `chat.cancel` flag (`core.chat_cancel` + `publisher.token_delta(..., "cancelled")`) and composer `stopGeneration()` (`_client.cancelChat(session)`), guarded by send serial so a stale cancel ack cannot clear a newer turn's Stop lock.
- Reconnect replay must not double text: `_acceptTokenFrame` drops finalized ids and non-monotonic `seq`/`index`; `_reconcileReconnectedTurn` finalizes the history id before late replays can open a second bubble.

## Boundaries

- Chat screen/composer UI: [airi-desktop-chatbox](../airi-desktop-chatbox/SKILL.md).
- Speech intent queue, playback, stop: [airi-speech-runtime](../airi-speech-runtime/SKILL.md); synthesis/devices: [airi-audio-pipeline](../airi-audio-pipeline/SKILL.md); fillers: [airi-conversational-pacing](../airi-conversational-pacing/SKILL.md).
- Provider request dispatch: [airi-llm-dispatch-gateway](../airi-llm-dispatch-gateway/SKILL.md). Daemon wire/events: [airi-daemon-events](../airi-daemon-events/SKILL.md) and [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md).

## Troubleshooting

| Symptom | Check first |
| --- | --- |
| Send does nothing, no ack | `handleSend` guards (offline, composing, empty text+attachments); empty content is rejected by gateway `chat.send` |
| Ack, then silence | Gateway pump in `crates/anima-daemon/src/gateway.rs`; provider resolution/selection; `ChatService::register_client` |
| Early text lost | Composer early-frame buffer: pre-ack real-id frames replay only when the owning ack binds; empty-id frames are never buffered |
| Deltas from another chat bleed in | `_onEvent` session filter; ack-bound `message_id` filtering; see `deltas_match_terminal_request_interleaved_chats` |
| Stream never finishes (Stop latched) | Terminal definition (`isTerminalTokenFrame`); a lost terminal is repaired by `_reconcileReconnectedTurn` reading history by id |
| Stop leaves trailing text | Terminal delta is appended before finalize; stale frames gated by `_acceptTokenFrame`; cancel ack serial guard in `stopGeneration` |
| Duplicated text after reconnect | Finalized-id and `seq`/`index` gates in `_acceptTokenFrame`; history reconciliation in `_reconcileReconnectedTurn` |
| Answer not spoken | Both paths: `chat_screen` `_enqueueCompletedAnswer` (injected queue, no filler) and `main.dart` `speakCompletedTurns` listener (bound session, terminal reason `complete`) |

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-channel --test interaction_chat_trace` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From repo root: `cargo test -p anima-channel --test interaction_chat_trace` — expect both `interaction_chat_trace_matches_shared_fixture` and `deltas_match_terminal_request_interleaved_chats` passing against `crates/anima-channel/fixtures/golden/trace.chat.send.token_delta.json`.

From `apps/flutter`: `flutter test test/chat_golden_trace_test.dart` — expect the same shared fixture replayed to identical deltas/terminal in Dart.
