---
name: airi-provider-ui-pages
description: >-
  Build and debug the Rune provider page: account list/editor, masked
  credentials, explicit model discovery, selection, validation feedback, and
  local-engine controls over typed runtime actions.
---

# Rune provider accounts and models

The native page is `apps/anima/src/providers.rs`; it owns transient drafts,
selection state, operation fencing and human-oriented feedback. It does not own
credentials, SQLite, provider clients, model resolution policy or an RPC codec.
Runtime behavior lives in `crates/anima-runtime/src/providers.rs` and
`crates/anima-runtime/src/provider_tools.rs`.

## Surface map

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

## Pitfalls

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
[`airi-provider-store-instances`](../airi-provider-store-instances/SKILL.md), and
[`airi-provider-core-registry`](../airi-provider-core-registry/SKILL.md).

## Focused checks

```text
cargo test --locked -p anima-app --features ui-test --test providers
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test provider_tools
```

The app target exercises the real Rune tree with temporary profiles and
injected providers. It covers masked input, account edit/delete, favorites,
model discovery and safe validation feedback. Live E2E remains
manual on the user's Wayland compositor; do not automate that session.
