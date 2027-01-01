---
name: anima-voice-pipeline
description: >-
  Trace Rune Voice settings, microphone consent, VAD, draft dictation, WAV transcription, synthesis and CPAL device output through anima-runtime, plus completed-reply speech, UST, chunking, priority, replace and interrupt, cancellation receipts and playback-driven lip sync through the profile's single anima-runtime voice queue.
---

# Voice input and output

Start at `apps/anima/src/voice.rs` and follow the action into
`crates/anima-runtime/src/engines.rs` (inference),
`crates/anima-runtime/src/voice.rs` (playback queue) or
`crates/anima-runtime/src/device.rs` (hardware). The Rune view holds
edits and work tickets, not a second provider registry. Follow [AGENTS.md](../../../AGENTS.md)
for ownership and verification. Never add a local audio relay or start sensing on launch.

## Follow a user action

- **Guided setup** uses `onboarding/hearing.rs` and `onboarding/speech.rs`.
  Keep the microphone decision separate from checking the selected engine.
  Changing the route or leaving the step invalidates pending results. Stop only
  the sample owned by this step; never stop an unrelated reply. A device list,
  a submitted request and audible output are three different observations.

- **Listening → List audio devices** calls `device::devices` explicitly. `refresh`
  independently loads `SpeechSettings`, `HearingSettings` and `AudioDeviceSettings`.
  Device edits use `update::<AudioDeviceSettings>`. Speech and listening use
  `update_speech`, `update_hearing` or `update_hearing_with_presets`. Preserve
  unedited options and reject stale account changes.
  Empty output means system default; input requires a saved, enabled, named device.
  Two devices with the same name are ambiguous, not interchangeable. Select
  a unique name or resolve the duplicate before recording or playing audio.
- **Dictate to current draft** → `listen` → `allow_mic` → `record_utterance` → `VoiceRoute::transcribe`.
  Consent covers one recording, not the next request or a different input.
  A pending request is invalidated by saving listening/device settings. Do not show
  capturing until actual samples arrive. `device::capture` owns the CPAL stream;
  an OS denial, disconnect or missing device is not a successful silent recording.
  A held Finish or Discard belongs to one recording, not the next recording
  in the same slot. Check Down → replacement → Up and a deliberate second press
  without starting hardware.
- `VadGate` processes mono 16 kHz signed PCM16. Entry RMS is `vad_threshold × 0.1`,
  exit one third of entry; keep 80 ms pre-roll and 400 ms tail. Manual mode or an
  invalid/zero threshold passes chunks through. Reset buffered samples per capture.
  Tap-to-talk can end a phrase early. Rune dictation stops at 30 seconds
  (`MIC_SECONDS`) without rearming. The legacy Flutter `DictationController`
  limits a recording to 24 seconds to fit its channel frame. That transport
  limit does not apply to Rune.
- Finish the utterance before transcription. `engines.rs` selects local Whisper
  or an OpenAI-compatible transcription endpoint for the saved account. A
  retired selection must not send audio to a different service. `finish_dictation`
  checks the ticket, input, session, character and original draft before
  `chat::dictated`. If the draft changed, retain the words for review instead
  of overwriting it. Never auto-send. `VoiceView::cancel_dictation` revokes
  only the draft's capture and pending grant.
- **Choose WAV and transcribe** → `picked_audio` → `engines::decode_audio` →
  `transcription_pcm` → `transcribe`. The picker limit is 8 MiB and 30 seconds;
  the result stays in the playground. Changing the selected account while the
  picker is open invalidates that request; choose the recording again. The
  runtime's 50 MiB encoded-media limit does not relax the picker limit. Never reinterpret
  unknown containers as PCM.
- **Synthesize and play** calls `RuntimeHandle::synthesize` then `play_pcm`.
  Check the selected account, model, decoding, volume and `device::play` separately.
  The playground uses explicit text, unlike [automatic speech](../anima-voice-pipeline/SKILL.md).
  A synthesis result is not a playback receipt. Keep credentials and provider
  diagnostics out of view state; never switch providers on failure.

