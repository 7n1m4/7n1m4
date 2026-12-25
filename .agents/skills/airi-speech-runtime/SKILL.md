---
name: airi-speech-runtime
description: >-
  Trace Rune completed-reply speech, UST, chunking, priority, replace/interrupt,
  cancellation receipts and playback-driven lip sync through the profile's
  single anima-runtime voice queue. Use airi-audio-pipeline for capture and codecs.
---

# Speech intent and playback ownership

Start at `apps/anima/src/shell.rs` for automatic speech and
`apps/anima/src/voice.rs` for explicit playback. Both reach the profile-owned
`Voice` in `crates/anima-runtime/src/voice.rs`. Follow [AGENTS.md](../../../AGENTS.md)
for shared changes. Do not create another sink, daemon player or local media relay.

## Identify the path first

- `AppEvent::TurnFinished` is the host's automatic trigger. Check session,
  message identity, completed outcome, visibility and `SpeechSettings.enabled`
  before `RuntimeHandle::speak`. Never enqueue cancelled, failed, superseded or
  foreign replies. This is completed-turn speech; the existence of `TtsChunker`
  does not mean chat deltas are played as they arrive. [Pacing](../airi-conversational-pacing/SKILL.md)
  preferences are not a turn timer.
- `speak_intent` accepts `IntentOptions` and returns a `SpeechIntent`. Keep the
  ticket alive until `wait` completes. Drop cancels that exact job, not a later
  job reusing its ID. `speak` waits and translates aborted playback to cancellation.
- The playground explicitly calls `synthesize` then `play_pcm`; [Gemini Live](../airi-gemini-live-api/SKILL.md)
  supplies already decoded `Pcm`. Both use the same output queue. Explicit PCM
  ignores automatic speech opt-in, **not** mute, pause or device failure.

## Diagnose a missing, reordered or stale utterance

1. `Voice::enqueue` admits bounded text or finite, complete interleaved frames.
   Pending order is descending priority then FIFO. Named weights are 0/100/200/300;
   finite numeric weights round, unknown names and nonfinite values are normal.
   `Queue` never preempts; `Interrupt` requires at least the active weight;
   `Replace` runs next regardless of weight. Preserve pending survivors.
2. Track the `VoiceRoute` captured for the request. A single utterance uses one
   synthesis plan across all chunks. A route change revokes stale work, including
   queued clips; it must not redirect text to the newly selected provider.
   Check gain and `UstOptions::from_settings` on the **spoken copy**. Match the
   virtual profile or base provider/voice, never an arbitrary first profile.
   `apply_ust` preserves disabled input. `TtsChunker`
   separately filters split ACT markers and fences, keeps Unicode scalars intact
   and flushes the tail once. Empty transformed output is not successful playback.
3. `RuntimeBackend::play` → `crates/anima-runtime/src/device.rs::play`. Meter
   callbacks come from consumed samples, not synthesis duration. Check the active
   job and clip generation before emitting `VoiceEvent::Level`. In the shell,
   `Stopped` and `Error` reset `stage::spoken_level`. Never replay stale levels.
4. Before playback, cancellation yields `VoiceError::Cancelled`; after playback
   starts, an aborted `SpeechReceipt` counts only completed clips. `interrupt`
   affects the active job, `clear_pending` only the tail. **Stop all audio**
   revokes pending input, host preparation and playback; `pause_speech` also
   blocks new submissions until `resume_speech` without replay. **Stop Live**
   drops only Live work. Do not wait behind synthesis before cancelling.

`apps/flutter/lib/speech/speech_intent_queue.dart` and `pcm_player.dart` are
historical behavior references, not alternate owners. The Rust queue serializes
preparation and playback; a provider success alone does not prove audibility.

## Coordinator checks

```sh
cargo test --locked -p anima-runtime --test voice
cargo test --locked -p anima-runtime --test voice-legacy-c
cargo test --locked -p anima-app --features ui-test --test voice
```

Check ordering, late callbacks, cancellation and mute independently. Actual
output and mouth movement need manual observation on the user's own compositor.
