---
name: airi-provider-ui-pages
description: >-
  Build/debug Flutter provider settings UI: provider list and forms, write-only
  API-key entry, model picker, validation feedback, voice/catalog panels.
  Backend definitions use airi-provider-core-registry; account persistence uses
  airi-provider-store-instances.
---

# AIRI Provider UI Pages (Flutter)

## Ownership

- This skill owns Flutter presentation only: rendering daemon replies, collecting form input, surfacing sanitized errors/status, and calling typed `DaemonClient` wrappers.
- Provider definitions, catalog/registry merging, validation, and lifecycle execution belong to `airi-provider-core-registry`.
- Instance persistence, credential storage/rotation, and primary/active selection state belong to `airi-provider-store-instances`.
- Do not add local persistence, credential storage, or daemon policy to widgets. Settings sections are read/written through the daemon.

## Surfaces

- `apps/flutter/lib/features/providers/providers_screen.dart` — `ProvidersScreen`: provider list (`_ProviderRow`), add/edit form, picker/active-model browser, favorites, and engine panels (instance, validation, capabilities, voices/designs, lifecycle, catalog). Composite key is `provider:instance` via `_rowKey`.
- `apps/flutter/lib/features/providers/providers_engine.dart` — `ProvidersEngineClient` extension on `DaemonClient`: `providersGetInstance`, `providersValidate`, `providersVoices`, `providersCapabilities`, `providersVoiceDesignsList/Save/Delete`, `providersLoadModel`, `providersDisposeInstance`, `providersCatalog`, `providersRegistry`; typed replies `ProviderInstance`, `ProviderValidation`, `ProviderVoice`, `ProviderCapabilities`, `VoiceDesign`, `ProviderLifecycle`, `ProviderCatalog`, `ProviderRegistry`, `ProviderRegistryEntry`, `ProviderCredentialField`.
- `apps/flutter/lib/features/settings/audio_llm_settings_screen.dart` — `AudioLlmSettingsScreen`: audio-device, local-LLM, and consciousness provider/model fields via `settingsGet`/`settingsSet`.
- `apps/flutter/lib/features/settings/settings_screen.dart` — settings entry that routes to the screens above.
- Speech-side instance projection: the former `apps/flutter/lib/speech/provider_instance.dart` retired in w7378 D2; speech UI consumes the daemon `providers.*` replies via `providers_engine.dart` above. Keep in step with instance handling in [store instances](../airi-provider-store-instances/SKILL.md).

## Invariants / pitfalls

- Secrets: `_apiKey` in `providers_screen.dart` is write-only — never prefill from a list/get reply, never render echoed config. `_isSecretShapedKey`/`_redactedConfigKeys` filter list config, `_sanitizeDaemonText` strips `sk-`/`ghp_`/bearer tokens and bounds daemon text to 280 chars before display.
- Save: `_save()` requires non-empty id and kind before any RPC; sends `apiKey` plus `rotateSecrets: true` only when the field is non-empty, then calls `providersModels(savedId)` — an unresolvable model is an error, not optimistic success — and clears `_apiKey` on success.
- Toggle: `_setEnabled()` sends only `id`/`kind`/`enabled`; it must never send an empty key or `rotateSecrets`, or it would rotate/blank the stored credential.
- Mutations go through `_mutate()` (busy-debounce drops a second in-flight save) and refresh via `_load()`; errors use `userSafeConnectionError` with the `providers.*:` context, never raw exception text.
- Async races: `_load()` uses `_listGeneration` and model loading uses `_modelsGeneration` (`_loadActiveModels`, `_resetModelRequest`); a stale reply after provider change, reload, or unmount must not overwrite newer state. Check `mounted` plus generation before `setState`.
- Registry/catalog are fetched on demand (picker/expand), not on boot; absent per-category fields stay null/empty — do not fabricate defaults. `_selectedCredentialsHint` shows required credential labels from `ProviderRegistryEntry.credentials` above the existing single-key form.
- Active selection: `_saveActiveSelection()` writes `settingsSet('chat-provider', {activeProvider, activeModel})` and stamps the active card via `_writeActiveCardConsciousness`; favorites are saved only via the explicit favorites action, never silently on selection save.
- `AudioLlmSettingsScreen` loads each section with `settingsGet`, keeps drafts in `_drafts`, and disposes every `TextEditingController` in `dispose()`; mirror that discipline in new form sections.

## Symptoms → first check

- Key visible in a tile/reply → secret filter or a new field bypassing `_ProviderRow`/`_redactedConfigKeys`; assert in `apps/flutter/test/providers_screen_test.dart`.
- Toggle wipes/rotates a key → `_setEnabled` payload gained `apiKey`/`rotateSecrets`.
- Stale models after switching provider → `_modelsGeneration` guard dropped in `_loadActiveModels`.
- Double-write on double-tap Save → `_mutate` busy guard bypassed.
- Picker empty/wrong kinds → `providersRegistry()` filtering in `providers_screen.dart`; speech/transcription rows must be filtered out of the chat picker.
- Card consciousness not stamped after selection save → `_writeActiveCardConsciousness` call/await removed from `_saveActiveSelection`.

## Verification

**Red→Green TDD:** any provider-UI bug fix or behavior change starts with the smallest failing scoped widget test (`flutter test test/providers_screen_test.dart` red → minimal fix → same green; TDD anchor `apps/flutter/test/tdd/w285_providers_screen_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter`: `flutter test test/providers_screen_test.dart test/providers_engine_test.dart test/providers_models_ui_test.dart test/provider_selection_test.dart` — expect all tests pass; widget tests assert save/delete RPC payloads, required-field validation before any call, secret-free rendering, and sanitized error display. Add `test/providers_models_golden_execution_test.dart` when changing the Models button flow.
