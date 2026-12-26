# Sample2-c audit: 15 sampled "ported" rows from delivered maps 037-059

Sampled from `swarm2/maps/037-059.jsonl`, status=="ported", excluding sample30 ledger_indexes (324 candidates; seed 7). Each row checked against the ledger line `docs/rune-test-parity.jsonl:<index>` (0-based) and the test body at `original.file:line`.

Discrepancy: all 15 ledger rows carry `status: pending` (audit action shown), while the maps claim `status: ported`. Verdicts below judge the test body against the map coverage text only.

| ledger_index | target | verdict | evidence |
|---:|---|---|---|
| 534 | anima-app/test:e2e_bugfix_regressions `Bug 7: MemoryScreen millisecond createdAt and scope forwarding saves STMM createdAt in milliseconds and forwards scope to stmm/echo verbs` | weak | e2e_bugfix_regressions_test.dart:329 asserts stmmListCall payload character_id/universe_id only; STMM createdAt milliseconds + restore-only-that-scope not asserted |
| 868 | anima-app/test:int60 `adds a new server config through mcp.config.set and reloads` | plausible-covers | int_043_mcp_config_screen_test.dart:151 shows mcp.config.set + reload; persist-to-settings + list-after-reopen only partly in view |
| 2996 | anima-app/test:settings_user_profile_editor `P0: malformed persisted user-profile values fail closed voiceProfileId injected object` | plausible-covers | settings_user_profile_editor_test.dart:196 asserts lastSettingsWritten null + invalidMessage shown; "Storage error / no value echo" not asserted |
| 5505 | anima-app/test:w281 `normalizeUserProfile exact maps empty map gets exactly the defaults` | keep | w281_user_profile_values_tdd_test.dart:132 exact equality with userProfileDefaults |
| 5589 | anima-app/test:w283 `merge, purity, idempotence idempotent for token-free patch` | keep | w283_discord_settings_patch_tdd_test.dart:192 buildDiscordPatch(p)==p, twice |
| 6795 | anima-daemon/src/events.rs `acp_permission_and_update_map_to_acp_events` | weak | events.rs:665 checks 2 AcpEvents + permission.kind; tool title / allow-once capability not asserted |
| 6800 | anima-daemon/src/events.rs `token_delta_carries_terminal_reason_and_omits_it_for_streaming` | plausible-covers | events.rs:844 distinguishes complete/cancelled/error reasons; "distinct sealed outcomes without losing values" partly covered |
| 6824 | anima-daemon/src/gateway.rs `chat_send_golden_trace_executes_real_handler` | keep | gateway.rs:7449 executes real handler, Hello chunk, terminal frame present |
| 6993 | anima-daemon/src/gateway_contract_tests.rs `chat_send_uses_daemon_selection_over_env_and_row_order` | keep | gateway_contract_tests.rs:734 recording provider wins over env/row order; stale selection fails closed |
| 7199 | anima-daemon/src/screen.rs `validate_count_boundary_256_ok_257_err` | keep | screen.rs:407 accepts exactly 256, rejects 257 with "too many exclusions (257 > 256)" |
| 7379 | anima-daemon/tests/jr50_cue_parser_edge.rs `jr50_cue_parser_byte_splitting_matches_single_chunk` | keep | jr50_cue_parser_edge.rs:113 split output equals single-chunk output, nonempty |
| 7389 | anima-daemon/tests/nem_118_redact.rs `clean_strings_pass_through_byte_identical` | keep | nem_118_redact.rs:56 clean Unicode, empty, disk-3, task-list byte-identical |
| 7427 | anima-daemon/tests/nem_129_observe.rs `network_state_online_and_numeric` | keep | nem_129_observe.rs:158 state 70 -> online; numerics 0/30/69/71/100/999 preserved |
| 7482 | anima-daemon/tests/ownership.rs `stmm_and_journal_daemon_store_appends` | weak | ownership.rs:92 count()==1 + non-empty id only; reopen retrieval of id/kind/content and second-profile-empty not asserted |
| 7502 | anima-daemon/tests/tdd_b4_act_markers.rs `tdd_b4_act_markers_every_delta_boundary_preserves_actor_and_cues` | keep | tdd_b4_act_markers.rs:69 two cues, both actor_id hero_1 at every byte boundary |

## Counts

- plausible-covers: 3 (868, 2996, 6800)
- weak: 3 (534, 6795, 7482)
- wrong: 0 ([])
- keep: 9 (5505, 5589, 6824, 6993, 7199, 7379, 7389, 7427, 7502)
- total: 15

{"status":"done","sampled":15,"plausible":3,"weak":3,"wrong":[]}