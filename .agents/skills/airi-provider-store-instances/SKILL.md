---
name: airi-provider-store-instances
description: >-
  Manage profile-local provider accounts, write-only credentials, validation
  fingerprints and exact active selection through typed Rust runtime methods;
  Rune views consume sanitized projections and never own storage.
---

# Provider accounts and selection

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
- separate persisted identity from [adapter support](../airi-provider-core-registry/SKILL.md).
  Keep retired accounts, opaque options and saved selectors intact on reads and
  unrelated edits. An old URL, key or validation result does not turn a retired
  adapter into a custom OpenAI-compatible account. Require explicit reselection
  before sending text, images or audio elsewhere;
- deleting a selected primary pins affected chat, speech, voice profile base
  and hearing choices in the same transaction. Never promote a sibling. Deleting
  the unrelated default must not pin a bare family away from its named primary.

## Validation and discovery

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

## View boundary and failure handling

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
[`airi-provider-core-registry`](../airi-provider-core-registry/SKILL.md), and
[`airi-provider-ui-pages`](../airi-provider-ui-pages/SKILL.md).

## Focused checks

```text
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test providers-legacy-b
cargo test --locked -p anima-app --features ui-test --test providers
```

Use tests that prove exact-instance routing, masked-edit preservation,
whole-config validation invalidation, deletion without promotion, and secret-free
projections; do not assert credentials by rendering or logging them.
