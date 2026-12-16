---
name: airi-local-inference-engines
description: >-
  Load/debug on-device inference: Rust anima-local-llm GGUF/llama.cpp, whisper-local STT, Kokoro TTS; Flutter Piper and sherpa-onnx TTS engines, missing-model and fake-PCM failures. Provider definitions use airi-provider-core-registry; retrieval ranking uses airi-memory-retrieval-engine.
---

# AIRI Local Inference Engines

Rust daemon owns native model loading and inference; Flutter owns its two on-device TTS engines.

## Rust engines (daemon)

### Local LLM: GGUF via llama.cpp

- `crates/anima-local-llm/src/lib.rs`: `LlamaChatProvider` (`PROVIDER_ID = "llama-cpp-local"`), `LocalLlmConfig` (defaults: context 2048, temperature 0.8, max tokens 512, GPU layers 0). Implements `anima_llm::ChatProvider` in-process, no HTTP server.
- Model source: `AIRI_QT_LLAMA_MODEL` wins, else `settings/local-llm` (`modelPath`, `contextSize`, `temperature`, `maxTokens`, `gpuLayers`) in `crates/anima-core/src/settings.rs` (`LocalLlmSettings`). Core `resolve_provider` in `crates/anima-core/src/chat.rs` intercepts id `llama-cpp-local` before HTTP registry lookup; feature `local-llm` on `anima-core` gates the dependency (default off).
- Invariants: model loaded once per provider instance and reused (`load_model` returns the same `Arc`); context creation serialized process-wide (`CONTEXT_LOCK`); generation runs on `tokio::task::spawn_blocking`, never the async executor; dropping the stream cancels generation.
- Symptoms: empty model path or missing `.gguf` file rejects with `LlmError::InvalidConfig`; image input is rejected (no vision in the local engine); template-less GGUFs fall back to the generic `### System:` prompt in `crates/anima-local-llm/src/prompt.rs` with a logged warning and weaker output.
- Registry row: `crates/anima-llm/src/registry.rs` (`llama-cpp-local`, `CredentialSchema::local_engine()`). Provider definitions belong to `airi-provider-core-registry`; dispatch/stream semantics belong to `airi-llm-dispatch-gateway`.

### STT: whisper-local

- `crates/anima-stt/src/stt/whisper_local.rs`: `WhisperLocalClient` (`id() = "whisper-local"`), whole-blob `SttClient`, `whisper-rs` over s16 PCM converted to f32 at 16 kHz mono.
- Model: `ggml-base.en.bin` (~148 MB, English-only) cached under `<data_dir>/airi-slint/models/`. Path precedence in `resolve_model_path` is explicit argument, then non-empty `AIRI_QT_WHISPER_MODEL`, then the default cache path; `AIRI_QT_WHISPER_SKIP_DOWNLOAD=1` disables download. Never commit the model file; downloads below 100 MB are refused as error pages.
- Symptoms: non-16 kHz input is rejected; empty PCM is rejected; short clips may hallucinate tokens from whisper.cpp padding; no streaming. Live test gated on `WHISPER_TEST_MODEL`.
- Wiring: selection and transcribe path in `crates/anima-daemon/src/core.rs` (`whisper-local` -> `WhisperLocalClient`); the former `mic.rs` capture front-end is retired — live capture is Flutter-side (see [audio pipeline](../airi-audio-pipeline/SKILL.md)).

### TTS: Kokoro (Rust)

- `crates/anima-speech/src/client_kokoro.rs`: `KokoroSynthesizer`, `KokoroConfig`, `DEFAULT_VOICE = "af_heart"`, `SAMPLE_RATE = 24_000`; ONNX Runtime (`ort`) Kokoro-82M v1.0, model sha256 pinned in the module.
- Model and voice bins fetched on first run into `<data_dir>/airi-slint/models/kokoro/`; overrides `AIRI_QT_KOKORO_MODEL`, `AIRI_QT_KOKORO_VOICES_DIR`; `AIRI_QT_KOKORO_SKIP_DOWNLOAD=1` disables network. Live test gated on `KOKORO_TEST_MODEL=1`.
- G2P: prefers local `espeak-ng` (`AIRI_QT_ESPEAK` override); the rule-based fallback degrades non-English and out-of-dictionary output. Voice ids reject paths and uppercase (`validate_voice_id`).
- Wiring: `crates/anima-speech/src/config.rs` selects it; daemon constructs it in `crates/anima-daemon/src/core.rs` and `crates/anima-daemon/src/gateway.rs`. Speech intent/queue behavior belongs to `airi-speech-runtime`; synthesis plumbing to `airi-audio-pipeline`.