For model availability use [local engines](../anima-local-inference-engines/SKILL.md).
For remote audio formats see [provider adapters](../anima-provider-system/SKILL.md).

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test voice
cargo test --locked -p anima-app --features ui-test --lib voice::tests::vad_
cargo test --locked -p anima-runtime --test engines
```

These cover consent, routing, audio conversion and transcript boundaries, not
actual microphone permission, recording or audible output. Only the operator
can establish device behavior manually on the user's Wayland session.

## Merged from anima-speech-runtime

## Speech intent and playback ownership

Start at `apps/anima/src/shell.rs` for automatic speech and
`apps/anima/src/voice.rs` for explicit playback. Both reach the profile-owned
`Voice` in `crates/anima-runtime/src/voice.rs`. Follow [AGENTS.md](../../../AGENTS.md)
for shared changes. Do not create another sink, daemon player or local media relay.

### Manage a voice profile

- **Voice → Voice profiles** opens [`voice/profiles.rs`](../../../apps/anima/src/voice/profiles.rs). Edit the ID when creating a new profile. Save the draft and select playback explicitly; typing a sample previews transformed **text** without opening the microphone, starting synthesis or changing the selected profile. Cancel an edit or back out of a deletion without writing.
- Follow `RuntimeHandle::voice_profiles` and `voice_profile_settings` in [`settings/voice_profiles.rs`](../../../crates/anima-runtime/src/settings/voice_profiles.rs). `create_voice_profile` admits a new ID; edit, selection and deletion check the reviewed row and playback selection. An unrelated volume edit must not revert a newer selection. Reject stale changes, ambiguous names and deletion of a profile referenced by [Your profile](../anima-settings-ui/SKILL.md).
- Edit individual speech rules without replacing an entire array. Existing replacement lists are read-only. Keep private options out of the UI but include them in the row revision, so an old draft cannot overwrite an unseen change. A successful save invalidates the old playback route; a rejected save must not.
- A local voice profile ID is not an engine voice. Check the selected base provider, instance, model and voice before synthesis. Switching from a virtual voice during setup must not send the old ID to a direct provider. Check the transformed sample separately from the production speech request: seeing the expected text is not evidence of playback.
- If the primary account disappears during an edit, the saved route must still identify that missing account, not an available sibling. `update_speech` compares the original provider, model and voice under the writer lock. A conflict leaves the edit visible until the user discards it and successfully reloads the current route.

### Identify the path first

- `AppEvent::TurnFinished` triggers completed-reply speech. Check session,
  message identity, completed outcome, visibility and `SpeechSettings.enabled`
  before `VoiceRoute::speak_captioned`. Never enqueue cancelled, failed, superseded or
  foreign replies. This is completed-turn speech; the existence of `TtsChunker`
  does not mean chat deltas are played as they arrive.
- For a [reviewed phrase while waiting](../anima-conversational-pacing/SKILL.md),
  trace `VoiceRoute::try_filler` on this same queue. The first usable answer
  revokes unstarted work; a playing phrase has a bounded finish. Only the host
  submits the completed reply.
- `speak_intent` accepts `IntentOptions` and returns a `SpeechIntent`. Keep the
  ticket alive until `wait` completes. Drop cancels that exact job, not a later
  job reusing its ID. `speak` waits and translates aborted playback to cancellation.
- The playground explicitly calls `synthesize` then `play_pcm` on the same
  output queue. Explicit PCM ignores automatic speech opt-in, **not** mute,
  pause or device failure.

[Caption progress](../anima-caption-subsystem/SKILL.md) is private to one
utterance. `Off` preserves ordinary chunking; `Sentences` tracks visible source
sentences; only `Plank` requests 80-scalar subchunks. The mode is captured at
admission. Apply UST once, keeping positions in the original visible text.
Tiny sentences can share a clip; report its first actual source position, not
estimated word timings. A successful synthesis or silent device callback with
no consumed frames cannot advance playback. Revoke by ticket, not a reusable
ID, and ignore callbacks for earlier clips.

### Diagnose a missing, reordered or stale utterance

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

### Coordinator checks

```sh
cargo test --locked -p anima-runtime --test voice --test voice_profiles --test engines
cargo test --locked -p anima-runtime --test voice-legacy-c
cargo test --locked -p anima-app --features ui-test --test voice --test voice_profiles --test stage_studio
```

Check ordering, late callbacks, cancellation and mute independently. Actual
output and mouth movement need manual observation on the user's own compositor.

