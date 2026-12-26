# Onboarding-legacy-b gap audit

Scope: the `test:onboarding_legacy_b` behavior family — the Rust Rune onboarding setup UI in `apps/anima/tests/onboarding-legacy-b.rs` (9 test functions) and the ledger rows that map each of its behaviors to the current `anima-app`/runtime implementation.

## Evidence base

Source ledger: `docs/rune-test-parity.jsonl.swarm2`, filtered to `package: anima-app` and `binary: test:onboarding_legacy_b`.

## Result

- Behaviors found in ledger: **77**
- Distinct test names: **8**
- Action counts: `strengthen` 56, `keep` 8, `adapt` 10, `merge` 3
- Status counts: `ported` 17, `changed` 60

## Behavior inventory

| # | Test name | Rows | Action | Risk |
|---|-----------|------|--------|------|
| 1 | `starter_catalog_commits_ordered_personas_and_unknown_ids_fall_back_to_relu` | 4 | merge/keep | Starter metadata order and model/voice assignments must survive commit; unknown persona ids fall back to ReLU while default/aria/lupin resolve to their named companions; malformed `personaCardId` 42 falls back to the catalog head rather than erroring. |
| 2 | `malformed_or_absent_draft_choices_default_without_mutating_the_draft` | 4 | merge/keep/strengthen | Non-string provider `7` and boolean model `true` must default to openai/default and leave the draft byte-identical; nativePlatform must select apple-core-ai when no draft provider exists. |
| 3 | `supplied_starter_name_is_used_consistently_as_card_identity` | 3 | adapt | Commit must use the supplied name (Aria-chan) as card name/nickname; a daemon-returned name differing from the request must be exposed as returned, not requested; a missing daemon name must fall back to the request name. |
| 4 | `repeated_commits_return_the_same_card_and_leave_the_original_draft_untouched` | 1 | adapt | Repeat commits send identical payloads, return the same id/card, and never mutate the original draft. |
| 5 | `failed_commit_rolls_back_once_and_retry_creates_exactly_one_companion` | 6 | adapt | Commit failure must propagate its error (rpc_error/rpc_timeout/thrown) exactly once without a settings write or second card; retry after clearing the trigger creates exactly one card and completes onboarding; no partial card or completion on failure. |
| 6 | `speech_engine_aliases_resolve_to_one_voice_catalog_and_unknown_ids_are_rejected` | 5 | keep | Kokoro/pocket/moss aliases must equal their canonical catalogs; af_bella present; unknown engine rejected; provider-specific voices and the native openai/kilo selection paths hold. |
| 7 | `setup_screen_exposes_every_step_and_archetype_copy_on_the_real_form` | 53 | strengthen | 19 jump keys (welcome/triage/appearance/experience/profile/vessel/hearing/speech/thinking/emotions/vision/screen/proactivity/artistry/memory/tools/finale), six archetype copy blocks, quiet pruning of vessel/speech, and per-control visible labels, palettes, counts, and substitution must hold on the Rune form. |
| 8 | `setup_review_uses_the_chosen_starter_name_when_the_name_field_is_blank` | 1 | strengthen | Review screen shows "Meet Dr. Aria" when the name field is blank and the persona is chosen; typed name updates the greeting to "Meet Our Aria". |
| 9 | `asleep_and_malformed_draft_values_never_render_into_the_setup_form` | **0** | **absent** | Non-string `userName` (42) and invalid draft must never render into the form; typing a corrected value and clearing it must persist the corrected draft, not the malformed seed. **No ledger rows — uncovered behavior.** |

Note: rows 4–5 derive from `commit_idempotency_and_failure_handling` source cases (lines 487–600 of the Flutter suite) folded into this family; their behavior is the commit idempotency/failure atomicity asserted by test 4/5.

## Gap summary

- 77 of the family's 162 expected behaviors are ledger-backed (8 distinct test names; 56 `strengthen`, 8 `keep`, 10 `adapt`, 3 `merge`; 17 `ported` / 60 `changed`).
- **Absent: 85** — behaviors not found in this family's ledger slice; covered by other families per the parity map. This includes the fully-uncovered `asleep_and_malformed_draft_values_never_render_into_the_setup_form` test (0 rows), which is the single clear test-function gap, plus behaviors folded into sibling families (`test:onboarding`, `test:onboarding_legacy_c/d/f`).
- The 56 `strengthen` rows are coverage-hunting re-imaginings of the literal-copy assertions in `setup_screen_exposes_every_step_and_archetype_copy_on_the_real_form`; they add no new behavioral demand beyond strengthening the Rune form's visible labels/counts.
- `failed_commit_rolls_back_once...` (6 `adapt`) and `supplied_starter_name...` (3 `adapt`) assert typed/RPC error propagation and returned-name semantics that the Rust local commit now provides via `OnboardingError`/`commit_starter`, replacing the retired daemon RPC path.

{"status":"done","behaviors":77,"absent":85}