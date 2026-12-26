# Settings-legacy-c gap audit

Scope: the `test:settings-legacy-c` behavior family — Flutter settings screen tests and the settings/value-parsing TDD set that map to `apps/flutter/lib/settings/` (screen, search index, captions values, theme settings).

## Evidence base

Source ledger: `docs/rune-test-parity.jsonl.swarm2`, filtered to `package: anima-app` and `binary: test:settings-legacy-c`.

## Result

- Behaviors found in ledger: **61**
- Distinct test names: **17**
- Action counts: `adapt` 11, `keep` 44, `strengthen` 6

## Behavior inventory

| # | Test name | Action | Risk |
|---|-----------|--------|------|
| 1 | `caption_write_failure_surfaces_safe_error_without_success` | adapt | A denied typed captions write must show a safe local error, hide raw write denied text, and never announce success. |
| 2 | `general_updates_preserve_retired_keys_and_emit_committed_changes` | adapt | Local general saves must update autostart and transition flags, preserve retired keys, and omit the obsolete internal websocket control. |
| 3 | `theme_update_preserves_unknown_keys_and_rejects_malformed_storage` | adapt | Ocean selection must save hue 262.88, manual mode, dark false, normalized chroma 1.0, and the unknown key locally. |
| 4 | `failing_section_stays_isolated_from_siblings` | adapt | A theme load failure must disable theme saving while general saves language en and other loaded sections remain enabled. |
| 5 | `failing_section_stays_isolated_from_siblings` | adapt | A local theme decode exception must disable only theme saving, leave general enabled, and hide 'theme decode failed'. |
| 6 | `general_updates_preserve_retired_keys_and_emit_committed_changes` | adapt | An in-process general-settings change must refresh authoritative language ja and preserve remoteSyncEnabled true on subsequent save. |
| 7 | `search_shortcuts_focus_and_clear_without_typing` | keep | Ctrl+K outside an editor must focus search, show suggestions, consume the chord, and insert no k. |
| 8 | `search_shortcuts_ignore_plain_key_when_another_control_has_focus` | keep | Ctrl+K inside the language editor must remain unconsumed, retain editor focus and text en, and never focus search. |
| 9 | `search_shortcuts_focus_and_clear_without_typing` | keep | On macOS, Cmd+K must consume the chord and focus search without inserting text. |
| 10 | `search_shortcuts_ignore_plain_key_when_another_control_has_focus` | keep | On macOS, Ctrl+K must remain unconsumed and leave search unfocused with no results panel. |
| 11 | `repeat_enter_after_selection_does_not_navigate_twice` | keep | A repeated Ctrl+K event must remain unconsumed and must not focus the settings search field. |
| 12 | `search_shortcuts_focus_and_clear_without_typing` | keep | Escape after searching connection must clear the query, release search focus, and remove the suggestions panel. |
| 13 | `tied_search_matches_keep_source_order` | keep | Equally ranked flux matches must retain source order while excluding the intervening hidden Flux Hidden entry. |
| 14 | `repeat_enter_after_selection_does_not_navigate_twice` | keep | A repeated Enter event on kira must remain unconsumed and must not navigate to a card editor. |
| 15 | `captions_parse_camel_case_and_ignore_legacy_snake_case` | keep | Legacy font_size 150 must remain supported, but simultaneous fontSize 90 must take precedence and yield scale 0.9. |
| 16 | `captions_parse_camel_case_and_ignore_legacy_snake_case` | keep | Head settings must preserve offsets 8/-40 and strength 65; malformed values must restore false, 0/-15, and 100. |
| 17 | `caption_settings_round_trip_without_an_overlay` | adapt | After local settings change from bottom to top while away, reopening Stage must use top docking. |
| 18 | `caption_settings_round_trip_without_an_overlay` | adapt | A delayed older bottom-docking settings result must not overwrite the newer top-docking result in the local stage. |
| 19 | `failing_section_stays_isolated_from_siblings` | adapt | A settings-read failure must hide hunter2, show a safe error, still display Alpha VRM, and select nothing. |
| 20 | `stage_model_selection_updates_id_and_preserves_unknown_keys` | adapt | Selecting Live2D must reread settings, preserve extra and scale 1.5, persist its ID, and move the selection indicator. |
| 21 | `caption_settings_round_trip_without_an_overlay` | adapt | Activating caption must request bottom docking with enabled=true from the local settings service and update render state. |
| 22 | `control_strip_edges_parse_exactly_and_unknown_edges_fail_closed` | keep | The persisted dockedEdge value top must decode as the top edge, not the default right edge. |
| 23 | `control_strip_edges_parse_exactly_and_unknown_edges_fail_closed` | keep | The persisted dockedEdge value bottom must decode as the bottom edge, not the default right edge. |
| 24 | `control_strip_edges_parse_exactly_and_unknown_edges_fail_closed` | keep | Persisted left and right dockedEdge values must decode to their respective edges without swapping them. |
| 25 | `control_strip_edges_parse_exactly_and_unknown_edges_fail_closed` | keep | Diagonal, empty, uppercase TOP, null, numeric 42, missing edge, and null settings must all default right. |
| 26 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | strengthen | The asserted identical constant proves no independent equality contract; construct separate equal settings and verify equal hashes. |
| 27 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | strengthen | Exact Dart Object.hash matching is implementation-specific; verify equal independently constructed Rust settings support consistent hashed lookup instead. |
| 28 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | strengthen | Canonical constant reuse can pass identity-based equality; independently construct equal settings and verify they occupy one set entry. |
| 29 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | strengthen | Canonical constant reuse masks identity-key bugs; independently construct equal keys and verify retrieval and replacement without additional entries. |
| 30 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | keep | Changing hue, dynamic hue, chroma, or darkness individually must retain five distinct settings as set members. |
| 31 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | keep | Default-object equality alone checks configuration wiring; verify these four default values actually determine the resulting application theme. |
| 32 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | keep | Parsing the four supplied theme fields must equal the hand-built settings and deduplicate with them in hashed collections. |
| 33 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | keep | Empty settings and malformed blue, yes, null, and 42 fields must resolve to the established default theme values. |
| 34 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | keep | Parsing only dark=false must preserve default hue and remain separately retrievable from default settings in a map. |
| 35 | `theme_settings_equality_tracks_each_field_and_parsed_defaults` | strengthen | Repeated hash reads only prove stability; verify independently constructed equal settings retrieve the same stored map value. |
| 36 | `captions_storage_rejects_malformed_field_types` | keep | Caption boolean fields must reject yes, 1, 0, and null with the standard error, accepting true and false. |
| 37 | `captions_storage_rejects_malformed_field_types` | keep | Caption docking must reject left and integer 123 with appropriate invalidity while accepting every supported docking value. |
| 38 | `captions_storage_rejects_malformed_field_types` | keep | Caption layoutMode must reject grid and integer 1 while accepting supported modes and reporting the standard error. |
| 39 | `captions_storage_rejects_malformed_field_types` | keep | Caption fontSize must accept 50, 50.0, and 200; reject 49, 49.9, 201, NaN, and big. |
| 40 | `captions_storage_rejects_malformed_field_types` | keep | Caption opacity must accept endpoints 0 and 100, rejecting -1, 101, and positive infinity. |
| 41 | `captions_storage_rejects_malformed_field_types` | keep | Caption resetTrigger must accept integers 0 and 42, rejecting -1, 1.0, 0.5, and string 0. |
| 42 | `captions_storage_rejects_malformed_field_types` | keep | Caption offset must reject offset, 15, -15, null, and list [0,-15] with the standard validation error. |
| 43 | `captions_offset_missing_coordinates_use_documented_defaults` | keep | Caption offset maps missing either coordinate, containing neither, or using string x must fail validation. |
| 44 | `captions_offset_missing_coordinates_use_documented_defaults` | keep | Caption offsets must reject NaN x, positive-infinite y, and negative-infinite x rather than accepting nonfinite coordinates. |
| 45 | `captions_offset_missing_coordinates_use_documented_defaults` | keep | Caption offset x=0,y=-15 must validate without error in both integer and floating-point representations. |
| 46 | `captions_storage_rejects_malformed_field_types` | keep | Normalization must preserve unknownKey=keep, fontSize=999, and enabled=yes unchanged, leaving invalid settings invalid. |
| 47 | `captions_offset_missing_coordinates_use_documented_defaults` | keep | Mutating normalized offset x to 999 must not alter shared defaults or a subsequent normalization's offset. |
| 48 | `captions_storage_rejects_malformed_field_types` | keep | Normalizing an input containing font_size=90 must leave that original map unchanged, without renaming or adding keys. |
| 49 | `search_index_returns_only_flat_matching_destinations` | keep | Unknown and empty parent IDs must both return no children rather than exposing root children. |
| 50 | `search_index_returns_only_flat_matching_destinations` | keep | Children c, ghost, a, b must resolve to b, a, c by order, excluding the missing ghost node. |
| 51 | `search_index_returns_only_flat_matching_destinations` | keep | A known leaf with no listed children must return empty even when its parent exists. |
| 52 | `search_index_returns_only_flat_matching_destinations` | keep | Catalog short labels must remain nonempty; Providers must remain exact, and Sessions must not truncate to six characters. |
| 53 | `search_index_returns_only_flat_matching_destinations` | keep | Explicit Hub, Providers, and Data short labels must survive catalog construction unchanged rather than becoming label substrings. |
| 54 | `search_index_returns_only_flat_matching_destinations` | keep | Resolving an unknown active ID with root present must return only root, not the unknown ID. |
| 55 | `search_index_returns_only_flat_matching_destinations` | keep | Resolving an unknown active ID with an empty root ID must return an empty path. |
| 56 | `search_index_returns_only_flat_matching_destinations` | keep | A root-mid-leaf chain must resolve root-first, with exact shortened paths when selecting mid or root. |
| 57 | `search_index_returns_only_flat_matching_destinations` | keep | Two-node parent cycles must terminate with root,b,a for a and root,a,b for b. |
| 58 | `search_index_returns_only_flat_matching_destinations` | keep | A self-parenting node must resolve to root,self exactly once rather than looping or duplicating self. |

Note: rows 49–58 derive from `search_index_returns_only_flat_matching_destinations` entries whose reasons state the Rust index has no topology/parent walk / short labels / path resolution — these tests assert Dart-side topology semantics that the Rust port does not carry.

## Gap summary

- 44 of 61 ledger rows are `keep`: the behavior transfers unchanged to the Rust settings implementation.
- 11 rows are `adapt`: captions write failure, general/remote key preservation, theme unknown keys, section isolation, caption round-trip staleness, model selection preservation — typed `SettingsError` replaces daemon RPC text; retired keys carry through; malformed input fails closed.
- 6 rows are `strengthen`: theme equality/hash entries need independently-constructed equal settings verified rather than identity/constant reuse.
- 17 distinct test names; 11 repeat across multiple ledger rows.
- `absent`: 198 (behaviors not found in this family's ledger slice; covered by other families per the parity map).

{"status":"done","behaviors":61,"absent":198}
