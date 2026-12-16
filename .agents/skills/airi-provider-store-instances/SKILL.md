---
name: airi-provider-store-instances
description: >-
  Manage/debug provider accounts and instance persistence: StoredProvider rows,
  providers.save/list/delete/get_instance, secret stripping on list replies,
  validation cache, primary selection. Backend definitions use
  airi-provider-core-registry; settings forms use airi-provider-ui-pages.
---

# Provider store instances

The Rust daemon (`anima-daemon`) owns provider accounts and persistence; Flutter is a thin client over the gateway verbs below.

## Owned surfaces

- `crates/anima-store/src/lib.rs` — `StoredProvider` (`id`, `kind`, JSON `config`, `enabled`, `updated_at`, `instance_id`, `label`, `is_primary`) and `ProviderRepo::{list,get,upsert,upsert_instance,get_instance,set_primary,delete}` over the SQLite `providers` table.
- `crates/anima-daemon/src/gateway.rs` — ungated reads `providers.list`, `providers.get_instance`, `providers.voices`, `providers.capabilities`; gated writes `providers.save`, `providers.delete`, `providers.validate`, `providers.load_model`, `providers.dispose_instance` (`require_actions`: `allowActions`, plus `allowRemoteActions` beyond loopback, fail-closed per call).
- `crates/anima-daemon/src/core.rs` — `CoreService::{providers_list,providers_save,providers_delete,providers_get_instance,providers_validate}` and the shared `redacted_config` funnel.
- `crates/anima-core/src/providers.rs` — `resolve_provider_selection`, `clean_instance_infix` (kept live; see below), `merge_config_preserving_secrets`/`merge_config_rotating_secrets`, `strip_secret_config_keys`, `is_secret_config_key`.
- `crates/anima-daemon/src/provider_validation.rs` — validation cache in the raw `settings/provider-validation` blob (`SETTINGS_KEY`): `config_hash` (sha256-v1 over the whole config), `cached_is_configured`, `record_validation` via `SettingsRepo::set_if_unchanged` CAS. Secret-free `ProviderValidationState` only.
- `apps/flutter/lib/features/providers/providers_engine.dart` — `ProvidersEngineClient` wrappers (`callOk`) and secret-free reply types `ProviderInstance`, `ProviderValidation`, `ProviderCapabilities`, `ProviderRegistryEntry`. This is the live Dart instance surface; the former `apps/flutter/lib/speech/provider_instance.dart` pure mirror retired in w7378 D2.

Backend/provider-type definitions, SDK clients and model discovery: see `airi-provider-core-registry`. Settings forms, pickers and validation UX: see `airi-provider-ui-pages`.

## Three different "default instance" notions — do not conflate

1. **Stored empty `instance_id` (`""`)** — the legacy/default row in SQLite. `providers_save` defaults a missing `instanceId` to `""`; `providers_get_instance` on a legacy row projects `instance_id: ""` back.
2. **Selected primary row (`is_primary = 1`)** — a flag on whichever row was last marked via `ProviderRepo::set_primary(id, instance_id)` (demotes all siblings first) or `providers.save` with `setPrimary: true`. It need not be the `""` row.
3. **Normalized helper key (`<providerId>:*`)** — `PRIMARY_INSTANCE_INFIX = "*"` produced by Rust `clean_instance_infix` (kept live: daemon `providers.validate` path via `anima-daemon/src/core.rs`; the former storage-key helper and Dart mirror `cleanInfix`/`toStorageKey` retired). It is a key spelling, not a stored value: daemon `lookup_instance` in `crates/anima-daemon/src/core.rs` maps a requested `"*"` onto the stored `""` row, and `split_instance_key` peels repeated prefixes (`openai:openai:prod` → `openai` + `prod`).

## Invariants and symptoms

