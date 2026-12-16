---
name: airi-audio-pipeline
description: >-
  Implement/debug Rust TTS synthesis, STT transcription, daemon stt_session streaming, VAD/mic capture, PCM/WAV playback, VoiceProfiles/UST, Flutter speech engines. Intent scheduling uses airi-speech-runtime; Gemini Live sessions use airi-gemini-live-api; local kokoro/whisper engines use airi-local-inference-engines.
---

# Audio Pipeline

Rust daemon owns synthesis/transcription verbs (returns audio bytes/text, no daemon playback); Flutter is the sole UI and local playback/mic surface. Intent queue/cancel belongs to [speech runtime](../airi-speech-runtime/SKILL.md); Gemini Live sockets belong to [Gemini Live](../airi-gemini-live-api/SKILL.md); new provider registration belongs to [provider core registry](../airi-provider-core-registry/SKILL.md).

## Source map (repo-relative, actionable entry points only)

- **Daemon verbs (actual wiring):** `crates/anima-daemon/src/gateway.rs` handlers `speech.synthesize`, `stt.transcribe`, `stt_session.connect/send/close`; admission/selection in `crates/anima-daemon/src/core.rs`: `SPEECH_SYNTHESIZE_ALLOWED`, `normalize_speech_provider_id`, `stt_cloud_selection`, `stt_transcribe`; streaming registry `crates/anima-daemon/src/stt_session.rs` (`SttSessionRegistry`, `decode_chunk`); frames `events.rs` (`stt_session_frame`).
- **Rust TTS library:** `crates/anima-speech/src/config.rs` (`TtsProviderKind`/`find_tts_provider`/`build_tts_client`), `synth.rs` (`SpeechSynthesizer`); add a client beside existing `client_*.rs` only when its `TtsProviderKind` is admitted (below). The former `pipeline.rs` (`SpeechPipeline`) and `player.rs` (rodio sink) are retired — Rust returns bytes, Flutter plays them.
- **Rust STT library:** `crates/anima-stt/src/stt.rs` (`SttClient`, `SttRequest`, `SttEvent`); implementations under `crates/anima-stt/src/stt/` — note which one the daemon verb actually calls (below). The former Rust capture/VAD surface (`capture.rs`/`AudioCapture`, `vad.rs`/`SileroVad`, `vad_probe`) is retired (w7384/w7385) — no Rust VAD remains; live capture/VAD is Flutter-side (`VadGate`). (The former `mic.rs` `MicService` front-end is retired.)
- **Flutter:** UST/text transform `apps/flutter/lib/speech/speech.dart` (`UstOptions`, wired in `apps/flutter/lib/main.dart`); local engines `piper_tts_engine.dart`/`sherpa_tts_engine.dart` as direct classes (the former `speech_provider_registry.dart` is retired); playback `pcm_player.dart` + `pcm_source.dart`/`wav_pcm_source.dart`; hearing `apps/flutter/lib/daemon_client/stt_session_client.dart` (`SttSessionClient`) and `apps/flutter/lib/features/speech/stt_session_controller.dart` (`VadGate`).

## Library capability != daemon exposure

- `speech.synthesize` (gateway) admits only `core.rs` `SPEECH_SYNTHESIZE_ALLOWED` ids after `normalize_speech_provider_id` alias mapping; non-admitted ids fail `not admitted` (check `providers.capabilities` `speechSynthesize`). It returns **base64 audio bytes, it does not play** — playback is Flutter `PcmPlayer` (the Rust `player.rs` sink is retired). `moss-nano-local`/`pocket-tts-local`/`ming3-local` are admitted but `build_tts_client` returns honest `UnsupportedProvider`; `kokoro-local` is `TtsStatus::Partial`. Remote-family client `base_url` is dropped (SSRF guard); loopback families accept loopback-only.
- `stt.transcribe` (`core.rs::stt_transcribe`) routes **only**: no hint or `whisper-local` -> `WhisperLocalClient`; the six ids in `stt_cloud_selection` (`openai-[compatible-]audio-transcription`, `openrouter-…`, `deepgram-…`, `xai-…`, `comet-api-…`) -> `OpenAiTranscribeClient` with saved-provider baseUrl/key/model. Other library clients (Aliyun NLS, Deepgram streaming) are **not** reachable through this verb; Aliyun/browser rows in `TRANSCRIPTION_REGISTRY` are rejected by `stt_cloud_selection`. `path` input is sandboxed to the daemon media dir, max 50 MB.

## Invariants / pitfalls

