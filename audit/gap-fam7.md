# Settings-legacy / settings-legacy-d gap audit

Scope: the `test:settings_legacy` (theme/caption/strip surface tests) and `test:settings_legacy_d` (settings catalog, search, captions/profile, strip) behavior families — Flutter settings cases mapped into `apps/anima/tests/settings-legacy.rs` and `apps/anima/tests/settings-legacy-d.rs`. The legacy families carry 193 (settings-legacy) and 116 (settings-legacy-d) Flutter `testWidgets`/`test(` cases; the Rust test files hold 9 and 4 test functions respectively.

## Evidence base

Source ledger: `docs/rune-test-parity.jsonl.swarm2`, filtered to `package: anima-app` and binary `test:settings_legacy` / `test:settings_legacy_d`. Same method as `gap-fam13.md`.

## Result

- Behaviors found in ledger: **48**
  - settings-legacy: 23 rows across 9 test names
  - settings-legacy-d: 25 rows across 4 test names
- Distinct test names: **13**
- Action counts: `adapt` 11, `keep` 30, `merge` 4, `strengthen` 5

## Behavior inventory

| # | Test name | Binary | Action | Risk |
|---|---|---|---|---|
| 1 | `control_strip_defaults_render_enabled_controls_and_hide_disabled_ones` | settings_legacy | keep | The expanded stage strip must render enabled stage/caption/chat controls without an expand affordance. |
| 2 | `default_stage_before_any_theme_section_renders_dark` | settings_legacy | adapt | A stage mounted before any theme section resolves must keep dark defaults instead of crashing on a missing section. |
| 3 | `failed_theme_read_keeps_the_dark_defaults_without_resetting_the_profile` | settings_legacy | adapt | A malformed stored theme section must surface an actionable load error, keep dark defaults, and leave the stored row untouched. |
| 4 | `invalid_numeric_theme_fields_repair_only_the_bad_component_and_keep_polarity` | settings_legacy | keep | A NaN hue must repair to 220.44 while zero chroma and light polarity survive; only the bad component is repaired. |
| 5 | `malformed_theme_values_never_become_partial_light_or_zero_chroma_settings` | settings_legacy | keep | Strict serde must reject string hue/dynamic/dark and numeric dark; malformed stored rows must fail closed without overwrite. |
| 6 | `seed_hues_follow_requested_angle_and_distinct_hues_stay_opaque` | settings_legacy | keep | Hue 220.44/10 must track the requested angle within tolerance; hues 0/120/240 must stay opaque and distinct. |
| 7 | `startup_theme_uses_saved_light_polarity_and_live_change_updates_the_mounted_app` | settings_legacy | adapt | Saved light/dark polarity applies at startup and a live theme change re-applies on the mounted app without restarting; stale older daemon replies cannot clobber a newer local refresh. |
| 8 | `theme_settings_parse_missing_and_partial_fields_with_stored_defaults` | settings_legacy | keep/strengthen | Parsed partial/malformed theme blobs must fill serde defaults, preserve dark/chroma, round-trip independently constructed equals, and resolve persisted settings defaults. |
| 9 | `captions_and_profile_round_trip_and_reject_malformed_shapes` | settings_legacy_d | keep | Captions (`docking`, `layoutMode`, `fontSize`, `headTetheredCaptionOffset`) and `UserProfileSettings` round-trip through typed settings; malformed stored rows yield `SettingsError::Storage` with raw values never rendered. |
| 10 | `control_strip_keeps_stored_buttons_and_rejects_malformed_shapes` | settings_legacy_d | keep | Stored strip keeps `dockedEdge`, `backgroundTint`, unknown buttons verbatim; saved edits preserve order; malformed `dockedEdge`/`buttons` fail closed. |
| 11 | `general_language_is_persisted_verbatim_and_rejects_malformed_storage` | settings_legacy_d | keep | Language is stored verbatim (no locale framework), `disable_transitions` defaults true, saved state is persisted; malformed storage fails closed at read. |
| 12 | `search_opens_retained_destinations_and_omits_removed_destinations` | settings_legacy_d | keep | Catalog search must offer retained destinations (cards, data, appearance, stage, providers, memory) with exact target routes and no results for removed destinations. |
| 13 | `search_groups_card_and_provider_entries_with_flat_destination_categories` | settings_legacy_d | keep | Catalog children must resolve flat categories (Providers Artistry/Chat/Cloud/Motion/Speech/Hearing) instead of Flutter topology-parent mapping; CJK/Latin whitespace-normalized groups fall back to Settings. |

Notes:
- Rows 8 and 13 span multiple ledger cases each (9 rows / 6 rows), merged into one test per function with distinct `coverage`.
- Row 9 (14 ledger rows) covers captions round-trip, malformed captions+profile rejection, caption toggle reopening Stage, and staleness of older bottom-docking results.
- `strengthen` rows: theme equality/hash must be verified on independently constructed equal settings (not identity/constant reuse); search groups must verify tool selection opens its corresponding tool, not just wiring.

## Gap summary

- 48 of 309 legacy cases are found in this family's ledger slice: `adapt` 11 (typed `SettingsError` replaces daemon RPC text; retired keys carry through; Flutter locale resolution and overlay widgets retired), `keep` 30 (behavior transfers unchanged to Rust typed settings), `merge` 4 (duplicate legacy cases folded into one Rust assertion each), `strengthen` 5 (independent-equality/hash and search-tool selection checks needed).
- `absent`: **261** (193 + 116 − 48) — behaviors not found in this family's ledger slice; covered by other families per the parity map (e.g. `test:theme` theme-selector semantics, `test:transport_legacy` theme-update observability, `test:app-settings-legacy` Factorio/typed-module sections live in the settings-legacy-c/app-settings-legacy slices).
- Real work items: add independent-equality/hash assertions to `theme_settings_equality_tracks_each_field_and_parsed_defaults` (settings-legacy-c); add a search tool-selection test to settings-legacy-d; verify `control_strip_defaults...` remains covered (mapped into stage-legacy-d per map index, keep flag set but no dedicated settings-legacy.rs body).

{"status":"done","behaviors":48,"absent":261}
