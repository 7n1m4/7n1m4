---
name: anima-provider-system
description: >-
  Trace the whole provider stack: OpenAI-compatible chat, speech and transcription routes, local engines, credential schemas and unavailable adapters from the Rune provider catalog to client construction; profile-local accounts, write-only credentials, validation fingerprints and exact active selection through typed Rust runtime methods; and the Rune provider page with account list and editor, masked credentials, explicit model discovery, selection, validation feedback and local-engine controls. Distinguish protocol support from saved account identity; Rune views consume sanitized projections and never own storage.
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
  not limited to the OpenAI protocol. See [engine readiness](../anima-local-inference-engines/SKILL.md).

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
and active selection belong to [`anima-provider-system`](../anima-provider-system/SKILL.md), not this catalog.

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
and [`anima-llm-dispatch-tools`](../anima-llm-dispatch-tools/SKILL.md).

## Focused checks

```text
cargo test --locked -p anima-runtime --test provider_tools
cargo test --locked -p anima-runtime --test providers-legacy
```

Check the affected adapter's request path, response decoding and rejection of
unsupported selections before any network call. A catalog count, historical
manifest or UI snapshot does not prove a working provider.

## Merged from anima-provider-store-instances

## Provider accounts and selection

`crates/anima-runtime/src/providers.rs` is the native account boundary.
`ProviderEdit` is an input-only draft: `api_key` is write-only and deliberately
not cloneable/printable, while `None`, blank input and `********` preserve the
stored credential. `RuntimeHandle::save_provider` writes one exact
`(id, instance_id)` row, preserves unmentioned options and only rotates a key
when a nonmasked value is explicitly submitted. `provider_listing` returns
sanitized `ProviderInfo` rows (including disabled accounts) and `blocked_families`
from one snapshot. `providers` returns only the rows. A picker resolving bare
families needs the full listing: filtering out a primary must not promote a
visible default or expose an identity known only from excluded rows.

Identity is precise:

- `family_id` rejects blank or colon-containing family ids;
- the default row has an empty `instance_id` in storage. In a saved selector,
  `family:*` pins that row, `family:instance` pins a named row and `family:` is
  invalid. `selected_account` rejects noncanonical suffixes rather than
  normalizing them into another account;
- a bare saved family resolves to the primary, or the default if there is no
  primary. Resolve the raw row **before** testing support, modality and enabled
  state. An ineligible primary makes the bare selection unavailable;
- the picker sends an exact selector to `select_provider_if_current` with the
  reviewed revision. That operation treats even a bare input as the default,
  unlike a stored family lookup. Explicit selection mirrors
  `activeProvider`/`activeModel` to chat and consciousness, clears a stale
  custom model override and preserves unrelated settings. A custom account's
  identity is distinct from its protocol adapter;
- `selection` refuses disabled, missing or stale exact rows. It never borrows a
  sibling's credentials/client or silently falls back to the first enabled row;
- separate persisted identity from [adapter support](../anima-provider-system/SKILL.md).
  Keep retired accounts, opaque options and saved selectors intact on reads and
  unrelated edits. An old URL, key or validation result does not turn a retired
  adapter into a custom OpenAI-compatible account. Require explicit reselection
  before sending text, images or audio elsewhere;
- deleting a selected primary pins affected chat, speech, voice profile base
  and hearing choices in the same transaction. Never promote a sibling. Deleting
  the unrelated default must not pin a bare family away from its named primary.

### Validation and discovery

`ProviderTools` in `crates/anima-runtime/src/provider_tools.rs` owns explicit
model discovery, validation and lifecycle observations. `provider_validation`
reads only credential presence plus a matching `ProviderValidationState`.
`config_hash` is the canonical `sha256-v1` whole-config fingerprint; a changed
model, endpoint, option or credential invalidates the cached result. Probe and
bypass APIs return typed `ValidationResult`/`ValidationFailure` without
third-party text. Discovery addresses one enabled exact account, uses a bounded
request, checks the row did not change in flight, and rejects model ids/owners
that contain stored or URL-derived secrets. Never treat validation bypass
as a substitute for required credentials. A late result from another instance
cannot overwrite this account’s validation.

In guided setup, `onboarding/guidance.rs` checks a saved account only on an
explicit request. Recheck the enabled account and current selection when
admitting the probe. A skipped check is not successful verification. Changing
the selection or leaving the step invalidates the result.

A save is not a validation and does not implicitly call discovery. The Rune
provider page's `Find models`, `Validate saved account`, and bypass controls are
separate explicit actions. This is intentional for the local app even though
legacy Flutter `providers_screen.dart::_save` called `providersModels` after a
save; that post-save resolution difference remains an explicit migration gap,
not a reason to add hidden network I/O to `save_provider`.

### View boundary and failure handling

`apps/anima/src/providers.rs` owns drafts, load/model/validation generations and
human-readable safe messages. It calls only typed runtime methods; `Editor::take_key`
clears submitted text before the asynchronous save returns. Never put a DB
handle, raw `Value` config, credential, endpoint diagnostic, provider error or
validation secret in Rune state/accessibility output. `ProviderAccount`,
`ProviderInfo`, model lists and validation replies are public projections.

