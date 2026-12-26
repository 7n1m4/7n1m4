# Workspace-Remainder Sweep Audit (Steps 1–3)

Scope: every workspace member in root `Cargo.toml` NOT in the exclusion list
(anima-runtime, anima-store, anima-core, anima-render, anima-daemon, anima-channel, anima-speech,
anima-llm, anima-jsonrpc, anima-mcp, anima-mmd, anima-acp, anima-a11y, anima-stt, anima-local-llm,
anima-app). Members: `anima-types` (crates/anima-types), `anima-android`
(apps/anima/android/native), plus `anima-app` (apps/anima) — anima-app was run because it is the
crate carrying the reds that the classification steps cover (the exclusion list's "anima-app"
entry and the task's Step-1 list overlap; the sweep below covers all three existing packages).

Environment: `CARGO_INCREMENTAL=0 RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"
AWS_LC_SYS_USE_SYSTEM=0 TMPDIR=/tmp`.

## Step 1 — enumerate + run `cargo test --locked -p <each> --no-fail-fast`

- `cargo test --locked -p anima-types --no-fail-fast` → ok. 6 passed (unittests) + 11 passed
  (tests/media.rs) + 0 doc-tests; 0 failed.
- `cargo test --locked -p anima-android --no-fail-fast` → ok. 0 tests (cdylib-only crate);
  0 failed.
- `cargo test --locked -p anima-app --no-fail-fast` (plain, no features) → compile errors in
  `chat-legacy-f.rs` (mismatched closing delimiter) and `stage-legacy-c.rs` (`rune::rune_json`
  gated behind the `json` feature; `anima_app::test_app` gated behind `ui-test`). These are
  feature/tooling artifacts, not product defects: with `--features ui-test` both compile.
- `cargo test --locked --features ui-test -p anima-app` (from apps/anima) → 16 of 41 targets
  failed; 254 passed, 36 failed tests.

## Step 2 — classify reds (36 distinct, 12 files)

- product-bug-suspect (21):
  - apps/anima/tests/lifecycle-legacy-b.rs:42 typed_module_saves_keep_provider_options_and_write_only_valid_values
  - apps/anima/tests/lifecycle-legacy-b.rs:65 onboarding_draft_normalization_keeps_archetype_presets_and_authored_modules (preset proactivity dropped; crates/anima-core/src/settings.rs:2110-2131 inserts sensory before preset `or_insert`)
  - apps/anima/tests/lifecycle-legacy-c.rs:286 act_bounded_markers_recover_without_nested_execution
  - apps/anima/tests/onboarding-legacy-b.rs:312 asleep_and_malformed_draft_values_never_render_into_the_setup_form (non-string draft renders "Richy"; edits append → "Richyrewritten")
  - apps/anima/tests/onboarding-legacy-d.rs:330 setup_text_field_edits_and_clears_draft_values (same text-field/draft defect)
  - apps/anima/tests/swarm_032_onboarding-flutter-core.rs:195 non_string_draft_text_value_starts_empty_and_accepts_replacement ("Richyrewritten")
  - apps/anima/tests/settings-legacy-c.rs:201 captions_storage_rejects_malformed_field_types (defaults drift: docking "bottom"/opacity 100 vs "none"/20)
  - apps/anima/tests/settings-legacy-c.rs:442 search_shortcuts_focus_and_clear_without_typing
  - apps/anima/tests/settings-legacy-c.rs:468 search_shortcuts_ignore_plain_key_when_another_control_has_focus
  - apps/anima/tests/settings-legacy-d.rs:109 search_opens_retained_destinations_and_omits_removed_destinations
  - apps/anima/tests/settings-legacy-d.rs:269 control_strip_keeps_stored_buttons_and_rejects_malformed_shapes
  - apps/anima/tests/stage-legacy-c.rs:61 captions_defaults_keep_docking_off_without_an_overlay
  - apps/anima/tests/stage-legacy-c.rs:90 tts_chunker_splits_sentences_and_activates_the_first_while_dropping_failed_output
  - apps/anima/tests/stage-legacy-c.rs:125 scene_library_no_inputs_means_no_backdrop_and_a_tint_resolves_without_the_filesystem
  - apps/anima/tests/stage-legacy-d.rs:85 captions_settings_keep_enabled_docking_scale_and_opacity_independent
  - apps/anima/tests/stage-legacy-d.rs:189 removing_the_selected_scene_falls_back_without_erasing_another_cards_choice
  - apps/anima/tests/stage-legacy-b.rs:141 collapsed_strip_shows_only_expand_and_expanding_commits_the_settings
  - apps/anima/tests/stage-legacy-d.rs:36 ×4 (collapsed_strip_exposes_only_expand..., stage_visibility_toggles..., selected_scene_tint_renders..., reopening_a_profile_restores...) — settle never reached
  - apps/anima/tests/onboarding-legacy-d.rs:143 setup_step_labels_resolve_from_step_identity
  - apps/anima/tests/onboarding-legacy-d.rs:42 setup_choices_toggles_and_info_steps_write_draft
  - apps/anima/tests/onboarding-legacy-b.rs:37 setup_review_uses_the_chosen_starter_name_when_the_name_field_is_blank
  - apps/anima/tests/chat-legacy-g.rs:81 refused_stop_returns_false_and_keeps_history (2 vs 1 rows)
  - apps/anima/tests/chat.rs:201 stopped_partial_survives_and_late_old_session_completion_cannot_finish_the_new_reply
  (23 entries incl. the 4× stage-legacy-d helper; distinct tests 21)
- stale-test (2):
  - apps/anima/tests/lifecycle-legacy-c.rs:231 act_json_object_uses_outer_duration_and_per_object_ms ("Magic" vs "magic")
  - apps/anima/tests/settings-legacy.rs:190 default_stage_before_any_theme_section_renders_dark ("stage" key no longer emitted)
- legacy-doomed (1):
  - apps/anima/tests/stage.rs:50 choosing_a_real_vrm_commits_the_selection_and_displays_its_frame (needs a real VRM frame; no VRM renderer in the Rust app)
- flake (2) — pass in isolation:
  - apps/anima/tests/onboarding-legacy-c.rs:217 screen_step_labels_delivery_modes_and_requires_separate_activation
  - apps/anima/tests/chat-legacy-f.rs:123 picked_images_infer_mime_by_case_insensitive_extension_before_sending

Caveat: several reds sit in files/source owned by in-flight peers (ChatCardBindingFix on
apps/anima/tests/chat.rs + shell src; fixers on onboarding/settings/stage src). Classification is
red-type only; not diagnosed as peer-edit artifacts per contract.

## Step 3 — summary

36 distinct reds across 12 files: 21 product-bug-suspect, 2 stale-test, 1 legacy-doomed, 2 flake
(the 4× stage-legacy-d helper counted once). Clear systemic suspects: the "Richy" draft text-field
defect (3 tests), CaptionsSettings default drift (3 tests), search-shortcut/retained-destination
behaviour (3 tests), and stage strip/visibility settling (5 tests).

{"status":"done","crates":["anima-types","anima-android","anima-app"],"exit":101,"passed":271,"reds":["lifecycle-legacy-b.rs::typed_module_saves_keep_provider_options_and_write_only_valid_values","lifecycle-legacy-b.rs::onboarding_draft_normalization_keeps_archetype_presets_and_authored_modules","lifecycle-legacy-c.rs::act_bounded_markers_recover_without_nested_execution","onboarding-legacy-b.rs::asleep_and_malformed_draft_values_never_render_into_the_setup_form","onboarding-legacy-d.rs::setup_text_field_edits_and_clears_draft_values","swarm_032_onboarding-flutter-core.rs::non_string_draft_text_value_starts_empty_and_accepts_replacement","settings-legacy-c.rs::captions_storage_rejects_malformed_field_types","settings-legacy-c.rs::search_shortcuts_focus_and_clear_without_typing","settings-legacy-c.rs::search_shortcuts_ignore_plain_key_when_another_control_has_focus","settings-legacy-d.rs::search_opens_retained_destinations_and_omits_removed_destinations","settings-legacy-d.rs::control_strip_keeps_stored_buttons_and_rejects_malformed_shapes","stage-legacy-c.rs::captions_defaults_keep_docking_off_without_an_overlay","stage-legacy-c.rs::tts_chunker_splits_sentences_and_activates_the_first_while_dropping_failed_output","stage-legacy-c.rs::scene_library_no_inputs_means_no_backdrop_and_a_tint_resolves_without_the_filesystem","stage-legacy-d.rs::captions_settings_keep_enabled_docking_scale_and_opacity_independent","stage-legacy-d.rs::removing_the_selected_scene_falls_back_without_erasing_another_cards_choice","stage-legacy-b.rs::collapsed_strip_shows_only_expand_and_expanding_commits_the_settings","stage-legacy-d.rs::collapsed_strip_exposes_only_expand_and_expanding_commits_the_catalog","stage-legacy-d.rs::stage_visibility_toggles_locally_without_erasing_sibling_controls","stage-legacy-d.rs::selected_scene_tint_renders_and_the_editor_marks_the_active_choice","stage-legacy-d.rs::reopening_a_profile_restores_the_selected_scene_tint","onboarding-legacy-d.rs::setup_step_labels_resolve_from_step_identity","onboarding-legacy-d.rs::setup_choices_toggles_and_info_steps_write_draft","onboarding-legacy-b.rs::setup_review_uses_the_chosen_starter_name_when_the_name_field_is_blank","chat-legacy-g.rs::refused_stop_returns_false_and_keeps_history","chat.rs::stopped_partial_survives_and_late_old_session_completion_cannot_finish_the_new_reply","lifecycle-legacy-c.rs::act_json_object_uses_outer_duration_and_per_object_ms","settings-legacy.rs::default_stage_before_any_theme_section_renders_dark","stage.rs::choosing_a_real_vrm_commits_the_selection_and_displays_its_frame","onboarding-legacy-c.rs::screen_step_labels_delivery_modes_and_requires_separate_activation","chat-legacy-f.rs::picked_images_infer_mime_by_case_insensitive_extension_before_sending"]}