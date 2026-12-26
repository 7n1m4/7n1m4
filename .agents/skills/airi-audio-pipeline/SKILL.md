---
name: airi-audio-pipeline
description: >-
  Trace Rune Voice settings, microphone consent, VAD, draft dictation, WAV
  transcription, synthesis and CPAL device output through anima-runtime. Use
  airi-speech-runtime for intent ordering and airi-gemini-live-api for Live.
---

# Voice input and output

Start at `apps/anima/src/voice.rs` and follow the action into
`crates/anima-runtime/src/engines.rs` (inference), `crates/anima-runtime/src/live.rs`
(streaming), `crates/anima-runtime/src/voice.rs` (playback queue) or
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
  Save via `RuntimeHandle::update`; preserve unedited profile and provider options.
  Empty output means system default; input requires a saved, enabled, named device.
  Two devices with the same name are ambiguous, not interchangeable. Select
  a unique name or resolve the duplicate before recording or playing audio.
- **Dictate to current draft** → `listen` → `allow_mic` → `dictate` → `capture_audio`.
  Consent is for this request, not a reusable grant for another input or Live.
  A pending request is invalidated by saving listening/device settings. Do not show
  capturing until actual samples arrive. `device::capture` owns the CPAL stream;
  an OS denial, disconnect or missing device is not a successful silent recording.
  A held Finish or Discard belongs to one recording, not the next recording
  in the same slot. Check Down → replacement → Up and a deliberate second press
  without starting hardware.
- `VadGate` processes mono 16 kHz signed PCM16. Entry RMS is `vad_threshold × 0.1`,
  exit one third of entry; keep 80 ms pre-roll and 400 ms tail. Manual mode or an
  invalid/zero threshold passes chunks through. Reset buffered samples per capture.
  Tap-to-talk can end a phrase; all captures stop by 30 seconds and never rearm.
- `deepgram-transcription` uses `RuntimeHandle::run_dictation`: wait for `Ready`,
  then stream. A provisional line replaces the last one; an empty final clears it.
  Finish drains late finals; Stop cancels. Other selected engines use `transcribe`
  once on bounded samples. `dictation_event` checks the ticket, session, character
  and original draft before `chat::dictated`. Never auto-send, overwrite a changed
  draft or insert interim text. `VoiceView::cancel_dictation` revokes only the draft's
  capture and pending grant. The view retains final words that cannot be inserted.
- **Choose WAV and transcribe** → `picked_audio` → `engines::decode_audio` →
  `transcription_pcm` → `transcribe`. The picker limit is 8 MiB and 30 seconds;
  the result stays in the playground. Changing the selected account while the
  picker is open invalidates that request; choose the recording again. Deepgram
  supports streaming dictation here, not recorded-file upload. The runtime's
  50 MiB encoded-media limit does not relax the picker limit. Never reinterpret
  unknown containers as PCM.
- **Synthesize and play** calls `RuntimeHandle::synthesize` then `play_pcm`.
  Check the selected account, model, decoding, volume and `device::play` separately.
  The playground uses explicit text, unlike [automatic speech](../airi-speech-runtime/SKILL.md).
  A synthesis result is not a playback receipt. Keep credentials and provider
  diagnostics out of view state; never switch providers on failure.

Compare `apps/flutter/lib/features/speech/vad_gate.dart` and
`apps/flutter/lib/features/speech/stt_session_controller.dart` only for retained
input behavior. The former daemon session IDs and encoded
client payloads are not part of this typed path. For model availability use
[local engines](../airi-local-inference-engines/SKILL.md).

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test voice
cargo test --locked -p anima-app --features ui-test --lib voice::tests::vad_
cargo test --locked -p anima-runtime --test engines
cargo test --locked -p anima-runtime --lib live::tests::dictation_
```

These cover consent, routing, audio conversion and transcript boundaries, not
actual microphone permission, recording or audible output. Only the operator
can establish device behavior manually on the user's Wayland session.
