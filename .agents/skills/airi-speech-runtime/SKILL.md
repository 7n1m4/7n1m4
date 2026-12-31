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

## Manage a voice profile

- **Voice → Voice profiles** opens [`voice/profiles.rs`](../../../apps/anima/src/voice/profiles.rs). Edit the ID when creating a new profile. Save the draft and select playback explicitly; typing a sample previews transformed **text** without opening the microphone, starting synthesis or changing the selected profile. Cancel an edit or back out of a deletion without writing.
- Follow `RuntimeHandle::voice_profiles` and `voice_profile_settings` in [`settings/voice_profiles.rs`](../../../crates/anima-runtime/src/settings/voice_profiles.rs). `create_voice_profile` admits a new ID; edit, selection and deletion check the reviewed row and playback selection. An unrelated volume edit must not revert a newer selection. Reject stale changes, ambiguous names and deletion of a profile referenced by [Your profile](../airi-settings/SKILL.md).
- Edit individual speech rules without replacing an entire array. Existing replacement lists are read-only. Keep private options out of the UI but include them in the row revision, so an old draft cannot overwrite an unseen change. A successful save invalidates the old playback route; a rejected save must not.
- A local voice profile ID is not an engine voice. Check the selected base provider, instance, model and voice before synthesis. Switching from a virtual voice during setup must not send the old ID to a direct provider. Check the transformed sample separately from the production speech request: seeing the expected text is not evidence of playback.
- If the primary account disappears during an edit, the saved route must still identify that missing account, not an available sibling. `update_speech` compares the original provider, model and voice under the writer lock. A conflict leaves the edit visible until the user discards it and successfully reloads the current route.

## Identify the path first

- `AppEvent::TurnFinished` triggers completed-reply speech. Check session,
  message identity, completed outcome, visibility and `SpeechSettings.enabled`
  before `VoiceRoute::speak_captioned`. Never enqueue cancelled, failed, superseded or
  foreign replies. This is completed-turn speech; the existence of `TtsChunker`
  does not mean chat deltas are played as they arrive.
- For a [reviewed phrase while waiting](../airi-conversational-pacing/SKILL.md),
  trace `VoiceRoute::try_filler` on this same queue. The first usable answer
  revokes unstarted work; a playing phrase has a bounded finish. Only the host
  submits the completed reply.
- `speak_intent` accepts `IntentOptions` and returns a `SpeechIntent`. Keep the
  ticket alive until `wait` completes. Drop cancels that exact job, not a later
  job reusing its ID. `speak` waits and translates aborted playback to cancellation.
- The playground explicitly calls `synthesize` then `play_pcm` on the same
  output queue. Explicit PCM ignores automatic speech opt-in, **not** mute,
  pause or device failure.

[Caption progress](../airi-caption-subsystem/SKILL.md) is private to one
utterance. `Off` preserves ordinary chunking; `Sentences` tracks visible source
sentences; only `Plank` requests 80-scalar subchunks. The mode is captured at
admission. Apply UST once, keeping positions in the original visible text.
Tiny sentences can share a clip; report its first actual source position, not
estimated word timings. A successful synthesis or silent device callback with
no consumed frames cannot advance playback. Revoke by ticket, not a reusable
ID, and ignore callbacks for earlier clips.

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
   job and clip generation before emitting `VoiceEvent::Level`. While
   `ReplySpeech::Playing` owns the mouth, `shell.rs` reads consumed poses in
   `poll_speech` and calls `Stage::spoken_sample` with the current actor and
   sequence. Unscoped `Level`, `Stopped` and `Error` events cannot move or reset
   that reply. Outside playback of a reply, `stage::spoken_level` handles those
   events, using a neutral pose for `Stopped` and `Error`.
4. Before playback, cancellation yields `VoiceError::Cancelled`; after playback
   starts, an aborted `SpeechReceipt` counts only completed clips. `interrupt`
   affects the active job, `clear_pending` only the tail. **Stop all audio**
   revokes pending input, host preparation and playback; `pause_speech` also
   blocks new submissions until `resume_speech` without replay. Do not wait
   behind synthesis before cancelling.

`apps/flutter/lib/speech/speech_intent_queue.dart` and `pcm_player.dart` are
historical behavior references, not alternate owners. The Rust queue serializes
preparation and playback; a provider success alone does not prove audibility.

## Coordinator checks

```sh
cargo test --locked -p anima-runtime --test voice --test voice_profiles --test engines
cargo test --locked -p anima-runtime --test voice-legacy-c
cargo test --locked -p anima-app --features ui-test --test voice --test voice_profiles --test stage_studio
```

Check ordering, late callbacks, cancellation and mute independently. Actual
output and mouth movement need manual observation on the user's own compositor.
