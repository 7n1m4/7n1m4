# Streaming, cursor and reconnect

Rust daemon owns reply/state; Flutter renders it.

## Sources

- `apps/flutter/lib/features/chat/chat_screen.dart`: `_acceptTokenFrame`, `_applyTokenFrame`, `_applyBufferedFrame`, `_reconcileReconnectedTurn`, `_loadHistory`, `_activeMessageId`, `_finalizedMessageIds`, `_lastTokenSeq`, `_lastTokenIndex`.
- `apps/flutter/lib/features/chat/feed/chat_feed_controller.dart`: `ChatFeedController` (`maxForwardJump`, `orderedTokens`, `renderedText`, `gap`, `isTerminal`).
- `apps/flutter/lib/features/chat/feed/chat_feed_event.dart`: `ChatFeedFrame`, `ChatFeedToken`, `ChatFeedGap`.
- `apps/flutter/lib/features/chat/state/stream_cursor.dart`: `StreamCursor`, `StreamGapTracker` (`UNRATIFIED_WIRE_SEAM`, local prep only).
- Peers: [speech runtime](../../airi-speech-runtime/SKILL.md), [ACT tokens](../../airi-acting-cue-act-tokens/SKILL.md), `airi-conversational-pacing`.

## Live dedup gate

`_acceptTokenFrame(mid, data, terminal, {replayed})` in `apps/flutter/lib/features/chat/chat_screen.dart` is shared by live `_onEvent` and buffered `_applyBufferedFrame`:

1. Drop if `mid` in `_finalizedMessageIds` (terminal-applied or history-closed turn).
2. Seq gate: drop if `seq <= _lastTokenSeq[mid]`. This includes live terminals — a stale live final must not close an active turn early. Exception only: buffered/replayed terminal (`terminal && replayed`, via `_applyBufferedFrame`) keeps its original lower bus seq, is exempt, and still releases Stop; never walk `_lastTokenSeq` backwards for it.
3. Index gate applies to deltas only: drop non-terminal `index <= _lastTokenIndex[mid]`. Terminals exempt (may carry index 0/next after higher indices).
4. Frames without `seq`/`index` bypass dedup.
5. Only accepted frames advance `_lastTokenSeq`/`_lastTokenIndex`. Finalization (`_rememberFinalizedMessage`) only in `_applyTokenFrame` once attributed — never in the gate.
6. Empty-`mid` terminal while composing is dropped: session-level cancel echo, not attributable to the open turn.

`_applyTokenFrame`: same `mid` appends to `_deltaBuffer`/last bubble; new `mid` or first turn opens a new bubble. Terminal clears `_activeMessageId`/`_deltaBuffer`, calls `_composer.finishTurn(turnId: mid)`; failed terminal (`reason != complete`, missing reason = complete on older daemons) discards partial assistant text.

## Reconnect: keep open, reconcile by message id

On a real disconnect→connected transition (`_wasConnected` edge in the status listener), do not clear `_activeMessageId`/`_deltaBuffer`. The daemon may still be streaming the same `message_id`; later deltas append to the existing bubble.

Call `_reconcileReconnectedTurn()` (fire-and-forget):

- No-op unless streaming or composing, session id present, and `_lastUserText()` non-empty.
- Reads `chat.history` page once via `widget.client.chatHistoryPage(sid)` (the `_loadHistory` path; `chatHistoryPage` failures are non-fatal — unreadable history says nothing about a live turn, return untouched).
- Pairs by row order, not content: last user row must equal `sentText` exactly; the next row is the persisted assistant reply. Older identical user turns must not answer the current one.
- Confirms only when that assistant row's `content` is a non-empty string. If unconfirmed (no matching user row, empty/missing content, unreadable history), return and keep the turn open — do not close, clear, or finalize on absence of evidence.
- On confirm: finalize `_activeMessageId` and the history row `id` (same id as `token.delta`, so late replays drop at the finalized-id check), replace partial/blank-replay bubble in place with persisted content, clear streaming state, release Stop. Handles a replayed terminal landing mid-read (blank bubble opened, or partial left open) without appending a second bubble.
- Generation-guarded (`++_historyReadGeneration`, `_transcriptUnchanged`/`_readStillCurrent`): a read that is no longer current must not overwrite a newer turn; only the narrow blank/partial-replay cases may proceed when changed.

`_loadHistory` (session open/`reload` when not streaming): replaces `_messages` wholesale from `chatHistoryPage(sid)`, sets `_historyCursor`; failure sets `_historyUnavailable`. Never replay history mid-stream — `reload()` skips it while `_assistantStreaming`.

## Cursor / feed controller (local prep, unwired)

`ChatFeedController` and `StreamCursor`/`StreamGapTracker` have no production caller in `apps/flutter/lib`; do not add them as a second dedup layer.

`ChatFeedController` if adopted: render only contiguous run from seq 1 (first `seq != 1` buffered behind gap, never silent mid-turn start); non-positive seq malformed; duplicate/already-buffered dropped; forward jump `> maxForwardJump` (1000) rejected before `_highWater` updates; `isFinal` effective only when drained in order; `_finish` (error/close) keeps rendered text, clears gap/buffer, sets `isTerminal`, never extends with buffered frames.

`stream_cursor.dart`: `StreamCursor.initial()` epoch 0/no position, `next(hw)` pure/same epoch, values private except `toString()`; nothing persisted. `StreamGapTracker.observe` records individual missing seqs, ignores late/duplicates, never fills a recorded gap and never buffers/reorders/replays. One tracker per stream — caller scopes by `mid`.

## Symptoms

| Symptom | Check |
|---|---|
| Duplicate bubbles after reconnect | Open turn cleared on reconnect, or `_reconcileReconnectedTurn` closing on unconfirmed history. Keep open; confirm by message id. |
| Doubled text on replay | Sink bypassing `_acceptTokenFrame`, or seq/index stripped before gate. |
| Stale final closes newer/active turn | Live terminal exempted from seq gate; only buffered terminal is exempt. |
| Stop latched, partial bubble after offline completion | Terminal lost while disconnected; `_reconcileReconnectedTurn` should confirm via `chat.history` and finalize. |
| Real final dropped after reconnect replay | Buffered terminal not passed `replayed: true`, or pre-finalized unattributed id. |
| Feed frozen behind gap | Missing seq not resent in order from expected; late arrival at/below high-water does not fill recorded gaps. |

## Verification

From `apps/flutter`:

```sh
flutter test test/chat_reconnect_stream_test.dart test/chat_stream_cursor_test.dart
```

Expected: one bubble per `message_id` across reconnect (replayed delta/final deduped, buffered final releases Stop); `StreamGapTracker` records `{3}` after 1,2,4 and ignores late 2/3; unconfirmed history leaves the turn open.
