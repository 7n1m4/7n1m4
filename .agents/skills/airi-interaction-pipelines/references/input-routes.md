# Input routes

Rust daemon owns state and inference dispatch; Flutter is the sole UI.
All paths below are repo-relative.

## Route map

| Input | Flutter entry | Wire / daemon | Result |
| --- | --- | --- | --- |
| Typed text | `_onSubmit` in `apps/flutter/lib/features/chat/chat_screen.dart` calls `handleSend` on `ChatComposerController` in `apps/flutter/lib/features/chat/chat_composer_controller.dart` | `chatSend` on `DaemonClient` in `apps/flutter/lib/daemon_client/daemon_client.dart` sends `chat.send` (`ChatSendRequest` in `crates/anima-channel/src/wire.rs`) | User turn persisted daemon-side; deltas stream back on the claimed session/message ids |
| Voice dictation | `_toggleMic`, `_onMicTranscript`, `_updateDictationDraft` in `apps/flutter/lib/features/chat/chat_screen.dart` | `SttSessionController` in `apps/flutter/lib/features/speech/stt_session_controller.dart` over `stt_session.*` (`SttSessionClient` in `apps/flutter/lib/daemon_client/stt_session_client.dart`, daemon session in `crates/anima-daemon/src/stt_session.rs`) | Interim/final text edits the composer draft only; nothing is sent until the user submits |
| Gemini Live (separate surface) | Send/mic methods on `LiveSessionController` in `apps/flutter/lib/features/speech/live_session_controller.dart` | `live_session.connect/send/close` relayed by `crates/anima-daemon/src/live_relay.rs` (`LiveSessionConnectRequest`, `LiveSessionSendRequest` in `crates/anima-channel/src/wire.rs`) | Bidi frames forwarded verbatim; no `chat.send` turn |

## Typed route invariants

1. `ChatComposerController.handleSend` pins `_sessionId` and `_sessionGeneration`
   before awaiting provider/persona refresh, so a session switch mid-RPC cannot
   retarget or file the draft under the wrong session.
2. Draft text is cleared only after preparation; on failure `_forgetSentText`
   rolls back the tentative recall entry and `_fail` restores the draft.
   Empty text with no attachments is a no-op locally, and the gateway rejects
   blank ordinary `chat.send` content even with attachments (`trigger_only`
   turns excepted).
3. The ack (`ChatSendReply` camelCase `sessionId`/`messageId`) binds the Stop lock via
   send serial; deltas arriving before the ack are buffered (`_earlyFrames`,
   `_earlyTerminals`) and flushed in order once bound.
4. Image attachments cross as bounded `AttachmentDescriptor`s (4 max, 128 KiB
   each, 384 KiB total, png/jpeg/webp/gif); oversized picks are refused, never truncated.
5. `_onSubmit` stops dictation before sending, so no STT session outlives the
   turn it dictated. While a turn is open (`canStop`), submit means Stop.

## Voice route invariants

1. Capture starts only on the `connected` transition; chunks forward only while
   connected, through `VadGate` (`apps/flutter/lib/features/speech/vad_gate.dart`)
   when hearing settings enable it. Silence past the gate is dropped.
2. `SttTranscriptKind.interim` replaces the on-screen interim;
   `SttTranscriptKind.finalLine` appends to `_dictationCommitted` with
   single-space join; `error` surfaces `_micError` and stops dictation.
   Dictation never auto-sends. Stopping commits the visible interim first.
3. Generation counters (`_generation` in both controllers) drop late
   connect/ack/frame continuations from superseded sessions. Frames after
   `closed`/`unavailable` are dropped; a final arriving during an in-flight
   `stop()` close is retained exactly once.
4. Permission denial surfaces via `micUnavailableReason` after connect; there
   is no fake capture. Mic/VAD internals belong to `airi-audio-pipeline`.

## Troubleshooting

- Send never reaches daemon: check the composing lock, `_buildAttachmentPayload`
  refusal, disconnected snapshot, then the `chat.send` error restored to draft.
- Wrong-session turn: look for session switch during provider/persona refresh;
  generation pinning above is the guard. Check the active send session id.
- Transcript never becomes a turn: by design. Dictation fills the draft;
  submit is a separate user action.
- Live text/voice missing from chat history: expected. `live_session.*` is a
  verbatim relay, not `chat.send`; see `airi-gemini-live-api`.
- Duplicate or cross-turn deltas: filter by the ack pair. Requests and acks
  are camelCase (`sessionId`/`messageId`); deltas (`TokenDeltaData` in
  `crates/anima-channel/src/wire.rs`) are snake_case (`session_id`/`message_id`).

## Verification

From repo root:

```sh
cargo test -p anima-channel --test interaction_chat_trace
```

Expect `interaction_chat_trace_matches_shared_fixture` and
`deltas_match_terminal_request_interleaved_chats` to pass: a request/ack/delta
trace round-trips identically, and interleaved turns filter to exactly their
own deltas plus one empty terminal each.
