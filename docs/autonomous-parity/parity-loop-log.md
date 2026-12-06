# Parity loop log — SUPERSEDED (historical)

> [!WARNING]
> **Superseded 2026-12-06.** Dated record only; the last entry is 2026-11-27.
> Current parity status is
> [`docs/feature-parity-checklist.md`](../feature-parity-checklist.md).

## 2026-11-26 — round 1 (review-triggered fixes)

- Baseline: WIP work committed at `baeb4bb3` after eight parallel reviewers audited 60 changed files. Review ledger: bead `airi-h3au` (closed), 20 follow-up beads filed.
- Fixes dispatched to eight disjoint worker slices; worker evidence comments are on the individual beads.
- Completed and verified so far:
  - CI scripts: `node --test` harnesses pass; workflow YAML parsed (beads `airi-kjs0`, `airi-bjck`).
  - Wire contract: `cargo test -p anima-channel --locked` (all suites pass), `cargo fmt -p anima-channel -- --check` clean, exporter `--check` 43 fixtures current, `flutter test test/golden_fixtures_test.dart` 25 tests pass (`airi-h5ke`, `airi-5vwm`).
  - Daemon settings: `cargo test -p anima-daemon --locked` all targets pass; `cargo fmt -p anima-daemon -- --check` clean (`airi-b87w`, `airi-5w9q`).
  - Flutter client: `flutter test test/daemon_client_test.dart test/daemon_tls_test.dart` 35 + 9 tests pass (`airi-at07`, `airi-ohcx`).
  - Stage model: `flutter test test/stage_native_surface_test.dart` 6/6 pass with non-vacuity check (`airi-mn6w`).
- Review backlog fixes have all landed and been verified (see below).
- All fix workers landed. Integrated verification: `cargo test -p anima-channel --locked` PASS; `cargo fmt -p anima-channel -- --check` + daemon fmt PASS; exporter `--check` 43 fixtures current; `cargo test -p anima-daemon --locked` PASS on rerun (first parallel run hit known chat-test flakiness; serial run 227/227 passed); Flutter focused 10-file run 143/143 PASS; CI harnesses 6/6 + 1/1 PASS; stage-ui typecheck + provider-catalog vitest 11/11 PASS.
- Pre-existing, out of scope: `settings_screen_test.dart` has an ambiguous `DropdownButtonFormField` tap at HEAD that fails intermittently in combined Flutter runs; no changes were made to that file.
- Next scan: compare the integrated daemon handler inventory and Flutter typed calls against Vue behaviour references; file gaps as beads before implementing.

## 2026-11-26 — round 2 (scan → improve → verify)

- Scan at `57eff076` by four read-only scouts: RPC coverage, event lane, stage parity, docs/tests. Findings filed as `airi-dib9`, `airi-sxin`, `airi-ag24`, `airi-bmt5`, `airi-pntk`, `airi-kke4`; all implemented by disjoint workers and closed after focused verification.
- Implemented: Flutter forwards daemon keyset cursors verbatim (cards/sessions/chat); VFX emotion cues parse and route; daemon-backed active card + per-card backdrop restore; typed `stmm.upsert` wrapper + explicit summary form; typed presence/status event hooks with sequence dedupe; `daemonKind` documented as TS-local metadata.
- Verification: focused cursor 59/59, VFX 39/39, card-state 54/54, memory 38+7/7, presence 35/35; daemon serial suite 227/227; stage-ui typecheck PASS; `git diff --check` clean. Full Flutter suite: 459 tests, 5 failures — three provider-screen and one settings-screen failure reproduce with implementation and tests byte-identical to HEAD; one scene-management failure is intermittent and passed in focused runs.
- Next scan: re-audit RPC/event/stage surfaces at the new commit for remaining gaps; consider the pre-existing provider/settings test failures as a separate test-hygiene bead (test files unchanged from HEAD, so not a parity regression).

## 2026-11-26 — round 3 (scan → improve → verify)

