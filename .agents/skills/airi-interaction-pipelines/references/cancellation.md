# Cancellation: chat transport vs speech stop

Two independent stops. Stopping speech does not cancel the daemon turn;
cancelling a turn only stops speech via the terminal handling below.

## Chat transport stop (daemon-owned)

- `apps/flutter/lib/features/chat/chat_screen.dart:_stop()` calls
  `ChatComposerController.stopGeneration()` in
  `apps/flutter/lib/features/chat/chat_composer_controller.dart`.
- `stopGeneration()` sends the `chat.cancel` RPC via
  `DaemonClient.cancelChat()` in `apps/flutter/lib/daemon_client/daemon_client.dart`
  (camelCase `sessionId`, per `crates/anima-channel/src/wire.rs`).
- Daemon side: `chat.cancel` handler in `crates/anima-daemon/src/gateway.rs`
  flags the session so the send pump breaks; `crates/anima-daemon/src/events.rs`
  publishes a terminal `token.delta` with `reason: cancelled`.
- Pre-RPC (`_preparing`): `finishTurn()` only, draft restored, no RPC sent.
- Targets `_activeSendSessionId ?? _sessionId`; `_sendSerial` captured before
  the await fences a stale ack from clearing a newer turn's lock.
- `cancelChat` false sets `No active turn to cancel.`; `DaemonClientException`
  surfaces its message and returns false, leaving the turn open.
- `isTerminalTokenFrame` in `apps/flutter/lib/features/chat/chat_terminal_frame.dart`
  treats `reason: cancelled|error` as terminal even when `final` is false.
- Empty-`message_id` cancel echo is dropped while composing in `chat_screen.dart`;
  terminals beating the `chat.send` ack are buffered (`bufferEarlyFrame`) and
  replayed once the ack binds the message id. See `apps/flutter/test/chat_early_terminal_test.dart`.
- The former `apps/flutter/lib/features/chat/state/chat_transport.dart`
  (`ChatTransportAdapter`) unratified local seam retired in w7380 Da; Stop
  never routed through it — the RPC path above is the only route.

## Speech stop (client-local)

- `SpeechIntentQueue` in `apps/flutter/lib/speech/speech_intent_queue.dart`:
  `cancelIntent(id)`, `interrupt()` (active only), `stopAll()` (all intents,
  aborts each `AbortHandle`, clears queues).
- `openIntent` with `IntentBehavior.replace` always cancels the active intent;
  `interrupt` only when new priority >= active. Lower priorities queue.
- Turn-driven: `speakCompletedTurns` in `apps/flutter/lib/main.dart` — on a
  terminal frame, `reason != null && reason != 'complete'` calls
  `speechQueue.stopAll()` and returns without speaking. Absent `reason` is
  treated as `complete` (older daemons); only `complete` opens an intent.
  Foreign `session_id` deltas are ignored, so one session's cancel cannot
  stop another's speech.
- Vs player: `PcmPlayer.stop()`/`stopQueue()` in
  `apps/flutter/lib/speech/pcm_player.dart` stop platform playback only;
  they do not abort queued/synthesizing intents. Use `speechQueue.stopAll()`
  for synthesis cancellation; player stop alone leaves intents alive.
- `_stop()` in `chat_screen.dart` also calls pacing `cancelTurn()`; filler
  cancellation is separate, see `airi-conversational-pacing`.

## Verification

From `apps/flutter/`:

```bash
flutter test test/speech_stop_test.dart test/chat_early_terminal_test.dart test/speech_intent_queue_test.dart
```

Expected: all pass — cancelled/error (final or not) abort in-flight intent,
foreign terminals do not; early/stale terminals release/hold Stop correctly;
queue priority and `replace`/`interrupt` rules hold.
