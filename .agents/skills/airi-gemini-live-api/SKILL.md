---
name: airi-gemini-live-api
description: >-
  Diagnose Rune Live conversation and anima-runtime's outbound Gemini session:
  saved account admission, AUDIO setup, optional grounding, transcript ordering,
  microphone consent, queued audio and cancellation. No internal relay.
---

# Gemini Live in the local app

`apps/anima/src/voice.rs` owns the Live panel, consent and presentation.
`crates/anima-runtime/src/live.rs` owns `RuntimeHandle::run_live`, credentials,
provider setup, bounded decoding and shutdown. Follow [AGENTS.md](../../../AGENTS.md).
The WebSocket connects to **Google**, not another Anima process. Only this
provider boundary uses Google JSON and base64 audio. Never log URLs with keys,
raw frames, provider errors, prompts or audio.

## Trace a session

1. **Start Live** → `start_live` → `live_session`. Each invocation owns its own
   bounded `LiveInput`/`LiveEvent` channels and work ticket. A restart cannot
   accept the former session's completion or overwrite its transcript. Starting
   Live alone never opens a microphone.
2. `live_config` requires an enabled primary/default `google-generative-ai`
   account and a saved, unmasked key. No arbitrary sibling. Setup includes the
   saved character and user text, the direct speech voice (`Puck` for an empty
   voice or a virtual profile; never send a local selector as a Gemini voice),
   `models/gemini-3.1-flash-live-preview`, `responseModalities: ["AUDIO"]` and
   both transcription requests. Only explicit grounding adds `google_search`.
   A missing key is unavailable, not a reason to activate another provider.
3. `gemini_session` sends setup first. `drive_live` waits for `setupComplete`
   before publishing `Ready` and releasing bounded early events. A socket open
   is insufficient. Check the 15-second setup deadline, 1 MiB frame limit,
   eight sessions per kind and 15-minute input-idle limit before blaming UI state.
4. `enqueue_live_text` keeps blank, backpressured and closed-channel edits.
   **Use microphone in Live** requires another explicit grant and a saved input.
   `live_capture` supplies mono 16 kHz PCM16. `decode_live` preserves both speaker
   directions and word-separating whitespace. `decode_pcm` accepts mono PCM16;
   honor the declared rate, default 24 kHz. Malformed parts are not transcripts.
5. `present_live` keeps transcripts moving during `play_pcm`. `Finished` marks
   `turnComplete`, **not** session closure: keep the current clip, discard only
   this turn's waiting tail. `VoiceView::end_live` cancels Live capture and drops
   the Live playback future without stopping unrelated speech. The runtime attempts
   one `audioStreamEnd` after setup, then a bounded close; stopping before setup
   must not send audio input. Do not abort the provider's cleanup task or depend on
   capacity in the normal input channel to stop it.

`apps/flutter/lib/features/speech/live_session_controller.dart` is a historical
comparison for ordering and teardown only. Do not restore relay subscriptions,
session-ID RPCs or a second player. `run_dictation` is Deepgram STT, not Gemini;
see [audio pipeline](../airi-audio-pipeline/SKILL.md).

## Coordinator checks

```sh
cargo test --locked -p anima-runtime --test live
cargo test --locked -p anima-runtime --lib live::tests::
cargo test --locked -p anima-app --features ui-test --test voice live_start_without_a_saved_google_account_shows_unavailable_and_keeps_microphone_off
cargo test --locked -p anima-app --features ui-test --lib voice::tests::live_turn_completion_drops_only_waiting_audio_and_stop_releases_the_active_clip
```

Admission and in-memory socket tests are not evidence of a successful Google
connection or audible hardware. Live E2E is manual on the user's Wayland compositor.