- Scan at `628a996a` by three read-only scouts. Rejected one false positive: `runtime.status` is built into `anima-channel`'s `RpcRegistry` and already served by the daemon's session dispatcher; no handler is missing.
- Verified gaps filed as `airi-rs74` (typed presence/status hooks had no lib/ consumer), `airi-2wew` (Flutter card restore ignored Vue's canonical `extensions.airi.active_state`), and `airi-l0u2` (pre-existing provider/settings test failures).
- `airi-l0u2` fixed at the harness level: lazy-ListView tests now reveal widgets before interaction; the settings dropdown finder is scoped and its stale catalog expectation matches the intentionally supported two-button catalog. Focused suite 19/19 passed 3x plus coordinator re-run; production untouched.
- `airi-rs74`: a stage `PresenceStatusChip` now consumes the typed hooks and renders only daemon-supplied presence/health, clearing stale values on disconnect. `airi-2wew`: Flutter reads Vue's canonical `active_state` card fields first and writes both `active_state` and `modules` mirrors.
- Landed at `5615bcba` (`fix(flutter): consume presence events and align card state with Vue`); round-3 capabilities are indexed in `docs/feature-parity-checklist.md` and `docs/data-catalog.md` (bead `airi-li15`).
- Integrated verification: full Flutter suite **481/481 passed**; daemon serial suite and channel tests PASS; stage-ui typecheck PASS; `git diff --check` clean.

## 2026-11-26 — round 4 (scan → improve → verify)

- Scan at `5615bcba` rejected three scout false positives (`runtime.status` already in `anima-channel`; `display-model.resolve` already called by Flutter; control-strip extras are intentional). Verified gaps filed as `airi-wtp2` (Flutter had no bundled backgrounds) and `airi-li15` (docs missing round-3 rows/log commit).
- `airi-wtp2` landed: Flutter seeds the same two Vue builtin background ids/labels with JPEG visual exports of the Vue AVIF assets (the bundled Flutter engine rejects AVIF with `Invalid image data`), with direct fresh-store, reload-idempotence, image-codec and widget tests. Tombstones were rejected because Vue re-seeds builtins after removal and `scenes.json` has no such field.
- Round-4 docs rows added for presence/status chip, canonical `active_state`, VFX cue, keyset cursors, `stmm.upsert`, and bundled backgrounds; data catalog records wire-only presence/cursor values and the Flutter client-local scene library.
- Integrated verification: full Flutter suite **482 passed / 1 skipped** (a single flaky timing retry in `daemon_client_test.dart` passed in isolation and on a clean re-run); `cargo test --locked -p anima-channel -p anima-daemon -- --test-threads=1` PASS; `@proj-anima/stage-ui` typecheck PASS.

### Round 5 (scan → verify)

- `airi-msyk` fixed the pre-auth transport retry test race with a `Completer` on second transport creation (2s guard). Three isolated worker runs and a coordinator full-suite run pass; bead closed.
- Round-5 scans produced no new qualifying parity gaps. Rejected with source evidence: `lip_sync.rms` is client-local by `docs/decision-bridge-scope.md` and the daemon publisher has no production caller; TS `head` captions are a separate Live2D-only renderer (`HeadTetheredCaption.vue`, not the `docking=head` enum); TS parses VFX cues but has no visual aura consumer; journal/selfie and control-strip panel dispatch remain ratified deferred/intentional lanes.

### Round 6 (scan → verify)

- Two read-only scans covered settings/provider editors and chat/sessions/cards/provider flows. No new qualifying gaps: missing non-general settings editors are already recorded as partial parity (`feature-parity-checklist.md` settings rows); the general editor's extra daemon booleans are an intentionally narrow editor improvement, not a broken path; and the provider save form's free-text model field still writes the same daemon value as the discovered-model picker. Chat/cards/sessions already exercise the same daemon verbs as the TS references.

### Round 7 (scan → improve → verify)

- Wave dispatched at 18:50 UTC (round-7 checkpoints in `airi-jdic`): six read-only researchers, five disjoint implementers, six lane reviewers, five fix workers and five fix re-reviews; all Must/Should fixes applied.
- Landed: `758e1308` (Lane A — shell session id into stage captions, `airi-j1o5`; settings search, `airi-x9h6`; per-profile UST settings read, `airi-ye1p`), `db694b8d` (Lane B — bounded `chat.send` attachment ingest and pure pacing core, `airi-x46r.5` / `airi-hnoe`), `52efa2d6` (docs refresh).
- Verification: full Flutter suite **661 pass / 1 skip**; `cargo test --workspace --locked -- --test-threads=1` green; fmt, wire-type and golden-fixture drift checks clean. Follow-ups filed: `airi-jri8`, `airi-u5yb`, `airi-a9ga`, `airi-f2xw`, `airi-lg1c`, `airi-i18j`, `airi-hffd`, `airi-lwft`, `airi-eefo`, `airi-6ou4`.

### Round 8 (scan → improve → verify)

- Wave dispatched at 19:31 UTC (ownership matrix in `airi-dl69`): 24 read-only researchers and 10 disjoint implementers across eight active lanes; rust-protocol and ts-client stayed dormant (`wire.rs` single writer, TS reference-only). Retro (`airi-dl69`) records 82 subagents, no ownership collisions, and safety reviewers catching the Discord raw-read leak, caption unsubscribe race and speech regex DoS.
- Landed: `8bebf33e` (About links, `airi-dt2b`), `c0fcf0fe` (ordered UST rules + live speech settings reload, `airi-f2xw` / `airi-a9ga`), `73a2ca32` (settings keywords, encoded deep links, structured hearing editors, `airi-i18j` / `airi-hffd` / `airi-jyr6`), `046b5cb1` (unsubscribe-before-await, `airi-eefo`), `daf0c712` (scroll pinning, generation/session guards, composer drafts, `airi-zojh` / `airi-h2kj` / `airi-krhu`), `6fabad14` (pure `apply_outfit` transition, `airi-386n`), `1bbe6942` (token-safe Discord settings, `airi-bav5`), `5bb6e1ad` (docs refresh).
- Verification: full Flutter suite **705 pass / 1 skip**; targeted suites 549 Discord, 35+ UST, 21 card, 13 hearing tests; negative controls confirm the unsubscribe race, generation guard, startup race and token preservation tests are non-vacuous. Live Discord verbs were still open at round 8 (`airi-ro6o` — landed 2026-11-27 in `bbdf37fa`, round 10); outfit verb/cue/mesh remains `airi-e4r2`.

### Round 9 (scan → improve → verify)

- Wave dispatched at 20:09 UTC (ownership matrix in `airi-8rcd`): 80 subagents — 24 read-only researchers, 8 disjoint implementers, 27 reviewers, 12 fix workers and 9 focused re-reviews; shortfall from 100 because only eight disjoint ready slices existed. Active lanes: flutter-settings, flutter-speech, flutter-shell, flutter-stage/onboarding, rust-core, rust-daemon, docs-parity. Dormant: flutter-chat (stale `airi-362h.5`), rust-protocol (`wire.rs` single writer), ts-client (reference-only). No ownership collisions; a cross-slice compile break in `settings_screen.dart` was caught and corrected mid-wave.
- Landed (all seven SHAs verified with `git log -1`):
  - `4a0b2b45` — platform-aware settings search shortcuts: `SettingsScreen._handleSettingsKey` (Ctrl/Cmd+K focus, Enter/Escape handling) plus keyword/deep-link search tests (`airi-hew0`; 163 + 56 tests). Screen-wide scope only; app-global shortcut without hidden-tab focus theft was still open at round 9 as `airi-5ne3` — superseded 2026-11-27 by `12c5c4c7` (round 10).
  - `8b54f4fe` — pure Dart `generateSSML` / `SsmlVoice` builder with `toSignedPercent`, xast-util-to-xml-verified escaping and the large-number fix (`airi-y86u`; 11 tests).
  - `183564d0` — Dart mirror of the Rust quick-start rules: `starterCompanions`, `normalizeSpeechProviderId`, `companionVoice`, `initialLlmProvider`, `PacingPreset` (`airi-x3zq`; 9 parity tests).
  - `2f5fcd4e` — `AboutBuildInfoCard` with `_resolveBuildInfo` and an honest `_bundledBuildInfo` fallback (no fabricated stamps; `airi-dny3`; 5 tests).
  - `da76987b` — frozen `STORYLINE_PRESETS` / `storyline_preset` Rust asset (`airi-dnyh`; 3 non-tautological tests) and provider credential migration helpers `migrate_legacy_provider_credential_keys` / `merge_config_preserving_secrets` with TS alias parity (`airi-s8pl`; 28 tests).
  - `0585ce1a` — `sessions.export` reply bounded below the WS frame cap via `SESSION_EXPORT_ENVELOPE_BYTES`, `SESSION_EXPORT_MAX_DATA_BYTES` and `session_export_reply` (`airi-q0xq`; 319 daemon tests, non-vacuous boundary test).
  - `6debfc42` — parity inventory, data catalog and round-log refresh plus the session-scoped-cues and token-safe-settings ADRs (`airi-i88z`).
- Key closed beads from `airi-8rcd` (parent closed): `airi-i88z`, `airi-y86u`, `airi-dny3`, `airi-x3zq`, `airi-dnyh`, `airi-s8pl`, `airi-q0xq`. Still open at round 9: `airi-hew0` / `airi-5ne3` (app-global shortcut — `airi-5ne3` superseded/landed 2026-11-27 in `12c5c4c7`, round 10) and `airi-1d8l` (test-first TDD adoption from the next wave).
- Verification recorded in `airi-8rcd`: full Flutter suite **736 pass / 736**; `cargo test --workspace --locked` green; fmt, wire-type and golden-fixture drift checks clean on the seven scoped commits (round-9 record: 44 golden fixtures). Retro: 82 subagents logged in `airi-dl69` for round 8 and 80 in `airi-8rcd` for round 9; researchers/implementers and tests/safety reviewers ranked highest (9/10), correctness 7/10, coordinator 7/10 (one rejected dispatch schema).
- Coordinator re-verification in the shared tree (2026-11-26, after other lanes resumed): `export-golden-fixtures --check` still green (44 fixtures). `export-wire-types --check` and `cargo fmt --check` are red only because concurrent out-of-scope lanes added `DiscordStatusReply` to `crates/anima-channel/src/wire.rs` (generated TS not yet regenerated) and an unformatted `crates/anima-core/src/dating_sim.rs`; those owners own the fixes, this docs slice touched neither.
- Docs drift follow-up: `airi-ijfc` added `scripts/tests/audit-doc-citations.mjs`, wired as `pnpm test:doc-citations` in the unit-test CI job. RED run flagged three stale `path:line` anchors to files deleted by the TS cutover (`libs/auth.ts`, `stores/auth.ts`, `use-local-first.ts` in the gate-evidence row); converted to historical prose, then GREEN (54 citations across `docs/feature-parity-checklist.md` and `docs/data-catalog.md`). Symbol names are preferred over bare line numbers in new anchors.

### Round 10 (scan → improve → verify) — 2026-11-27

- Parent: `airi-umzo`. Seven landed commits, each SHA verified with `git log -1`:
  - `12c5c4c7` — app-global, focus-safe settings search shortcut: `SettingsScreen._handleSettingsKey` plus `NavigationShell` key handling and `navigation_tab_activation_refresh_test.dart` (`airi-5ne3`; closes the round-9 open item without hidden-tab focus theft).
  - `2b249cd3` — pure Dart speech `createSpeechAudioCacheKey` / `SpeechAudioCache` and provider-instance helpers `cleanInfix` / `toStorageKey` / `normalizeInstance` / `healInstanceRows` / `listInstances` in `apps/flutter/lib/speech/audio_cache.dart` and `provider_instance.dart` (`airi-rr2l`, `airi-bzu3`; algorithmic cores only — no replay caller, no storage writes).
  - `64a9b88e` — reusable app snackbar helper for Flutter surfaces (`airi-lyx6`).
  - `e1d304a0` — Flutter release build stamps (branch, commit, build time); build plumbing, no state writer.
  - `bbdf37fa` — token-free Discord lifecycle verbs and Amagami-style dating-sim state core: wire-only `DiscordStatusReply` `{running, hasToken}` (`crates/anima-channel/src/wire.rs:288`), ungated `discord.status` plus gated `discord.start` / `discord.stop` (`crates/anima-daemon/src/gateway.rs:2566,2576,2590`) and `DatingSim` / `Variables` (`crates/anima-core/src/dating_sim.rs:15,176`) (`airi-ro6o`, `airi-n712`).
  - `2d16fedb` — doc citation drift auditor + round-9 record: `scripts/tests/audit-doc-citations.mjs` wired as `pnpm test:doc-citations` (`airi-oau`).
  - `74280c6c` — stage-ui regression test pinning `bridgeDaemonSettingsField` behavior (`airi-qutm`; TS reference slice, no daemon or Flutter state change).
- Verification recorded in `airi-umzo`: full Flutter suite **766 pass / 766**; `cargo test --workspace --locked` green; `cargo fmt --check`, wire-type drift and golden-fixture drift checks clean (**45 goldens**, the added one being `discord_status.reply.json` from `bbdf37fa`); doc citations: default scoped gate green (63 citations); `--all-docs` red on 28 out-of-scope anchors tracked in `airi-p5e2`; stage-ui **21 tests + typecheck** green on the `74280c6c` slice. Superseded by round 11 below: **785 tests / 46 goldens**; the extra on-disk golden JSON `chat.cancel.request.json` has no exporter entry, so not a counted golden; covered only by separate transcript tests.
- Docs sync in this round: parity row and data-catalog Discord entry now show the landed token-free verbs; the dating-sim row notes the pure core landed (`airi-n712`) while the daemon verb/consumer gap (`airi-kbp4`) remains; the ADR scope now records the verbs as shipped; data-catalog adds the wire-only `DiscordStatusReply` row and client-local notes for `audio_cache.dart` / `provider_instance.dart`.

### Round 11 (scan → improve → verify) — 2026-11-27

- Parent: `airi-rh2r` (TDD wave 2). 31 dispatched — 24 read-only researchers plus 7 disjoint implementers; shortfall from 100 because only seven genuinely disjoint ready slices existed. Dormant: flutter-chat/memory (stale `airi-362h.5` lease), flutter-stage (wire epoch/outfit cue/mesh ABI decisions), ts-client (reference-only). Seven landed commits, each SHA verified with `git log -1`:
  - `1bcec65c` — dream-state/signals settings console: `MemorySignalsScreen` with sanitized errors, debounced/clamped numeric writes, fresh-document merge and post-save refresh warning; `mem-dream-signals` catalog node and widened destination topology test (`airi-7w0t`; 34/34 scoped tests).
  - `464d8232` — pure Dart parity port of the TS price verbalizer (`integerToWords` / `verbalizePrices`) with BigInt magnitude, out-of-range passthrough and zero-padded cents (`airi-pf3o`; 56 tests, 1 pre-existing skip).
  - `5991bec4` — catalog-to-YAML i18n drift guard covering both quote styles, all-locale duplicate scans, non-empty values and the 31 `settings.pages` keys, plus the English keys (`airi-fxsg`; 5/5 tests and yaml-manager audit).
  - `740b5b5f` — secret-free `CapabilitiesReply` wire DTO registered in specta with a golden fixture, regenerated TS types and `PROTOCOL` unchanged at `airi-channel/1`; additive only, no `capabilities.get` verb (`airi-v97x`; golden/wire checks green).
  - `3ed175ad` — `settings_set` round-trips through typed structs and `merged_section` re-injects only stored undeclared keys, skipping keys the PATCH explicitly nulls; raw-blob regression tests for preservation and null-delete semantics (`airi-9lvm`; `settings_set`/`mcp` suites plus full workspace green).
  - `1856146a` — pure lenient LLM dating-sim choice parser `parse_choices` / `evaluate_parameters` in `dating_sim_choices.rs` with a 0..100 clamp only and TS-vector unit tests (`airi-rhax`; 5/5 tests).
  - `2dde1347` — round-10 parity log, settings projection decision and Discord status docs (`airi-iu9u`; 63 citations / 0 broken).
- Verification recorded in `airi-rh2r`: full Flutter suite **785 pass / 785**; `cargo test --workspace --locked -- --test-threads=1` green with `cargo fmt --check` clean; wire-types current; golden fixtures **46/46**; doc citations **63 checked / 0 broken** (28 out-of-scope `--all-docs` anchors remain `airi-p5e2`); i18n **5/5**. All Must/Should findings fixed and focused re-reviewed clean. Follow-ups left open: `airi-p5e2`, `airi-t8x9`, process beads `airi-imyp` / `airi-tdzw` / `airi-n4fg` / `airi-9l08` / `airi-mwhe` and `airi-1d8l` (TDD tracking); retro filed `airi-d93d` and `airi-bvc1`.

### Round 12 (TS drain wave — Tier 2 / orphan crates) — 2026-12-06

- Commit `5cdc246c` on `main`. Four disjoint writers, one coordinator; matrix in `/tmp/opencode/drain/matrix.md` (paths pairwise-disjoint, zero intersection with a clean `git status`).
- `crates/anima-sync` (1414 LOC, local-FS snapshot transport) and `crates/anima-supervisor` (tray + client process table) deleted. Both had **zero inbound edges**: no `path = "../<crate>"` in any `crates/*/Cargo.toml`, no `anima_sync`/`anima_supervisor` reference in any `.rs` outside their own tree. The `tray-item` workspace dependency was the supervisor's only consumer and went with it; `crates/anima-daemon/src/logging.rs:4` no longer cites a deleted crate; `docs/design-daemon-process-lifecycle.md` §6 rewritten to record the removal; `tray-item` dropped from both `THIRD_PARTY_NOTICES.md` copies.
- `apps/flutter/lib/features/providers/providers_screen.dart` now projects `ProviderInfo.updatedAt` (`crates/anima-channel/src/wire.rs:218-232`), which `providers.list` sends for every row and the tile previously dropped. RED was a real behaviour failure (tile text absent), GREEN is 13/13 in `providers_screen_test.dart`.
- Rejected during the wave: a change that kept an out-of-list provider `kind` selectable. `ProviderKind` is a closed 5-tag kebab-case enum (`crates/anima-store/src/lib.rs:481-495`), so the daemon cannot emit a 6th tag — that was defensive code for an unreachable state and was reverted.
- Doc corrections: `docs/reports/port-audit-2026-12-06.md` orphan count 6 → 5 (`anima-i18n` **is** a `crates/anima-daemon/Cargo.toml:32` dependency, so blocker 6 is an en-key deficit, not an orphan); `docs/reports/ts-disassembly-drain-plan-2026-12-06.md` moves `stores/llm.ts` to Tier 4 (selection is already daemon-owned at `settings/chat-provider`, read by `apps/flutter/lib/features/chat/chat_composer_controller.dart:338`; `llm.ts` is a streaming facade with 34 non-test callers) and re-scopes `stores/provider-catalog.ts` as delete-the-two-`/v2`-pages, since no app links a `/v2/*` route.
- `docs/data-catalog.md`: all 24 `settings/*` rows now carry a real `path:line` Flutter surface or an explicit daemon-only reason, plus a `KEY` manifest (`crates/anima-core/src/settings.rs:198…2324`) and a new §4.23 for the `sessions` / `summaries` storage schemas (`crates/anima-store/src/lib.rs:102-108,125-133`). `docs/feature-parity-checklist.md` rows refreshed with verified anchors.
- Verification: `cargo check --workspace --locked` exit 0; `cargo fmt --check` exit 0; `cargo test --workspace --locked -- --test-threads=1` 68 suites ok; `flutter analyze --no-fatal-infos lib/features/providers` exit 0 (17 pre-existing infos, identical set at HEAD); Flutter provider suite 40 pass; `node scripts/tests/audit-doc-citations.mjs` 77 checked / 0 broken; `pnpm run test:manifest-freshness` clean.
- Pre-existing red, not caused by this wave and left untouched: `pnpm run test:handler-count-drift` fails its first two assertions (gateway.rs has 57 `m.insert` sites / 56 static verb literals, the test still pins 56/55) while its own doc checks already assert the current 57 insertions / 58 verbs. `crates/anima-daemon/src/gateway.rs` is unmodified by this wave. `node scripts/audit-test-catalog.mjs` is also red on 11 stale catalog paths (pre-existing).
- Task-tracker ledger unavailable this round: the embedded tracker database was initialized empty at 21:45 with no issue prefix in its config table, so tracker writes exited "database not initialized". The tracker was not re-initialized (it would overwrite the database); this log entry is the durable record.
