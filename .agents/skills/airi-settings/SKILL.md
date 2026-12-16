---
name: airi-settings
description: >-
  Trace/debug daemon settings sections, settings.get/settings.set partial merges, changed events, secret projections, and Flutter settings catalog/search. Wire verbs use airi-daemon-rpc; persistence uses airi-data-persistence; captions values use airi-caption-subsystem.
---

# AIRI Settings

Rust daemon owns persisted settings; Flutter is the sole renderer and must not invent persisted section shapes.

## Daemon side

- Sections: `crates/anima-core/src/settings.rs` — `SettingsSection::KEY` (`settings/chat`, `settings/captions`, `settings/control-strip`, …), `SettingsStore` over `anima_store::SettingsRepo`, one camelCase JSON blob per section; save emits `CoreEvent::SettingsChanged {key}`.
- Verbs in `crates/anima-daemon/src/gateway.rs`: gated `settings.set` (always runs `normalize_settings_shape` before `settings_set`); `settings.get` gated only when `settings_section_requires_actions(section)`, and normalization applies only on the generic path — the secret-section handlers return earlier (see projections below).
- Reply types differ (`crates/anima-channel/src/wire.rs`): `SettingsGetReply {section, settings: String}` — settings is a JSON *string*, not an object — vs `SettingsSetReply {ok: bool}` only. A set reply carries no section/values; confirm by re-reading.
- Partial merge in `CoreService::settings_set` (`crates/anima-daemon/src/core.rs`): partial sections merge into the stored blob without clobbering siblings — pinned by `settings_set_merges_partial_section_without_clobbering_other_keys` (captions) and `settings_control_strip_favorites_round_trip`.
- The shared trace fixture shows a one-field top-level PATCH. A nested-object patch merges recursively for `onboarding` via `deep_merge` in `merged_section` (`crates/anima-daemon/src/core.rs`); each section's save path decides its own merge depth, so verify by test before relying on partial nested objects elsewhere. (Captions head-tether offsets separately rely on per-field serde defaults: `{x:12}` keeps `y`.)
- Unknown keys are asymmetric: incoming undeclared wire keys are dropped, never persisted (`settings_set_keeps_unknown_wire_keys_out_of_the_stored_section`), but undeclared keys already stored survive a typed round-trip (`settings_set_preserves_stored_unknown_keys_but_drops_incoming_unknown_keys` — seeded `activeSessionId`/`legacyFlag` in `settings/chat` stay).
- `chat-provider` ↔ `consciousness` selection mirrors atomically (`save_mirrored`/`save_pair`); other sections use the normal save path. Omitted opaque-`Value` fields arrive as `{}` (never persisted `null`).
- `settings.changed` (`SettingsChangedData {section, seq, ts_ms}`) carries no values; it is only a signal that the section changed, and the current state must be obtained by re-calling `settings.get`.

## Secret projections (never raw blobs on `settings.get`)

- Gateway intercepts three secret sections and returns early — before `normalize_settings_shape` and before generic `core.settings_get` — through data-layer views: `mcp` → masked `mcp_config_get` (env/headers/token); `discord` → `DiscordSettingsView` token-free with `hasToken` only (`MT...` tokens evade the redactor); `twitter` → `TwitterSettingsView` (write-only credentials).
- In core, `settings_projection(section)` is table-driven: `Masked(view)`, `Public`, or fail-closed `unknown settings section`.

## Flutter surface

- `apps/flutter/lib/features/settings/settings_catalog.dart`: `CatalogNodeItem`, `SettingsTopologyNode`, `settingsCatalogTopology`, `resolveSettingsPath` — curated root→area→category/page tree; ordering is test-pinned, don't reorder casually; node keywords feed search.
- `apps/flutter/lib/features/settings/settings_screen.dart`: the state methods `_loadSections` / `_save` (no class prefix needed) do one `settings.get` per section with per-section error boundaries (failing section stays unsaved, siblings unaffected), skip dirty/saving drafts on reload, and normalize only absent fields (`normalizeCaptions`/`normalizeUserProfile`/`normalizeChat`); `_save` validates the draft before `settingsSet` so malformed persisted values fail closed. `_openCatalogNode` routes catalog ids to screens.
- `apps/flutter/lib/features/settings/settings_search.dart`: `SettingsSearchIndex.build(topology, providers, cards)`; dedupe by `route` (route-less → `id`); tier ranking (title, id/route, keyword, rest); cap 12; blank query offers first 8. `_matches` checks only title/category/description/keywords — id/route terms rank but never match. Its `_loadCards` in `settings_screen.dart` drains all `cards.list` pages via `cardsListPage(limit: 200, cursor: nextCursor)` with the bounded loop (`truncated && nextCursor != null && items.isNotEmpty`), a single `setState` with a `mounted` check per page, and fail-soft on any page failure (empties the search card list only — providers/runtime untouched, no partial index), so settings search covers the full library.

## Verification

**Red→Green TDD:** any settings bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-channel --locked --test interaction_settings_trace` red → minimal fix → same green; Dart anchors `apps/flutter/test/tdd/w278_settings_catalog_tdd_test.dart`, `apps/flutter/test/tdd/w279_settings_screen_tdd_test.dart`, `apps/flutter/test/tdd/w280_settings_search_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

Three golden checks for wire changes (`AGENTS.md:93-96`; Cargo from repo root, Flutter from `apps/flutter` — the Flutter line is separate):

```sh
cargo run -p anima-channel --example export-golden-fixtures --locked -- --check
cargo test -p anima-channel --locked --test golden_fixtures
```
```sh
flutter test test/golden_fixtures_test.dart
```

- Settings trace: `cargo test -p anima-channel --locked --test interaction_settings_trace` (channel test; `section_update_preserves_siblings` lives there, not daemon-side) replays the shared captions fixture: get → one-field PATCH → changed event → re-get with siblings intact. This is fixture evidence for the wire shape only: the fixture carries `settings` as a JSON string, whereas live Flutter `settingsSet(section, Map<String,dynamic>)` (`apps/flutter/lib/daemon_client/daemon_client.dart`) sends `settings` as a decoded JSON object, which the daemon's `settings_set` receives as a `serde_json::Value` object. Daemon-side merge proof = the `settings_set_*` tests in `crates/anima-daemon/src/core.rs`.
- `flutter test test/settings_catalog_test.dart test/settings_search_test.dart` (cwd `apps/flutter`): catalog root-to-area ordering pinned, all visible areas render, provider-backed sections hydrate/fall back cleanly; search excludes root/hidden nodes, exact-title-first, route dedupe, cap 12.