The old daemon verbs and Flutter engine (`providers.save/list/delete`,
`providers.validate`, `providers_engine.dart`) are comparison/retirement
references only. Do not add a local RPC, wire DTO, IPC fallback or duplicate
account store. Follow [`../../../AGENTS.md`](../../../AGENTS.md),
[`anima-provider-system`](../anima-provider-system/SKILL.md), and
[`anima-provider-system`](../anima-provider-system/SKILL.md).

### Focused checks

```text
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test providers-legacy-b
cargo test --locked -p anima-app --features ui-test --test providers
```

Use tests that prove exact-instance routing, masked-edit preservation,
whole-config validation invalidation, deletion without promotion, and secret-free
projections; do not assert credentials by rendering or logging them.


## Merged from anima-provider-ui-pages

## Rune provider accounts and models

The native page is `apps/anima/src/providers.rs`; it owns transient drafts,
selection state, operation fencing and human-oriented feedback. It does not own
credentials, SQLite, provider clients, model resolution policy or an RPC codec.
Runtime behavior lives in `crates/anima-runtime/src/providers.rs` and
`crates/anima-runtime/src/provider_tools.rs`.

### Surface map

- `Providers` stores public `ProviderInfo` rows, active chat settings, pending
  editor state, operation/load generations, and the explicit model picker.
- `Editor::new` creates a named instance with a UUID; `Editor::from_row` uses
  the exact saved instance. `take_key` replaces the secure editor, moves the
  new value into the write-only edit and zeroizes discarded blank/masked input.
- `refresh` → `dispatch_load` reads `runtime.provider_listing()` plus chat
  settings and favorites. `finish_load` installs `accounts` and `blocked_families`
  together from the accepted listing. A selection-only reload retains that pair.
  Reject stale responses and preserve an unsaved choice.
- `find_selection` must not promote a visible default when a hidden primary
  blocks a bare family, including for favorites. A deliberate picker choice
  uses `family:*` for the default or `family:instance` for a named account.
  `family:` is invalid. `chat_account` also requires `enabled` and `chat_eligible`.
- `new_account`, `definitions` and `load_definitions` show only supported chat
  definitions that the current single-key editor can represent. The curated
  `catalog` is separate display metadata, loaded on demand.
- `prepare_save` trims id/label/model/URL, rejects malformed identity and blank
  new labels, takes the write-only key, and prevents double submission.
  A retired provider ID clears the key before another provider can inherit it.
  `save_provider_if_current` checks the reviewed revision. `finish_save`
  preserves a failed draft but never restores the submitted key.
  An unchanged public URL must become `ProviderEdit.base_url = None`; sending
  the redacted URL back would erase private endpoint parameters on a rename.
- `choose`, `begin_models` and `finish_models` fence model discovery by exact
  account and generation. An empty result clears old choices; a failure retains
  the user's saved or typed model and displays a safe error.
- `select` sends the exact account, nonblank model and reviewed revision to
  `select_provider_if_current`. Only success changes the saved selection.
  After confirmation, `delete_provider_if_current` removes one reviewed instance.
- `stage_favorite` fills the picker without saving or contacting the provider.
  A family favorite follows the saved primary; a named favorite must not hop
  to a sibling. Confirm the exact account and model before Use for chat.
  `save_favorite` rejects missing accounts and wildcard models. `change_favorite`
  uses `update_favorites_checked` to edit the latest record, preserving its
  id, options and existing search preference. Removal must still match the
  confirmed record before adding both `provider::model` and `provider:model` tombstones;
  re-adding clears both. An unreadable favorites section must not hide accounts.
- `advanced`, `load_validation`, `validate`, `bypass`, `load_details` and
  `engine_action` use the last saved row, never unsaved fields. The UI
  distinguishes stored-key presence, cached/failed/bypassed validation and
  unsupported/remote/unloaded/prepared local engines.
- Use Local Inference to revisit optional model downloads. The account action
  still applies to the saved engine. A verified file, a selected model and a
  prepared client are three different observations.

### Pitfalls

A key is never prefilled from a list or account reply. Keep `TextEdit::secure`,
clear it before dispatch, and never echo a raw provider error, URL, key or model
payload in an accessibility node. A provider save is network-free: model
lookup is the explicit `Find models` action. The legacy Flutter post-save
`providersModels(savedId)` probe is a known behavior difference, not permission
to restore implicit network access. Keep the saved row and let the user run
explicit discovery or validation.

If a saved provider is retired, distinguish that record from choices available
under **Add account**. A favorite or catalog entry cannot restore an adapter.
Direct the user to a supported account and model for the affected task, not to
rename the old account or copy its key to another service. Chat, speech and
transcription selections are independent.

Do not auto-select a missing/disabled account, refresh a stale model list onto a
new account, or turn a capability flag into an authorization decision. The
legacy `apps/flutter/lib/features/providers/providers_screen.dart` and
`providers_engine.dart` are historical comparison surfaces only; do not add a
Flutter fallback, daemon client, wire command or duplicate credential store.

Follow [`../../../AGENTS.md`](../../../AGENTS.md),
[`anima-provider-system`](../anima-provider-system/SKILL.md), and
[`anima-provider-system`](../anima-provider-system/SKILL.md).

### Focused checks

```text
cargo test --locked -p anima-app --features ui-test --test providers
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test provider_tools
```

The app target exercises the real Rune tree with temporary profiles and
injected providers. It covers masked input, account edit/delete, favorites,
model discovery and safe validation feedback. Live E2E remains
manual on the user's Wayland compositor; do not automate that session.

