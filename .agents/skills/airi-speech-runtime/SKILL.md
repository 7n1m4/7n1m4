---
name: airi-speech-runtime
description: >-
  Trace/debug Flutter speech intents, queue/interrupt/replace/stop, PCM playback order, lip-sync tap, cancellation; distinguish from Rust SpeechPipeline. Synthesis uses airi-audio-pipeline; fillers use airi-conversational-pacing.
---

# Speech Runtime

Rust daemon owns state; Flutter is the sole UI and audible playback owner for completed turns. Own intent lifecycle between daemon `token.delta` events and `PcmPlayer`. Synthesis/device config: [audio pipeline](../airi-audio-pipeline/SKILL.md). Inference stop framing: [interaction pipelines](../airi-interaction-pipelines/SKILL.md). Fillers: [pacing](../airi-conversational-pacing/SKILL.md).

## Playback paths (do not conflate)

1. **Flutter production path:** `apps/flutter/lib/main.dart` `speakCompletedTurns` subscribes to `EventTopic.tokenDelta`, buffers per bound session, on terminal opens a client-local `SpeechIntentQueue` intent. Sink: `controller.engine.synthesizeToSource`, collect samples (checking `abort`), `controller.feed` for lip-sync, then `PcmPlayer.play` (RIFF/WAVE over `audioplayers`). No player wired: tap/renderer only, silent by design.
2. **Rust crate path:** `crates/anima-speech/src/pipeline.rs` `SpeechPipeline` (`speak`, `cancel_current`) -> decode -> `tap.rs` `AmplitudeTap` -> `player.rs` `SpeechSinkFactory` (`RodioSinkFactory` cpal/rodio thread, `CaptureSinkFactory` tests). No `SpeechPipeline::new`/`RodioSinkFactory` use was found under `crates/anima-daemon/src/`; treat Rust playback as library/test integration, not the daemon turn path. Verify wiring before claiming daemon-audible speech.
3. Other Flutter `PcmPlayer` callers (playground, live session, chat screen fallback) reuse the player, not necessarily `speakCompletedTurns`; check each construction site in `apps/flutter/lib/`.

## Flutter queue invariants

- `apps/flutter/lib/speech/speech_intent_queue.dart`: `SpeechPriority`/`resolveSpeechPriority` (null/unknown = 100, numeric via `num.round()` so fractions round, never verbatim), `IntentBehavior {queue, interrupt, replace}`, `IntentState` with shared `AbortHandle`.
- `openIntent`: idle starts now; `replace` always cancels active and jumps pending (still waits for in-flight sink call, so synthesis stays serialized, one TTS at a time); `interrupt` cancels only if new priority >= active, else queues. Pending runs priority desc, then `createdAt` asc. Urgent drains before pending.
- Cancellation is abort, not drain: `_cancel` sets `canceled` + `abort.abort()`, removes by identity (duplicate caller ids must not unregister a newer intent). `cancelIntent(id)`, `interrupt()` (active only), `stopAll()` (all intents, clears maps/queues). Sink errors go to `onError`; never fabricate PCM/silence. Aborted PCM drains as silence via the tap (`apps/flutter/lib/speech/amplitude_tap.dart`, `pcm_source.dart` `AbortHandle`).
- Identity guards matter on remount/retry: `_run`/`_cancel` only clear `_active`/`_intents[id]` when `identical(...)`. Preserve when editing.

## Terminal/stop contract (`speech_stop_test.dart`)

- `speakCompletedTurns`: non-terminal deltas only buffer. Terminal is `isTerminalTokenFrame` (`apps/flutter/lib/features/chat/chat_terminal_frame.dart`: `final == true` OR `reason` in {cancelled, error}, even when `final` is false). Terminal with `reason != null && reason != 'complete'` calls `speechQueue.stopAll()` only and speaks nothing; complete terminal speaks buffered text via `applyUstTransform`.
- Session binding: first delta binds `session_id`; a foreign-session delta/terminal is ignored, even for cancel. Keep binding across a terminal; only a new turn's first delta while buffer empty rebinds. Symptom "foreign cancel killed my speech" = this guard broken; "stale speech after Stop" = `stopAll`/player `stop` not called.
- `apps/flutter/lib/speech/pcm_player.dart`: `player.stop()` is the device-level stop (ends clip + `playToEnd` waiters, awaits in-flight, never throws, safe before first play; queued paths use generation guard) — distinct from queue `stopAll()`, which aborts/clears intents but does not itself call `player.stop()`. The Stop terminal in `speakCompletedTurns` calls only `speechQueue.stopAll()`; already-buffered device audio stops only if the sink abort breaks sample collection / a later `play`/`stop()` supersedes it. Queued paths covered by `pcm_player_queue_test.dart`; empty/non-positive-rate `play` throws `ArgumentError` (programmer error), queued chunks drop instead.

## Rust pipeline invariants

- `SpeechPipeline::current` mutex is the linearization point: `reserve_current` aborts+stops previous owner before installing the new `abort` allocation; `commit_play` re-checks `Arc::ptr_eq` ownership, emits `Started`, then `sink.play`, all under lock (never hold across await). Superseded turns return `Ok(false)` and never reach the sink.
- `cancel_current` takes slot, flags abort, stops sink under lock, broadcasts `SpeechEvent::Aborted` after release; returns `None` if already `done`. `tap.rs` sets shared `done` on natural exhaustion and emits `Done` only if abort unseen first; aborted windows emit no `Amplitude`. Events: `crates/anima-speech/src/types.rs` `SpeechEvent` (`Started`/`Amplitude`/`Done`/`Aborted`/`Error`).
- `RodioSinkFactory` runs cpal on a dedicated `airi-speech-sink` thread; `play` waits up to 5 s for commit reply, replaces current source, respawns a dead thread. Named device match: case-insensitive exact then substring, else default with warning (`list_output_devices`).

## Symptoms -> first check

- Overlapping utterances: queue serialization bypassed (direct `PcmPlayer.play`/`controller.speak`) or Rust commit outside `current` lock.
- Wrong order: `interrupt` below active priority queues (pending sort), or urgent vs pending lane mixup in `_pump`.
- Speech after Stop: check `token.delta` terminal guard (`isTerminalTokenFrame`, session bind), `stopAll()` identity removal, and whether device stop was ever requested (`player.stop()` is separate from `stopAll()`).
- Silent turn: no player injected in `speakCompletedTurns`, empty samples short-circuit, or sink `onError` swallowed.
- Rust test passes but app silent: `CaptureSinkFactory`/`speech-noop` proves pipeline only; confirm Flutter path separately.

## Verification

- Flutter: `flutter test test/speech_stop_test.dart test/speech_intent_queue_test.dart test/pcm_player_queue_test.dart` from `apps/flutter/`. Expect: cancelled/error terminals abort in-flight intent, foreign-session cancel ignored, replace/interrupt semantics above, queued chunks in order with no stop between, Stop drops queued tail.
- Rust: `cargo test -p anima-speech --locked --test mock_tts_e2e` from repo root. Expect `mock_tts_server_end_to_end` (Started/Amplitude/Done via capture sink) and `provider_error_surfaces_as_error_event` to pass; these do not prove Flutter audible playback.
