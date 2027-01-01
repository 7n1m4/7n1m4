---
name: anima-local-inference-engines
description: >-
  Diagnose Rune local engine availability, client preparation and actual inference:
  Kokoro, Whisper, desktop Piper and llama.cpp GGUF. Distinguish unavailable
  features, account/model selection and runtime failures from playback problems.
---

# Local inference and readiness

Start at `apps/anima/src/providers.rs` (Prepare engine / Release engine) or
`apps/anima/src/voice.rs` (saved voice or transcription selection). Follow
[AGENTS.md](../../../AGENTS.md). No model, subprocess, device or network probe
belongs on the Rune frame path. Do not download assets or launch external
programs as diagnostics without explicit permission.

## Resolve what “ready” means

- `crates/anima-runtime/src/provider_tools.rs` maps provider capabilities to
  `EngineState`. `FeatureDisabled`, `Unavailable`, `Remote`, `Unloaded` and
  `Prepared` are different. `load_provider_engine` / `dispose_provider_engine`
  manage reusable **Kokoro and Whisper** clients, not arbitrary registry rows.
  `apps/anima/Cargo.toml` forwards the optional `kokoro`, `whisper-local` and
  `local-llm` features; the default list is empty.
- In `crates/anima-runtime/src/engines.rs`, `prepare_engine` checks assets and
  `Engines::prepare` retains a lazy client keyed by saved family/instance and
  matched against `NativeSpec`. `engine_prepared` reports cache ownership, not
  model quality, a loaded inference context or playback. A failed replacement
  cannot silently use the old configuration. Release leaves accepted work its
  own reference. Resolve aliases for dispatch, not to borrow another account.
- `chosen_path` prefers a selected model hint, then an account path, environment
  override and profile-cache default where provided. Local hints are **file
  paths**, not model catalog labels. Check for nonempty files before inference.

## Engine-specific failures

- **Whisper:** `whisper-local` → `WhisperLocalClient` in
  `crates/anima-stt/src/stt/whisper_local.rs`. A saved hearing model wins;
  `custom` requires an explicit value. `file:anima-managed/whisper` requires
  verified bytes from this profile, not a path from an account or the environment.
  Reject a missing or altered model even when a client is warm. Otherwise respect
  a chosen file. Without a selection, check the account model path, then
  `AIRI_QT_WHISPER_MODEL`, then `models/ggml-base.en.bin` under the profile cache.
  Whole utterances are mono 16 kHz signed PCM16. Trace capture, WAV decoding
  and draft insertion in the [audio pipeline](../anima-voice-pipeline/SKILL.md).
- **Managed models:** follow `crates/anima-runtime/src/downloads.rs`. Consent
  starts a pinned transfer; Download does not select a hearing model. Only
  explicit use does. Moondream is a verified cache file, not an available engine.
- **Kokoro:** `kokoro-local` → `KokoroSynthesizer` in
  `crates/anima-speech/src/client_kokoro.rs`. Check `AIRI_QT_KOKORO_MODEL` or
  cache `models/kokoro/kokoro-v1.0.onnx`, and `AIRI_QT_KOKORO_VOICES_DIR` or
  adjacent `voices/<voice>.bin`. The active voice belongs only to the selected
  account; otherwise use the account voice or `af_heart`. No auto-download.
  Optional eSpeak is external; its absence is distinct from missing voice data.
- **Piper:** desktop `piper-local` (legacy `piper`) → `PiperPlan`. Check model
  (`PIPER_MODEL` if unset), adjacent `.onnx.json`, and the saved executable,
  `PIPER_PATH` or executable on PATH. Text goes to stdin. Require success and a
  bounded WAVE file; timeout or cancellation must not leave a child running.
  It is not a retained native client. Old Pocket and Moss preferences do not
  supply inference adapters. Never substitute synthesized silence.
- **GGUF preferences:** `apps/anima/src/settings/local_inference.rs` saves
  model options separately from the selected chat account. Confirm availability
  in this build before diagnosing a model path. A successful save does not
  prepare a client or start generation.
- **GGUF chat:** `crates/anima-core/src/chat.rs::resolve_provider` selects
  `llama-cpp-local` with `local-llm`. `AIRI_QT_LLAMA_MODEL` overrides the
  `LocalLlmSettings` path. `crates/anima-local-llm/src/lib.rs` owns
  `LlamaChatProvider`, shared model reuse, serialized context creation and
  blocking inference. Dropping the stream cancels generation. It is not a local
  HTTP server, a vision adapter or a speech-cache entry.

## Coordinator checks

```sh
cargo test --locked -p anima-runtime --test engines
cargo test --locked -p anima-runtime --test voice-legacy-e piper_engine_uses_saved_paths_captures_text_and_maps_failures
cargo test --locked -p anima-runtime --features kokoro --lib engines::tests::preparing_kokoro_uses_its_account_voice_instead_of_another_engines_selection
```

The Piper adapter case uses a Unix fixture; the Kokoro desktop case checks
preparation only. Neither proves real model output. Flutter's
`apps/flutter/lib/speech/piper_tts_engine.dart` is comparison evidence, not a
fallback. Verify real assets and hardware separately by authorized manual use.
