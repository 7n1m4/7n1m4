---
name: airi-provider-core-registry
description: >-
  Define and inspect the in-process provider catalog, credential schemas,
  adapter capabilities, and client construction used by the Rune runtime;
  saved accounts and UI state are separate typed surfaces.
---

# Provider definitions and adapters

Start with `apps/anima/src/providers.rs::editable_definition` and
`crates/anima-runtime/src/provider_tools.rs::definition_view` when a provider is
missing from the Rune picker. Compiled definitions are not account rows or
health results. The underlying chat catalog is `crates/anima-llm/src/registry.rs`:
`ProviderDef`, `ProviderRegistry`, `ProviderConfig`, `CredentialSchema`,
`CredentialField`, `LlmProviderKind`, and `CompatFlags` live there. Client
construction is `crates/anima-llm/src/lib.rs::build_client`, which dispatches
OpenAI-compatible/local-server rows to the OpenAI-compatible client and uses
dedicated Anthropic/Gemini clients. A row with `compat.chat == false` must remain
an honest `UnsupportedChatClient`; never make a nonimplemented backend look
usable by adding an id-specific HTTP branch.

The Rune-facing projection and capability decisions are in
`crates/anima-runtime/src/provider_tools.rs`:

- `RuntimeHandle::provider_definitions` projects chat, TTS and transcription
  definitions without reading accounts or probing a network;
- `definition`, `definition_for_row`, `capabilities` and `definition_view`
  translate registry rows into `ProviderDefinition` and `ProviderCapabilities`;
- `Availability::Supported`, `FeatureDisabled` and `Unavailable` describe build
  capability, not remote connectivity or credential validity;
- `ProviderCapabilities::tools` reports what an adapter can implement. It does
  not grant a model permission to call a tool;
- `ProviderCatalog` is the bundled `free-ai-catalog-baseline.json` display
  document. It is decoded on explicit request and is not a live provider probe;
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
- Local rows such as `llama-cpp-local` need their real in-process engine path;
  the generic `build_client` stub must remain an honest unsupported boundary.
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

When editing a registry definition, the canonical adapter checks remain in the
existing `crates/anima-llm` test targets; keep their exact provider-count and
manifest-id assertions rather than replacing them with a UI snapshot.
