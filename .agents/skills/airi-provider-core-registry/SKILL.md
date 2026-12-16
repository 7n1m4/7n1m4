---
name: airi-provider-core-registry
description: >-
  Define/edit Rust provider backend catalogs: LLM ProviderDef rows, credential
  schemas, CompatFlags, build_client dispatch, TTS defs, STT clients, daemon
  providers_validate/catalog. Accounts use airi-provider-store-instances;
  settings forms use airi-provider-ui-pages.
---

# AIRI Provider Core Registry

Owns backend *definitions*: static catalog rows, kinds, credential requirements,
capability flags, client construction. Daemon owns runtime instances/validation
state; Flutter only renders forms.

## Sources

- LLM catalog: `crates/anima-llm/src/registry.rs` — `PROVIDER_DEFS` (45 rows),
  `ProviderDef`, `LlmProviderKind`, `CredentialSchema`/`CredentialField`, `CompatFlags`
  (incl. `LOCAL_CPP_LOCAL`), `ProviderRegistry::{all,len,get,ids}`, `ProviderConfig`.
- LLM dispatch/clients: `crates/anima-llm/src/lib.rs` (`ChatProvider`, `build_client`),
  `crates/anima-llm/src/client_openai.rs`, `client_anthropic.rs`, `client_gemini.rs`,
  `client_stub.rs` (`UnsupportedChatClient`), all under `crates/anima-llm/src/`.
- TTS catalog: `crates/anima-speech/src/config.rs` — `TTS_PROVIDER_DEFS`, `TtsProviderDef`,
  `find_tts_provider`, `tts_provider_ids/map`, `build_tts_client[_with_voice]`.
- STT (no static catalog): trait `SttClient`/`SttStream` in `crates/anima-stt/src/stt.rs`;
  clients `crates/anima-stt/src/stt/openai.rs` (`OpenAiTranscribeClient`, also Groq),
  `deepgram.rs`, `aliyun.rs`, `whisper_local.rs` (same dir), re-exported by `crates/anima-stt/src/lib.rs`.
- Resolution: `crates/anima-core/src/providers.rs` (`resolve_provider`, `resolve_provider_selection`,
  `clean_instance_infix`, secret-key policy/strip/merge) and `crates/anima-core/src/chat.rs`
  (`resolve_provider` intercepts `llama-cpp-local` before the registry fallback, building
  `crates/anima-local-llm/src/lib.rs` `LlamaChatProvider`).
- Daemon/wire: `crates/anima-daemon/src/core.rs` (`providers_list/models/validate`),
  `crates/anima-daemon/src/provider_validation.rs` (`config_hash`, `ProviderValidationState`,
  `record_validation`), DTOs in `crates/anima-channel/src/wire.rs` + `crates/anima-channel/src/provider.rs`.

## Invariants

1. OpenAI-compatible provider = config row, not new code:
   `def(id, label, LlmProviderKind::OpenAiCompatible, base_url, CredentialSchema::openai_standard(), OPENAI_WIRE)`
   in `PROVIDER_DEFS`. `build_client` sends `OpenAiCompatible`/`LocalServer` to
   `OpenAiCompatibleClient`; only Anthropic/Gemini need dedicated clients.
2. `CompatFlags.chat=false` rows (Bedrock, `laya-local`, `openjev-local`, `typesafe-ai`,
   `llama-cpp-local`) yield `UnsupportedChatClient` failing `models()`/`stream()` with
   `LlmError::UnsupportedProvider` — never fake a client. `LOCAL_CPP_LOCAL` = chat:false,
   streaming:true, tools:false, models_endpoint:false; its real client is built in
   `crates/anima-core/src/chat.rs`, not `build_client`.
3. Vision is per-model, not per-provider; add no provider-level vision flag.
4. Alias rows (`alias_of`) keep stored configs valid and carry no behavior.
5. `ProviderConfig.extra_json` holds provider-specific options (`extra_str` reads them);
   new typed fields need a serde-alias decision in `crates/anima-llm/src/registry.rs`.
6. Validation cache key is whole-config SHA-256 (`config_hash`, `sha256-v1` in
   `crates/anima-daemon/src/provider_validation.rs`): any config change invalidates the
   cached verdict; persisted state is digest + presence metadata only, never secrets.
7. STT has no registry: new backend = module under `crates/anima-stt/src/stt/` implementing
   `SttClient`, exported from `crates/anima-stt/src/lib.rs`. TTS extends `TTS_PROVIDER_DEFS`.

## Workflow

1. LLM row: patch `PROVIDER_DEFS` in `crates/anima-llm/src/registry.rs` (kind, credential
   schema, compat flags); new id also goes into `registry_manifest_ids_present`.
2. Different wire: add `client_*.rs` implementing `ChatProvider`, branch in `build_client`
   by `LlmProviderKind` — never special-case ids (except pre-existing `llama-cpp-local`).
3. TTS row: patch `TTS_PROVIDER_DEFS` + dispatch in `crates/anima-speech/src/config.rs`.
4. Daemon picks it up unchanged: `providers_validate` checks `find_tts_provider` then
   `ProviderRegistry::get`; `providers_models` covers saved rows and unsaved inline config.

## Symptoms

- Unknown/missing provider, "unknown definitionId": id absent from `PROVIDER_DEFS` /
  `TTS_PROVIDER_DEFS`; check count pins (45) in `crates/anima-llm/src/lib.rs` tests.
- `unsupported provider:`: `chat:false` stub row by design, or `llama-cpp-local`
  reaching `build_client` instead of the `crates/anima-core/src/chat.rs` intercept.
- `invalid config:` from `build_client`: required `api_key`/`base_url` missing in stored
  config; compare credential-schema required flags (see stored-row owner skill below).
- Empty/failing models list: `models_endpoint:false` compat flag, missing base-URL
  default with none stored, or a stubbed row (fails by design).
- Validation verdict vs live behavior mismatch: stale `settings/provider-validation`
  entry; revalidate with `providers_validate` `force:true` (re-hashes whole config).
- Secret in a reply/log: `strip_secret_config_keys` bypassed on a projection path in
  `crates/anima-core/src/providers.rs`; `ProviderInfo` is secret-free by type.

## Boundaries

Accounts/instances: `airi-provider-store-instances`. Settings forms: `airi-provider-ui-pages`.
Chat dispatch/tool loops: `airi-llm-dispatch-gateway`. On-device engines: `airi-local-inference-engines`.

## Verify

**Red→Green TDD:** any catalog/dispatch bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-llm --lib registry_` red → minimal fix → same green), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) (Dart ratchet `scripts/check-diff-coverage.py` / `.github/coverage-floor.json` applies to any Dart side).

From repo root: `cargo test -p anima-llm --lib registry_`
Expected: `registry_has_exactly_45_unique_providers` and `registry_manifest_ids_present`
(`crates/anima-llm/src/lib.rs`) pass. Wire/validation changes:
`cargo test -p anima-channel --test golden_fixtures provider_validation_state_fixture_is_secret_free`
(secret-free `crates/anima-channel/fixtures/golden/provider.validation.state.json`).