## Flutter engines (client UI process)

These run in the Flutter app, not the daemon; they produce PCM for the speech pipeline and must never fabricate audio.

- `apps/flutter/lib/speech/piper_tts_engine.dart`: `PiperTtsEngine` shells out to a user-installed `piper` CLI (`PIPER_PATH` or PATH), reads text on stdin, decodes the real WAVE output via `WavPcmSource`. Model via `PIPER_MODEL` or constructor `modelPath`.
- `apps/flutter/lib/speech/sherpa_tts_engine.dart`: `SherpaTtsEngine` over optional `sherpa_onnx` FFI (`OfflineTts`). No production call site registers a loader: `registerSherpaLoader` (`SherpaLoaderRegistry`) is only invoked by `apps/flutter/test/speech_tts_runtime_test.dart`. `SherpaTtsEngine.initialize()` resolves constructor `loader ?? sherpaLoader` and throws `TtsEngineUnavailable` when both are absent, so the shipped app is inactive until a host registers a real adapter and adds the plugin.
- Invariant: missing binary, model, or native library raises `TtsEngineUnavailable`; callers fall back only to an explicitly supplied real WAVE asset, never synthetic PCM. Nonzero Piper exit is reported, not decoded as audio.

## Not local engines (registry stubs and remote embeddings)

- `laya-local` and `openjev-local` rows in `crates/anima-llm/src/registry.rs` are `no_chat` stubs ("lands in a later phase"); `moondream-local` likewise has no Rust engine. Do not diagnose them as load failures.
- Embeddings are remote: `crates/anima-core/src/memory/embedding.rs` calls an OpenAI-compatible `/embeddings` endpoint (`EmbeddingClient`). Ranking and index semantics belong to `airi-memory-retrieval-engine`.

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-local-llm --lib tests::` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

1. Rust local LLM: from repo root, `cargo test -p anima-local-llm --lib tests::` — expect `local_llm_config_defaults_match_spec`, `local_llm_config_serializes_camel_case`, `sampler_selection_treats_nonpositive_and_nan_as_greedy`, `seed_plumbing_is_stable_for_reproducible_sampling`, `models_reports_single_local_model`, `stream_rejects_empty_model_path`, and `stream_rejects_missing_file` to pass.
2. Rust STT: `cargo test -p anima-stt --lib whisper_local::tests` — expect `id_is_whisper_local`, `empty_pcm_is_rejected`, `non_16khz_is_rejected`, `s16_to_f32_scales_to_unit_range`, `resolve_model_path_prefers_explicit`, `resolve_model_path_env_override`, and `model_switch_preserves_in_flight_context_and_failed_load_keeps_cache` to pass (live transcription additionally needs `WHISPER_TEST_MODEL`).
3. Rust TTS: `cargo test -p anima-speech --lib client_kokoro::tests` — expect `phoneme_table_has_boundary_glyph`, `vocab_binary_search_hits_all_entries`, `degraded_g2p_maps_common_words`, `voice_id_validation_rejects_paths_and_uppercase`, `style_vector_picks_expected_row`, and `wav_output_roundtrip_shape` to pass (live synth needs `KOKORO_TEST_MODEL=1`).
4. Flutter TTS: from `apps/flutter`, `flutter test test/speech_tts_runtime_test.dart` — expect Piper WAVE-driven LipSync, missing-model `TtsEngineUnavailable`, nonzero-exit reporting, and sherpa registry-adapter tests to pass without a real `piper` binary.
