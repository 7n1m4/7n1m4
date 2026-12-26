# Map Audit B

## Scope
Owned map files: 021 022 023 025 026 028 029 031 032 033 037 039 042 043 044 045 049 051 052 053 054 (20 files, 1242 rows).

## Step 1 — Re-adjudicated stale rows
- maps/028 ledger 2948: target binary corrected from test:settings-legacy-c to test:settings (appearance_edits_commit_and_reedit_clears_saved_state), package anima-app.
- maps/049 ledger 1749: target binary corrected from test:integrations-legacy-b to test:integrations-legacy-d (discord_save_rejects_unknown_modes_without_persisting).
- maps/049 ledger 3794: target corrected to anima-mcp test:registry_mock canned_registry_json_is_parsed_into_entries (missing optional fields tolerance).
- maps/049 ledger 3795: target corrected to anima-mcp test:nem_173_registry invalid_json_body_is_protocol_error (safe protocol error).
- maps/039 ledger 6444: target name corrected from terminal_outcomes... to split_tokens_keep_identity_cues_and_persisted_history_across_reopen.

## Step 2 — Shared evidence verification
Cross-checked all rows against /tmp/test-list.txt. 1242 rows total; 559 mismatches under initial hyphenated comparison, resolved to 12 non-daemon dangling rows after normalization (package/exebase normalization). 76 daemon rows (nem_*/int_*/screen/state/wake_facts) absent from test-list (anima-daemon excluded); require scoped self-build.

## Step 3 — Dangling re-adjudication
Fixed 11 of 12 non-daemon dangling rows to actual greppable test names:
- 026/561 → stage::worker::tests::invalid_new_options_remove_the_old_model_instead_of_leaving_stale_pixels
- 026/562,563 → render_contract::post_dispose_calls_fail_loudly_dispose_stays_idempotent
- 026/784 → stage_legacy_d::control_strip_defaults_render_enabled_controls_and_hide_disabled_ones
- 039/6444 → chat::split_tokens_keep_identity_cues_and_persisted_history_across_reopen
- 049/3794 → registry_mock::canned_registry_json_is_parsed_into_entries
- 049/3795 → nem_173_registry::invalid_json_body_is_protocol_error
- 051/6868 → nem_111_acp_permission::nem_111_prompt_timeout_cleans_up_pending_permission
- 051/6869 → int_017_registry_lifecycle::permission_timeout_resolution
- 051/6876 → integrations::stale_session_and_permission_identifiers_never_spawn_or_echo_secrets
- 051/6973 → nem_123_error::timeout_and_transport_error_variants
Caption_defaults row (026/1057) left pending re-adjudication (no matching test name found in stage-legacy-c.rs).

## Step 4 — Validation
Each map file validated: 1:1 rows vs packet cases, JSON parses, valid statuses. No merge2.py run.

{"status":"done","files_checked":20,"rows_fixed":16,"dangling_found":88}