1. **Credentials stay daemon-side.** `stt.transcribe` rejects supplied credentials and base URLs before provider selection, even for local requests. Local Whisper needs no key. Cloud selection requires a saved base URL, with an optional key (`core.rs::stt_cloud_selection`). Deepgram streaming requires a saved key.
2. **Streaming STT is Deepgram-only.** `stt_session.connect` with any other provider id fails; whole-blob `stt.transcribe` covers only the six `stt_cloud_selection` cloud ids (via `OpenAiTranscribeClient`) plus local `whisper-local` — Aliyun NLS is **not** supported by either daemon verb despite its library client and `TRANSCRIPTION_REGISTRY` row. Interim frames must never become a second user turn; only `final` commits.
3. **Session lifecycle:** `SttSessionRegistry` mints ids, `send` base64-decodes via `decode_chunk` to `i16` PCM, sweeps stale sessions (`sweep_locked`), frames are sessionId-filtered on Flutter. Late frames after `close` must be dropped (`SttSessionClient` closed-state isolation) and must not flip a restarted session to unavailable.
4. **UST before synthesis, raw text preserved.** In `apps/flutter/lib/main.dart` the empty check is on the **trimmed pre-transform** text (`if (text.isNotEmpty)` before `applyUstTransform(text, ustOptions())`), so a brackets-only turn can still enqueue and transform to empty downstream — do not claim main.dart guards transformed-empty. Apply `UstOptions` (bracket/code-block/link/legacy modes) leaving display text intact; never strip all parentheses unconditionally.
5. **PCM format discipline:** check `AudioFormat`/sample rate/channels before decode; Kokoro is 24 kHz `f32`-origin, player sources expect s16 PCM. Encoded WAV/MP3 fed as raw PCM = stutter/garble. `wav_from_pcm16` wraps OpenRouter-style PCM16 deltas.
6. **Missing local model != fake audio.** Piper/Sherpa (`TtsEngineUnavailable`) and whisper_local/Kokoro `ensure_model` failures must surface as unavailable/error, never silent PCM substitution. Whisper path env overrides: `AIRI_QT_WHISPER_MODEL`, `AIRI_QT_WHISPER_SKIP_DOWNLOAD`. Do not claim real-engine audio from unit tests unless the test actually loads a model/engine binary; most Flutter speech tests use fakes/fixtures.
7. Diagnose silence by stage: provider config → UST-empty → synth error result (`SpeechError`) → decode → wrong Flutter audio session/device → cancelled intent (speech-runtime). Diagnose stutter at PCM conversion/player queue in `pcm_player.dart`, not by adding retries.

## Troubleshooting steps

1. Reproduce with the named test below for the layer (client / daemon verb / Flutter controller).
2. For TTS: trace `TtsProviderConfig.id` → `find_tts_provider` kind/status → `build_tts_client` → client wire shape; check `TtsStatus::Unsupported` stubs early.
3. For STT: confirm Flutter mic capture (`RecordMicInput` in `apps/flutter/lib/speech/mic_input.dart`) → Flutter RMS `VadGate` (`apps/flutter/lib/features/speech/vad_gate.dart` — energy gate mapping the persisted Silero-probability `vadThreshold` to RMS levels; the retired Rust VAD/capture surface is gone, Dart `VadGate` is the production replacement) → `stt_session.send` chunk size/encoding → interim vs final frame kinds.
4. For device switches: preserve permission errors, track cleanup, and reselect on disappearance; verify on the actual output route.

## Verification (narrow, run from repo root unless noted)

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test for the layer (`cargo test -p anima-speech --locked`, `cargo test -p anima-daemon --locked stt_session`, or `flutter test test/stt_session_client_test.dart`) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- `cargo test -p anima-speech --locked` — expect the synth/client units pass. (The former `--test mock_tts_e2e` drove the retired `pipeline.rs` playback path and was deleted with it; provider errors surface as `SpeechError`s from the surviving synth clients.)
- `cargo test -p anima-stt --test mock_stt --locked` — expect `transcribe_pcm_roundtrip_against_mock_server` pass against mock OpenAI-compatible server.
- `cargo test -p anima-daemon --locked stt_session` — expect `stt_session_verbs_registered_and_gated`, `stt_session_connect_without_key_and_with_client_key_fail_cleanly`, `stt_session_send_bounds_and_close_idempotent` pass.
- From `apps/flutter`: `flutter test test/stt_session_client_test.dart test/e2e_stt_transcribe_test.dart test/speech_tts_runtime_test.dart test/pcm_player_queue_test.dart` — expect sessionId filtering, interim/final/error parsing, closed-stream isolation, and PCM-queue behavior through `PcmPlayer` fakes; treat any real Piper/Sherpa/Kokoro/Whisper-model case as opt-in only when its model fixture is present, otherwise expect an unavailable-engine result.
- Daemon admission units (in `core.rs` tests): `stt_cloud_selection_admits_openai_compatible_rows`, `stt_cloud_selection_rejects_local_and_unknown_ids`, `stt_transcribe_missing_audio_and_cloud_row_errors_are_typed`.
