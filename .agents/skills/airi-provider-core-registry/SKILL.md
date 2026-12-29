---
name: airi-provider-core-registry
description: >-
  Trace OpenAI-compatible chat, speech and transcription routes, local engines,
  credential schemas and unavailable adapters from the Rune provider catalog to
  client construction. Distinguish protocol support from saved account identity.
---

# Provider definitions and adapters

Start with `apps/anima/src/providers.rs::editable_definition` and
`crates/anima-runtime/src/provider_tools.rs::definition_view` when a provider is
missing from the Rune picker. Compiled definitions are not account rows or
health results. The underlying chat catalog is `crates/anima-llm/src/registry.rs`:
`ProviderDef`, `ProviderRegistry`, `ProviderConfig`, `CredentialSchema`,
`CredentialField`, `LlmProviderKind`, and `CompatFlags` live there. Client
construction is `crates/anima-llm/src/lib.rs::build_client`. Trace the actual
request and response for each operation, not the vendor name or model prefix:

- **Chat:** `OpenAiCompatible` rows and compatible local servers such as Ollama
  and LM Studio share a client. Keep a namespaced model ID intact on an
  explicitly configured compatible endpoint. A model prefix neither selects a
  different provider nor restores a retired adapter. Reject an unsupported
  family rather than guessing a generic endpoint.
- **Speech:** follow `crates/anima-runtime/src/engines.rs` into `anima-speech`.
  Besides `/audio/speech`, `client_openrouter.rs` uses Chat Completions audio
  deltas for synthesis. That is not a microphone session. MiMo speech and
  proprietary remote adapters, including proxy wrappers, are retired.
- **Transcription:** `anima-stt` handles whole utterances through the compatible
  `/audio/transcriptions` API or local Whisper. A chat account alone does not
  establish audio support.
- **Local engines and services:** check the actual local implementation,
  configured endpoint or model files and build features. Local inference is
  not limited to the OpenAI protocol. See [engine readiness](../airi-local-inference-engines/SKILL.md).

The Rune-facing projection and capability decisions are in
`crates/anima-runtime/src/provider_tools.rs`:

- `RuntimeHandle::provider_definitions` projects chat, TTS and transcription
  definitions without reading accounts or probing a network;
- `definition_for_identity` checks both ID and stored kind before resolving
  an adapter. Retired IDs cannot become custom endpoints. Reserved on-device
  preferences without an adapter report unavailable and `definition_view`
  omits them from new account choices;
- `chat_eligible` checks adapter capability, not whether the account is enabled.
  Resolve the exact account first, then require both before chat dispatch;
- `Availability::Supported`, `FeatureDisabled` and `Unavailable` describe build
  capability, not remote connectivity or credential validity;
- `ProviderCapabilities::tools` reports what an adapter can implement. It does
  not grant a model permission to call a tool;
- `ProviderCatalog` supplies curated display metadata on explicit request.
  An entry neither registers an adapter nor probes a provider;
- `provider_capabilities` may inspect a known family or a saved custom row;
  `provider_models` is the separate explicit discovery operation for one exact,
  enabled account.

`crates/anima-runtime/src/providers.rs::provider_kind` maps registry kinds when
a new account is saved. Account identity, secret rotation, redacted projections
and active selection belong to [`airi-provider-store-instances`](../airi-provider-store-instances/SKILL.md), not this catalog.

## Registry rules

- Add a normal OpenAI-compatible service as a `ProviderDef` row with its
  credential schema and `CompatFlags`; do not duplicate client code for an
  endpoint that speaks the existing wire format.
- Keep aliases (`alias_of`) behavior-free. Stored alias spelling remains the
  account identity; `provider_tools::speech_id` may normalize known speech
  aliases only for capability/voice lookup and must not rewrite stored rows.
- Required credential fields are metadata only. Field values never cross
  `ProviderDefinition`, `ProviderCapabilities`, `ProviderAccount`, model lists,
  errors or logs. `ProviderConfig.extra_json` retains provider-specific options
  at the storage/adapter boundary.
- Vision and tool support are model/adapter capabilities, not authority. Do not
  add provider-level flags that imply a model can execute local actions.
- `llama-cpp-local` uses its in-process engine path. A missing engine must
  report unavailability, not dispatch to a remote service.
- Validation and discovery are explicit actions. Catalog/definition reads never
  construct clients or make network calls; saving an account does not silently
  validate credentials or discover models.

`crates/anima-core/src/providers.rs` still supplies shared credential and
instance helpers. Its environment-first resolver is not the native selection
path. Compare `crates/anima-daemon/src/provider_validation.rs` only for
historical hash compatibility. Do not recreate daemon,
wire, IPC or Flutter registry layers. Follow [`../../../AGENTS.md`](../../../AGENTS.md)
and [`airi-llm-dispatch-gateway`](../airi-llm-dispatch-gateway/SKILL.md).

## Focused checks

```text
cargo test --locked -p anima-runtime --test provider_tools
cargo test --locked -p anima-runtime --test providers-legacy
```

Check the affected adapter's request path, response decoding and rejection of
unsupported selections before any network call. A catalog count, historical
manifest or UI snapshot does not prove a working provider.