- Instance identity is `(id, instance_id)` as stored; use the exact stored spelling when calling `ProviderRepo::get_instance`. Symptom: lookup by `:*` misses a named row — `*` only aliases the `""` row.
- **Promotion does not happen.** Daemon `providers_delete` deletes the addressed row (present-but-empty `instanceId` → the `""` row; absent → whole provider family via `ProviderRepo::delete`) and does **not** promote a successor: deleting the `is_primary` row leaves no primary until `setPrimary`/`set_primary` runs. (The retired Dart mirror's `removeInstance` promotion went with `provider_instance.dart`.)
- `providers.list` **and** `providers.get_instance` are both secret-free: every config echo passes `redacted_config` → `strip_secret_config_keys`. Never treat either reply as a way to inspect, confirm, or debug a stored credential value; check presence only via the `providers.validate` verdict. Symptom: API key in a reply or log = projection bypass; fix in `crates/anima-daemon/src/core.rs`, not in Flutter.
- Secret rotation is explicit: a normal patch preserves stored credentials (`merge_config_preserving_secrets`); only literal `rotateSecrets: true` lets the new value through (`merge_config_rotating_secrets`, also rejects non-boolean flags). Symptom: edited key silently reverts, or a blank field wipes a working key.
- Legacy snake_case credentials (`api_key`, `base_url`) are serde aliases on `ProviderConfig` (`crates/anima-llm/src/registry.rs`: `apiKey`/`baseUrl` aliases); merge keeps the stored spelling via `merge_config_preserving_secrets` matching on normalized key names. The former legacy-migration helpers retired; there is no canonical-key migration pass.
- Validation cache hits require the whole-config digest to match; any config change (credentials included) invalidates. Symptom: stale "configured" after editing key/URL — check `config_hash`/`cached_is_configured` in `crates/anima-daemon/src/provider_validation.rs`, not the UI.
- Active selection: a non-empty active id must name an enabled stored row and beats the env override; a stale selection resolves to `None`. Symptom: send silently routes elsewhere — check `resolve_provider_selection` callers in `crates/anima-core/src/providers.rs`.
- Gated verbs failing closed (`allowActions` unset) is expected behavior, not a store bug. Present a sanitized message to the user; never surface the raw gateway error text (it may embed request detail) in UI, logs, or replies.

## Troubleshooting

1. Instance missing after save: check the `providers.save` reply `id` (`{ok, id}` only), then verify the stored row via `ProviderRepo::get_instance(id, instance_id)` with the exact stored `instance_id` in `crates/anima-store/src/lib.rs`; confirm infix normalization at the call site.
2. Key not applied: verify rotation semantics above — without `rotateSecrets: true` the stored credential wins over every incoming spelling.
3. List/get_instance shows missing credential fields for a configured provider: expected redaction on both verbs. Confirm configuration through `providers.validate`'s verdict; never widen the projection to debug secrets.
4. Validation stuck: inspect the `settings/provider-validation` blob and force revalidation rather than clearing stored credentials.
5. No primary after a delete: expected on the daemon (no promotion). Re-mark via `providers.save` `setPrimary: true` or `ProviderRepo::set_primary`.
6. Flutter instance replies disagree with daemon: fix the Rust side in `crates/anima-core/src/providers.rs` / `crates/anima-daemon/src/core.rs` first, then the typed reply in `providers_engine.dart`. There is no Dart row-helper mirror left to sync.

## Verification

**Red→Green TDD:** any store/selection bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-daemon --locked providers_save_` red → minimal fix → same green; Dart anchor `apps/flutter/test/tdd/w209_providers_engine_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- From repo root: `cargo test -p anima-daemon --locked providers_get_instance_splits_composite_and_redacts_secrets` — expect composite `providerId:instanceId` splitting (repeated prefixes peeled), secret-redacted config in the reply, and unknown ids rejected with a remedy message.
- From repo root: `cargo test -p anima-daemon --locked providers_save_` — expect all `providers_save_*` tests pass: patch preserves extras and the managed credential, explicit `rotateSecrets: true` replaces it, and a non-boolean rotation flag is rejected.
- From `apps/flutter`: `flutter test test/providers_engine_test.dart test/provider_selection_test.dart` — expect engine wrappers and selection precedence pass. (The former `provider_instance_test.dart` retired with `provider_instance.dart`.)
