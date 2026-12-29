---
name: airi-audio-pipeline
description: >-
  Trace Rune Voice settings, microphone consent, VAD, draft dictation, WAV
  transcription, synthesis and CPAL device output through anima-runtime. Use
  airi-speech-runtime for intent ordering and playback cancellation.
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
  The playground uses explicit text, unlike [automatic speech](../airi-speech-runtime/SKILL.md).
  A synthesis result is not a playback receipt. Keep credentials and provider
  diagnostics out of view state; never switch providers on failure.

For model availability use [local engines](../airi-local-inference-engines/SKILL.md).
For remote audio formats see [provider adapters](../airi-provider-core-registry/SKILL.md).

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test voice
cargo test --locked -p anima-app --features ui-test --lib voice::tests::vad_
cargo test --locked -p anima-runtime --test engines
```

These cover consent, routing, audio conversion and transcript boundaries, not
actual microphone permission, recording or audible output. Only the operator
can establish device behavior manually on the user's Wayland session.
