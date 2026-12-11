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

## 2026-12-07 — READ-ONLY audit: stage-web + Electrobun main + eventa.ts (thin-client / daemon boundary)

Scope: `apps/stage-web/src/**`, `apps/stage-tamagotchi/src/main/**`, `.../renderer/pages/**`, `.../shared/eventa.ts`. No edits to code.

- **stage-web is a thin route shell, not a behaviour source.** Every page under `apps/stage-web/src/pages/**` is a re-export of `packages/stage-pages` (e.g. `settings/index.vue:2` → `packages/stage-pages/src/pages/settings/index.vue`) or a thin store-driven view (`settings/characters/index.vue`, `settings/system/index.vue` reads `SETTINGS_CATALOG_ITEMS` from `stage-pages/composables/settings-topology`). Routing is `vue-router/auto-routes` + `vite-plugin-vue-layouts` (`main.ts:17-48`). Behaviour reference for Flutter therefore lives in `packages/stage-pages` + `packages/stage-ui` stores, NOT in `stage-web/src`. stage-web `index.vue` mirrors the tamagotchi stage (BackgroundProvider + WidgetStage + ControlStrip + audio/VAD pipeline).
- **Electrobun main = window manager + native shell; dies with the app.** `main/index.ts` is an injeca DI graph (`boot()` L237-677): window managers (splash/main/stage/caption/chat/settings/customizer/notice/about/devtools/widgets/beat-sync), tray (`app:tray` L357), auto-updater, sensors/vision/mic-toggle (best-effort via `setupOptionalService` L128). `windows/registry.ts` tracks live windows because Electrobun has no `getAllWindows()`/`isDestroyed()`. `rpc/index.ts` reimplements Electron's flat `ipcMain` as per-view `BrowserView.defineRPC` + a fan-out bus (L1-12, 199-211). These are Electrobun-specific and have no daemon/Flutter analogue.
- **Must exist in daemon/Flutter (business logic currently in main):** `services/airi/channel-server` (WS/wss gateway, 6121), `services/airi/mcp-servers`, `services/airi/acp-agents`, `services/airi/plugins`, `services/airi/libp2p`, `services/airi/agentic`, `services/airi/discord`, `services/airi/cloudflare`, `services/airi/onboarding`, `services/airi/widgets` (artistry/comfyui — deprecated). These are the parity surface; Flutter must reach them over the WS gateway, not re-host them.
- **Thin-client rule CONFIRMED.** `channel-server/index.ts:279-320` — `setupServerChannel` calls `getDaemonGatewayStatus()`; if the daemon answers it returns a no-op Server (start/restart/stop warn+ignore, updateConfig forwards only tls/hostname via `applyDaemonGatewayConfig`), never creates the in-app server, never mints/flushes the token, never starts health-check/retry. `getServerChannelConfig`/`applyServerChannelConfig` handlers (L518-565) branch on the same daemon probe. `daemon-gateway.ts:67-108` does `busctl --user --json=short call org.moeru.airi.Daemon1 … GetGatewayConfig`; any failure → `undefined` → in-app fallback (macOS/Windows/de-daemoned Linux). No 6121 bind, no token mint when daemon present.
- **eventa.ts inventory (~120 channels) by domain** (Electron-only window control vs daemon verb candidate): window mgmt (`electronOpenChat/Settings/DevtoolsWindow/Stage*`, `electronWindowClose/Hide/SetAlwaysOnTop`, `electronAppQuit`, `electronStartDraggingWindow`, `electronSetIgnoreMouseEvents`, `electronGetMonitorCount/ResetWindowPositions/ApplySizePreset`, `electronControlStripSyncState`) = Electron-only. splash (`electronSplash*`) = Electron-only boot. caption (`electronCaption*`, `captionFollow*`) = Electron-only window follow. beat-sync (`electronEnsureBeatSync`) = Electron-only. updater (`services:auto-updater`, about window) = Electron-only. onboarding (`electronOnboarding*`) = shell. widgets (`widgets*`) = window mgmt + deprecated artistry. **Daemon-verb candidates:** `electronGet/ApplyServerChannelConfig` (→ GetGatewayConfig/ApplyGatewayConfig, already daemon-backed), `electronMcp*` (→ daemon MCP), `electronAcp*` (→ daemon ACP), `electronPlugin*` (→ daemon plugin host), `i18nGet/SetLocale` (→ daemon settings). `stageThreeRuntimeTrace*`, `electronShowToast*` = renderer/main trace+toast, no daemon verb.
- Pre-existing red noted, not caused by this audit: `pnpm run test:handler-count-drift` (gateway.rs 57 inserts / 56 literals vs test pinning 56/55) and `node scripts/audit-test-catalog.mjs` (11 stale paths).

## Gateway RPC slice audit (read-only, 2026-12-07)
- **Verb inventory:** 57 `m.insert` registrations in `gateway.rs renderer_handlers` (L856-2959) covering 15 domains. Gated (allowActions [+allowRemoteActions non-loopback]): providers.save/delete, settings.set, vault.archive.collect/apply, sessions.media.scrub/import/delete/fork/activate/universe.set, chat.send/cancel, stmm.upsert/rebuild/delete, journal.append/delete, cards.import/create/update/delete/metadata.set/outfits.set, mcp.* (all), discord.start/stop, acp.run/prompt/list_sessions. Ungated reads: core.status, providers.list/models, settings.get, i18n.translate, display-model.resolve, vault.status/secret_key_policy/archive.inspect, chat.history, stmm.list, journal.search, retrieval.status, cards.list/get/metadata, sessions.list/export, mcp.config.get/status, discord.status.
- **Stubs (registered, return Err):** `sessions.auto_title` (L2424-2429, daemon auto-titles after first reply), `acp.list_agents` (L2886-2892, no acp.json registry). No Flutter caller for either.
- **Flutter caller gaps (verb has daemon impl but no apps/flutter/lib caller):** acp.run, acp.prompt, cards.outfits.set, discord.status/start/stop, i18n.translate, mcp.tools_call/call_tool, mcp.test, sessions.activate/fork/universe.set, vault.secret_key_policy. (Discord settings I/O goes via settings.get/set('discord') in modules_screen.dart, not discord.* verbs.)
- **TS owners still holding behaviour:** packages/stage-ui/src/composables/daemon-{rpc,memory,settings,card-metadata}.ts wrap the daemon verbs; stores/{chat,memory-short-term,memory-text-journal,characters,providers,settings,display-models,mcp}.ts own the rest. apps/stage-tamagotchi/src/renderer/stores/tools/builtin/{acp,mcp,text-journal}.ts own tool surfaces (acp still Electron eventa, not daemon RPC).
- **Highest-leverage gateway additions to unblock drains:** (1) sessions.fork/activate/universe.set Flutter callers (verbs exist, T2) — unblocks chat-session lifecycle store; (2) discord.* lifecycle Flutter consumer (verbs exist, T2); (3) acp.run/prompt Flutter consumer + acp.list_agents registry verb (T3→T2) — unblocks acp.ts builtin; (4) cards.outfits.set Flutter consumer (T2) — unblocks modular-outfits; (5) i18n.translate Flutter consumer or retire (T2/T4).
- Pre-existing red (not caused by this audit): handler-count-drift test pins 56/55 vs 57 inserts/56 literals; audit-test-catalog 11 stale paths.
## 2026-12-08 — wave: discord token-safe, speech bridge, memory eager + journal embeddings

- Commits: `ae6cf340` (wave 1: discord token-safe, speech bridge, memory eager), `48a8c17` (journal embeddings).
- Gate results: cargo store 40 pass; memory_ui 20 pass; wire-types pass; boundary pass; cards 22/2 (2 pre-existing RED).
- Checklist: discord/speech/memory rows updated with commit SHAs; Tier-3 lifetime unowned; card re-scope pending.

### 2026-12-08 — STMM real summarization wave

- Lanes green: core bucketing (short_term 11 pass) `78410496`; gateway rebuild w/ counts reply (stmm 12 pass) `1429d8bd`; TS orchestration (memory-short-term 8 pass, local fallback retained) `aa1bf116`; Flutter display (38 pass, 1 pre-existing analyze info) `6fdc7a79`; test-env log `30ed6bdc`.
- Incident: lane2-gateway ran cross-lane `git checkout --`, wiping lanes 1/3/4; quarantined+killed. Lanes 1/4 restored (`/tmp/st.rs`, verified hunks), lane 3 re-applied, gateway deduped to core helper. Standing rule: workers never run checkout/restore/reset/stash/clean — briefs carry the ban.
- Sharpshooter memory backend undiscoverable (bounded repo+binary search, no hit); memory steps skipped, lessons live in wave log only.

### 2026-12-08 — card CRUD repoint wave

- airi-card.ts add/update/remove now call daemon cards.create/update/delete (cache-first IndexedDB, id reconcile, local retained on failure); gates: airi-card.test.ts 26 pass, typecheck exit 0. Plan: /tmp/cards-wave-plan.md; inventory: /tmp/tier2-inventory.md.
 - Git guardian active in harness: no cross-lane checkout incidents this wave.

## 2026-12-08 — UST-alignment + sessions gap-closer wave

- Commit: 639e36b6 (UST nested-quantifier ReDoS guard converged TS↔Flutter; sessions autoTitle + universe.set client methods, screen actions, tests).
- 8-lane audit verdicts: cards PARITY/no-wipe; stmm PARITY/no-wipe; discord PARITY-renderer/no-wipe; sessions GAP→closed-Flutter-side; journal GAP; providers PARITY/no-wipe; speech GAP→closed; misc 5 PARITY/6 GAP.
- Overall wipe verdict: NOTHING wipe-safe.
- Per-lane gates: stage-ui speech.test.ts 20 pass; flutter speech_tts_runtime 7 pass + daemon_client 61 pass + sessions_ui pass; stage-ui typecheck exit 0; flutter analyze 3 pre-existing infos (curly_braces, deprecated_member_use), no new errors/warnings.
- Git guardian active in harness: no cross-lane checkout incidents this wave.

## 2026-12-08 — journal scoping wave

- Commit: `bddcf4cda5` (feat(journal): scope entries by character/universe end to end). Store columns + migration, core `*_scoped` variants, gateway verb scoping, TS passthrough, Flutter UI + client, docs contract.
- Gates (all green): cargo test -p anima-store (40 + 4 scoping); cargo test -p anima-core --lib memory::journal (4); cargo test -p anima-daemon --locked --bin anima-daemon journal (4); vitest memory-text-journal.test.ts (23); flutter test journal_scope_test.dart (3); stage-ui typecheck exit 0; flutter analyze (0 issues after brace fix); rustfmt --check on 4 owned .rs (exit 0).
- Frozen contract: `journal.append`/`journal.search` accept optional `character_id`/`universe_id`; null scopes are legacy/unfiltered; scoped search filters by both when non-null. TS local-cache removal waits for a same-commit green triple (store+core+daemon) — do not remove local cache until all three green in one commit.
- Wipe-safety: NOT wipe-safe; TS local cache retained (removal gated on green triple above).

### 2026-12-08 — sizing audit (8 verdicts, all wipe-unsafe)

- size-stmm: wipe-unsafe — blockers: daemon STMM rebuild path still local-fallback dependent; wipe would drop uncommitted daily summaries.
- size-strip: wipe-unsafe — blockers: Control Strip state persisted in client; daemon has no equivalent surface.
- size-echo: wipe-unsafe — blockers: Echo Chips anchors stored client-side; no daemon round-trip.
- size-providers: wipe-unsafe — blockers: provider accounts live in providersRepo/local; daemon has no provider CRUD parity.
- size-dating: wipe-unsafe — blockers: dating-sim mood/intimacy state is client-local; no daemon authority.
- size-lifetime: wipe-unsafe — blockers: lifetime artifacts provisioning state local; daemon resume not implemented.
- size-discord: wipe-unsafe — blockers: discord bot token/config still client-owned; daemon has partial verbs only.
- size-mcp-2: wipe-unsafe — blockers: mcp server registry still loaded from client mcp.json; daemon only proxies tools.

### 2026-12-08 — wave-2 daemon verbs + Flutter callers

- Commit: `7c63525b6de130cc76dca503fbaa88d7ab479e81` (feat(parity): wave-2 daemon verbs + Flutter callers for stmm/dating/echo/providers).
- Per-lane summary: J6 prior + wave-1 9 implement + 11 reports + wave-2 3. 9 new gateway verbs: stmm.rebuild_today/ensure_yesterday, dating_sim.get/set/evaluate/generate_choices (generate_choices deterministic no-LLM fallback, documented), echo.upsert/list/delete. Providers instance model end to end (store columns, wire types, core fns, Flutter instance UI, regenerated TS types). TS authority flips: journal delete mirror-only cache, compaction daemon-first rebuild (fallbacks intact). Flutter: MCP config-set editor (write-only secrets), strip catalog, customizer browser, STMM actions. mcp.call_tool alias removed; drift/docs reconciled.
- Review verdicts: J6 APPROVE; Strip APPROVE; Customizer APPROVE-WITH-FIX (fixed); Compaction APPROVE; MCP APPROVE; Store APPROVE; F-client REJECT-then-APPROVE; R-core APPROVE; W2-flutter APPROVE-WITH-FIX (fixed); W2-gateway REJECT-then-APPROVE.
- Gates (all green): cargo test -p anima-daemon --locked --bin anima-daemon (251 pass); cargo test -p anima-core --locked (293 pass); cargo test -p anima-store --locked (4 pass); cargo test -p anima-channel --locked (1 pass); rustfmt --edition 2024 --check on touched .rs (exit 0); node scripts/tests/handler-count-drift.test.mjs (9/9); node scripts/tests/audit-doc-citations.mjs (78/0 broken); pnpm check:wire-types (up to date); pnpm -F @proj-anima/stage-ui typecheck (exit 0); vitest memory-text-journal.test.ts + compaction.test.ts (33 pass); flutter test touched (All tests passed); flutter analyze touched lib (info only, no errors).
- Deferred: TS thin-client migrations per rep plans; generate_choices real LLM wiring; echo Flutter UI.

### 2026-12-09 — MAGA wave 0+1: journal daemon-first cache removal, STMM callsites, docs recon

- Commit: `e0e5153f` (feat(parity): MAGA wave 0+1 — journal daemon-first cache removal, STMM callsites, docs recon).
- Per-lane summary:
  - Lane H (memory-text-journal): daemon-present local-cache writes dropped — create/delete via daemon, mirror from reads, no-resurrection filter; offline persist unchanged. memory-text-journal.test.ts 27 pass.
  - Lane G (memory-short-term): calls stmm.rebuild_today/ensure_yesterday daemon-first; rebuildFromHistory untouched. memory-short-term.daemon.test.ts 8 pass.
  - Lanes A + Afix: parity checklist/catalog reconciled (mcp.tools_call name, config.set caller, discord lifecycle, STMM/journal landed states). audit-doc-citations 78/0 broken.
  - Design Lane J: retag scoping (summaries+embeddings columns lane, echo universe lane).
  - Design Lane K: keep-deterministic generate_choices.
- Review verdicts: G APPROVE; H APPROVE; A APPROVE-WITH-FIX → fixed.
- Gates (all green): pnpm -F @proj-anima/stage-ui typecheck (exit 0); vitest memory-text-journal.test.ts (27 pass); vitest memory-short-term.daemon.test.ts (8 pass); node scripts/tests/audit-doc-citations.mjs (78 citations, 0 broken).
- Deferred follow-ups: retag lanes (summaries+embeddings columns, echo universe); generate_choices LLM wiring on first consumer; Waves 2-4 (MCP/Discord/echo/sessions/dating/providers).

### 2026-12-09 — MAGA deletion batch 1

- Commit: `965e4ce30141657854a1d8b8d6309f9979892104` (feat(parity): MAGA first wholesale TS deletions).
- Files (5): D packages/stage-ui/src/stores/chat/state.ts; D packages/stage-ui/src/stores/providers/registry/metadata.test.ts; D packages/stage-ui/src/stores/providers/registry/metadata.ts; M packages/stage-ui/src/stores/settings/daemon-bridged.test.ts; D packages/stage-ui/src/stores/settings/mmd.ts.
- Gates (all green): pnpm -F @proj-anima/stage-ui typecheck (exit 0); npx vitest run packages/stage-ui/src/stores/settings/daemon-bridged.test.ts (13/13 pass).
- Pointer: /tmp/deletion-map.md (DELETE-READY stores).

### 2026-12-09 — MAGA retrospective: nested delegation doctrine

- Swarm retro: 50-worker deletion-mapping wave, 15-min wall, 1,926 tool-calls (58% grep), 3 DELETE-READY / 166 BLOCKED, evidence /tmp/retro-evidence.md.
- Doctrine: AGENTS.md §§11.10–11.13 (nested coordinator > lane-lead > worker, frozen evidence pipeline, ruling escrow, deadlines/stragglers/failure budget). Write waves keep max 5 concurrent editing lanes, coordinator sole committer; read-only/audit fan-out exempt.
- Design: docs/autonomous-parity/nested-delegation.md (726-line proposal, committed verbatim).
- Target: ≤20-min wall for ~310-file waves at ~100 agents.

### 2026-12-09 — Wave-2 nested swarm closed: 97-file gap map + second wholesale deletion batch
- Swarm: 8 lane leads + 48 workers + Phase-0 builder = 57 agents, nested coordinator>lead>worker per docs/autonomous-parity/nested-delegation.md. Frozen evidence /tmp/wave2-frozen-evidence.json sha256 92e35af96679c7d337c8da4d99565c76f9be6d3ed945859912a9de88e50671bd (74 verbs, 2404-file universe, 166 slices), escrow /tmp/wave2-rulings.jsonl R-001..R-016 (R-013 gate-retirement, R-014 director-archive, R-015 mcp-legacy-drop, R-010a consciousness count 64 not ~35), matrix /tmp/wave2-matrix.md v2 (97 working + 69 HOLD).
- Admissions: 8/8 lane handoffs (/tmp/wave2-handoffs/*/_lane.jsonl, all self-describing with trailing gate JSON). 2 DROP-READY (cadence-delivery R-007, startup-resources R-008; coordinator personally re-verified slices: prod=[] resp. barrel-only) + 4 TRIM-READY (constants R-012 2 keys, intrusion-staging R-011 1 symbol, artistry-template R-009 ComfyUI trio, consciousness R-010 2 watches; R-010 trim confirmed at L7 admission). 91 BLOCKED with per-file unblock specs. partial-coverage accepted as R-006 gap value (converters, discord, display-models). Blob erratum recorded: settings_sections flutter=[] wrong for spine/live2d/stage-model (real editors in avatar_model_settings_editor.dart) — no re-freeze, next Phase-0 fixes the probe.
- Coverage plan (Flutter-heavy): settings four blocked solely by settings/index.ts retirement (62 importers) — live2d/spine have full Flutter editors; providers.ts deletes last; mcp chain order web-client→web-config→bridge→CRUD; dating-sim first screen calls datingSimGet; echo UI; speech allowlist admission (6 ids) or explicit DROP rulings; event-log producers→wrapper.
- Batch: 11 paths +1/-1452, typecheck EXIT 0, vitests 53/53 (artistry-template+consciousness 29, intrusions 24). Reviewer wave2-rev-del2 APPROVE. Non-blocking later hygiene: 3 vacuous kept tests in consciousness.test.ts, stale artistry-template describe title.

## Wave-3 closeout — 12/12 lanes admitted, gap map + implementer-ready specs (2026-12-09)
- Census: 164 non-test stores (69 HOLD + 95 live mapped). All 12 lanes: A1 12, A2 12, A3 11, A4 11, A5 11, A6 12 (69 HOLD files, all BLOCKED/live-consumers/high) + B1 V-01..V-08 + B2 V-09..V-17 + B3 V-18..V-32 + C1 F-01..F-05 + C2 F-06..F-10 + C3 F-11..F-14.
- Result: 0 READY/DROP/TRIM across 95 live files — nothing wipe-safe this wave. Every file has live consumers; unblock = daemon verbs + Flutter callers per coverage plan.
- Coverage plan (ordered): (1) cheapest daemon win: V-16 acp.list_agents (sole implemented:false verb, Err stub; flip gateway.rs:7333 test); (2) providers spine V-01..V-08 + F-14 extend-screen (C3-w4: list/save/delete/models already feature-covered); (3) chat pipeline V-20 chat.context + F-09 (port 5 context providers + scenes/datetime payloads); (4) audio V-22 + V-05/V-06/V-07 speech/STT + F-04/F-05; (5) vision V-21 + F-10 (needs verb first); (6) memory/journal V-09/V-10/V-11 + lifetime merge (R-019); (7) agentic V-18/V-19 + F-11 (companion needs V-19+V-26 per R-024); (8) sync/embassy/cloud V-23..V-26/V-29 + F-12 (scopes per R-017/R-018); (9) stage/gaming/plugin V-27/V-28/V-30/V-31/V-32 + F-13 (scopes per R-017/R-020/R-023/R-025); (10) settings 4 true gaps per R-021.
- Adjudications: R-016 (escrow collision note) .. R-026 appended to wave3-evidence/rulings.jsonl. F-08 net-14 stale. B2 w10 split dropped by design (R-022).
- Stability (flattened 119 agents: 12 leads + 107 workers (C1's 5 specs lead-executed after spawn-block; 107 worker files on disk); honest count vs 150 aspirational): worker turns ~25s..16m, leads 12..41m; 1 failure class (A2 lead omp fan-out hit 409 concurrency limit, 7 lost, sequential retry recovered within budget); 0 SIGTERMs (vs Wave-2 900s kill); 0 deadline stragglers (only by-design B2-w10 provisional); rolling concurrency ~40-60, host held. Frozen sha verified by 12/12 leads. Evidence durable in docs/autonomous-parity/wave3-evidence/ (committed).

## wave4b commit — daemon-first providers legs + engine UI coverage (2026-12-10)
- feat(stage-ui,flutter): wave4b daemon-first providers legs + engine UI coverage — daemon-first seam + secret-safe strip/ingest, restored fallbacks, Flutter V-01..V-05/V-08 legs; reviewer APPROVE.
- Gates: vitest @proj-anima/stage-ui src/stores/providers 26 files / 239 tests passed; typecheck only the 6 pre-existing errors in runtime/models.ts + runtime/models.test.ts (files untouched); flutter test providers_engine + speech_engine_status + providers_screen +24 all passed; flutter analyze touched Dart dirs 0 errors (18 info).
- Note: registry/local-engines.ts carries no diff in this wave (verified git diff HEAD empty); providers_screen_test.dart is tracked unmodified and gate-only.
- 2026-12-10 purge batch v1: commit 8f252e5a (units A-D, 55 deletions + 6 barrel strips, 5 empty barrels deleted)
- Holds/deviations: none held out (settings-general-fields deleted despite tamagotchi sole import per R-031; providers advanced/basic deleted despite container-story import, story left dangling); gates RED beyond 6 pre-existing (stage-ui 67 = 6+61 missing-export, ui 5)
- Docs: R-027..R-033 appended to wave5 rulings.jsonl; matrix stale prose flipped to providers_engine feat2
- Next: coordinator decision on 61 live-consumer errors (migrate consumers or revert kit deletions); no push
- 2026-12-10 purge restore: commit 11e76311d818c77906665b8c93399b9d7d05762c (51 files: 50 Unit B/C kit leaves + barrels restored; Units A/D + history.story deletions stand)
- Cause: importer chain through @proj-anima/ui package barrel not walked; 61 typecheck errors in batch v1 8f252e5a; rule R-034 added.
- Gates: stage-ui typecheck only 6 pre-existing (models.ts 3xTS2304 Ref, models.test.ts 3xTS7006); @proj-anima/ui typecheck 0 errors.
- Next: top-down kit sequencing (barrels die last, end-consumer set empty before any leaf deletion); no push
- 2026-12-10 purge batch v2: commits 5f539552f5 + export fix 0e5ece4646 (9 paths: 7 deletions + 2 barrel-line strips)
- Deleted: ui select/option.vue, range/color-hue-range.vue, range/round-range.vue, stage-ui range color-hue-range.story.vue + round-range.story.vue, stage-layouts ViewControls/Inputs.vue + index.ts; strips in ui range/index.ts + select/index.ts; 0e5ece4646 removes dangling ViewControls export from stage-layouts package.json
- Gates: @proj-anima/ui typecheck 0 errors; @proj-anima/stage-ui typecheck 6 pre-existing errors only
- Next: matrix Deleted ledger now carries v2 entries; no push
- 2026-12-10 purge batch v3: commit eef695fd (66 files: 62 stage-pages settings + 3 stage-web settings + 1 stage-layouts)
- Holds/ghosts: 13 coordinator holds excluded (artistry x5, motion x2, vision/index, system1 x2, transcription/browser-web-speech-api, speech/app-local-audio-speech, cloud/local-fs); 3 ghosts skipped absent on disk (developer.vue, v2/settings.vue, v2/settings/index.vue)
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; stage-pages/stage-web/stage-layouts typecheck pre-existing errors only, no new errors from this deletion set
- Next: matrix Deleted ledger carries v3 entries and Owned lists struck; holds await per-group ruling; no push
- 2026-12-10 purge batch v4: commit 8b21aa55 (5 files) + follow-up 81a0e0c9 (strip dialogs/index.ts:3, delete audio-input barrel+dir)
- Deleted: AudioWaveform.vue, devtools/audio-record.vue, audio-spectrum.story.vue, hearing-config-dialog.vue, hearing-config.vue
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; web+pages pre-existing-only
- Next: matrix Deleted ledger carries v4 entries and Owned lists struck; no push
- 2026-12-10 purge batch v5: commits 6186f22b (114 files), 589c00fd (setup trio, 4 paths incl. setup.ts strip), b352272c (4 tag drops)
- Groups: 53 stories, 24 components, 22 devtools+cluster, 18 playground/orphans, 3 trio, 4 tag-lines; full list: git show --stat 6186f22b
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; web+pages pre-existing-only
- Next: matrix Deleted ledger carries v5/trio/tag entries and Owned lists struck; no push
- 2026-12-10 purge batch v6: commit 4d48c075 (8 files: artistry comfyui/index/nanobanana/pollinations/replicate + vision/index + speech/app-local-audio-speech + transcription/browser-web-speech-api)
- Holds: motion/flowmdm.vue, motion/index.vue, system1/[providerId].vue, system1/laya-local.vue, cloud/local-fs.vue stay in Owned (5 holds)
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; stage-pages/stage-web/stage-layouts typecheck pre-existing-only
- Next: matrix Deleted ledger carries v6 entry and Owned lists struck; no push
- 2026-12-10 purge batch v7: commit e89fb7ec (34 files: freed dialogs/modals/topology; see matrix Deleted ledger for groups + brief-group-sum discrepancy vs git show --stat)
- Groups (brief): characters 2, layouts 4, topology 6, airi-card dialogs 6, vault modals 3, settings pages 3, v2 pair 2, audio-studio 1, provider stories 4, misc 2; discrepancy noted in matrix.md (brief sums 33; home.vue ungrouped, context-flow-entry-card double-described)
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; stage-pages/stage-web/stage-layouts typecheck pre-existing-only
- Next: matrix Deleted ledger carries v7 entry and Owned lists struck; no push
- 2026-12-10 purge batch v8: commit 0194a93f (16 files: 8 stage-ui + 8 ui leaves; misc closure READYs)
- Groups: gadgets/threshold-meter, menu/voice-card, misc/error-container, modules/MessagingDiscord, physics/cursor-floating, dialogs/about-dialog, validation-details dialog, PoppinText.web; animationsx2, fieldx2 (FieldWithEndcap, field-key-values), radio, input-file + input-key-value cluster, skeleton; brief said 7+9, actual 8+8 (PoppinText.web is stage-ui), total 16
- Barrel surgery: 10 live-barrel strips; 3 emptied barrels deleted + parent strips (dialogs/about, dialogs/validation-details, ui form/radio); cluster atomic (field-key-values + input-key-value; input-file, BasicInputFile sibling untouched)
- Gates: stage-ui typecheck 6 pre-existing only; @proj-anima/ui typecheck 0; matrix Deleted ledger carries v8 entry and Owned lists struck; no push
- 2026-12-11 wave-6 speech: `707eee51` feat(flutter): speech playground screen (synthesize/transcribe feature caller) (2 files: speech_playground_screen.dart + navigation_shell route, Speech dest 6)
- R-005 flip: speech.synthesize/stt.transcribe feature=0→feature (file-pick WAV, no mic rewiring)
- Gates: flutter analyze both files 0 errors (3 pre-existing infos); flutter test speech_engine_status+navigation_tab_activation_refresh 8/8 pass; no screen widget test yet
- 2026-12-11 wave-6 daemon: `d4f65c24` feat(daemon): wave-6 gap verbs (gaming, twitter, live2d-magic, display-model.list, stickers, backup section)
- MIXED COMMIT: 6 owned Rust/generated-TS paths swept 7 pre-staged caption-lane paths (6 Flutter + RendererStage.vue), verified byte-identical by caption lane; verbs gaming.ping, display-model.list, stickers.list/get/put/delete; store schema v10
- Gates: cargo check touched crates Finished (2 pre-existing warnings); wire-types drift --check ok; core 121/channel 293/store-lib 40 pass; journal_scoping.rs:97 (outside lane) sole failure → fixed by fdc210e3
- 2026-12-11 fix: `fdc210e3` fix(parity): journal_scoping schema version 10 (brief cited fdc210e9 — nonexistent SHA; actual fdc210e3, 1 file journal_scoping.rs assert 9→10)
- Gates: scoped store test pin updated; no other paths in commit
- 2026-12-11 wave-6 caption TS drops: `9de4ccb2` feat(parity): wave-6 TS drops — HeadTetheredCaption.vue + beat-sync settings page (2 deletions, pre-reboot)
- Flutter caption leg rode d4f65c24 (7 paths byte-identical, zero delta — nothing re-committed); head-pose anchor client-local optional, no fabricated pose
- Gates: flutter analyze 4 files 0 errors; stage_parity_test 26/26; stage-ui typecheck 6 pre-existing only; stage-pages pre-existing only (stage_caption_overlay_test load blocked by other-lane uncommitted avatar editor break)
- 2026-12-11 wave-6 modules: `e1353773` feat(flutter): wave-6 factorio/twitter/live2d-magic sections (2 files, +547/−36)
- Gates: flutter analyze both 0 errors (1 pre-existing info); avatar_model_settings_editor_test 3/3; combined modules run 35 pass/2 fail = only the pre-existing load-count pins 6 (intended, fixed by e930dbbb)
- 2026-12-11 test pin: `e930dbbb` test(flutter): modules load-count pin 6 to 7 (factorio section) (1 file, both assertions :194/:288 count settingsGet per section, 7 incl factorio)
- Gates: flutter test test/modules_screen_test.dart 13/13 All tests passed
- 2026-12-11 wave-6 flutter2: `d70b6804` feat(flutter): wave-6 models + stickers screens (7 files, +1578/0: daemon_client wrappers displayModelList/stickers*, 4 new screens, catalog routes)
- Gates: flutter analyze 7 files 0 errors (6 pre-existing infos); closest tests 79 pass/3 fail — same 3 reproduce at HEAD (pre-existing, no new failures); throwaway smoke 5/5 green then deleted
- 2026-12-11 purge v9: `340595a5` feat(parity): purge batch v9 — wave-6 unblocked leaves + v3 picker repoint (9 paths, +1/−1437)
- 5 deletions (magic-settings, import-hub, sticker-manager+sticker-upload-dialog pair, speech-playground) + 2 barrel strips (providers/index.ts:13, stickers/index.ts:1) + SettingsQuickAccess strip; variance: step-consciousness v2→v3 picker repoint rode this commit, not separate
- HOLD model-assignment-modal.vue (live importer model-settings/index.vue:16,312-324; closureF ends-∅ overturned); onboarding-dialog+v2/** now tam-only (terminal wave); stickers.ts/sticker-stack+widget/hearing.ts named-gap holds (placement rendering, bg-removal cutout, live mic/VAD)
- Gates: staged set == expected 9; stage-ui typecheck 6 pre-existing only; stage-pages pre-existing only; post-change grep zero references to deleted .vue; matrix Deleted ledger carries v9 + holds, pins 756f0878 untouched; no push
- 2026-12-11 repoint emotions: `f28fcb6d` feat(parity): repoint emotions/explore ends, drop pages (3 paths: emotions.vue deleted; ActingSubTabCues+ModelCustomizer repoints)
- HOLD explore.vue+DiscoverCarousel (sole push end was model-settings/index.vue, struck by v10; page live via model-selector foundry/guided/tabs, R-041); tam dead-route note chat_rehearsal.vue:644
- Gates: stage-ui typecheck 6 pre-existing only, stage-pages pre-existing-only; no push
- 2026-12-11 repoint X/gaming: `6b3f26cf` feat(parity): repoint X/twitter + gaming onto daemon sections (15 paths: 7 deletes twitter.ts/gaming-factorio.ts/factory/X.vue/GamingFactorio.vue/x.vue/gaming page + 2 test deletes, use-data-maintenance resets, use-modules-list strip approved dead file, barrel/test strips)
- Residue GamingModuleSettings.vue flagged (deleted by 695b3d0b); catalog lines reported to follow-up
- Gates: stage-ui typecheck 6 pre-existing only; stage-pages 4 pre-existing; one pre-existing persona-prompt failure at HEAD untouched; no push
- 2026-12-11 catalog sweep: `695b3d0b` chore(parity): sweep dead catalog entries (3 paths, 508 deletions: settings-catalog 29 entries + topology fixtures 3 + GamingModuleSettings.vue delete, R-002 probed)
- HOLD explore catalog entry (page live on disk); hub order models/modules/providers/system/docs
- Gates: stage-ui 6 pre-existing, stage-pages 4 pre-existing, none in touched files; no push
- 2026-12-11 speech repoint: `c435107e` feat(parity): repoint speech store ends (2 paths: App.vue/main.ts debug bridge dropped, −5 lines)
- STORE HELD speech.ts: 3 named gaps — no TS synthesis caller, voice-listing, playback semantics (ControlStripHost live TTS, UST/settings-sync no daemon replacement wired)
- Gates: stage-ui typecheck 6 pre-existing only; speech.test.ts + use-data-maintenance.test.ts pass; no push
- 2026-12-11 topology pins: `9e7c7f17` test(parity): topology pins after catalog sweep (1 path topology.test.ts: counts 27/26/24→24/23/21 verified actuals, mod-consciousness absence asserted)
- Gates: topology test 32/32 green; no push
- 2026-12-11 purge v10: `3f8ab49a` feat(parity): purge batch v10 — model-settings domino (6 paths, 1430 deletions: model-settings/index.vue + model-assignment modal+barrel + SettingsQuickAccess deleted, dialogs/index.ts + model-settings/index.ts strips)
- Domino: modal's sole importer index.vue died same commit (supersedes v9 HOLD); model-selector.vue/DiscoverCarousel HELD (R-041); sticker/hearing BLOCKEDs unchanged
- Gates: staged-set check; stage-ui 6 pre-existing only, stage-pages pre-existing-only; no push
- 2026-12-11 wave-7 freeze: `5de92353` chore(parity): wave-7 phase-0 freeze + remap (blob `a9d4a8d0…`, census 484 = 162 TS + 322 Vue, delta -19; READY 45 / REPOINT 35 / BLOCKED 399 / tam 5 / ghost 6)
- Pins/blob verified against sidecar; no duplicate header update; no push
- 2026-12-11 purge v11: `352e4896` feat(parity): purge batch v11 — quartet, topology cascade, configurator, whisper move (18 paths: 13 deletes struck + whisper-loader v2→v3 with 3 import repoints incl. v2 step-1-hearing)
- Post-v11: v2 tree tam-only (terminal wave); markdown-stress BLOCKED under R-017 (no DROP ruling, coordinator decision); matrix ledger carries freeze-7 + v11; no push
- 2026-12-11 purge v12: `389cb906` feat(parity): purge batch v12 — orphaned airi-card/devtools leaves (5 deletes: DeleteCardDialog, FieldAiGeneratorModal, TabLoadingPlaceholder, context-flow-preview, context-flow-spark-notify; no strips; brief said 6, enumerated 5 — correction in matrix)
- Holds (32-walk adjudication): v3 art-preview-modal/comfyui-workflow-modal/step-screen BLOCKED (capability review queued, no DROP ruling); layouts/plain.vue HELD (closureD tam-scope vs closureI ready); IndicatorMicVolume + MicroAppCatalog BLOCKED (prior standing)
- Gates: stage-ui typecheck 6 pre-existing only; stage-pages pre-existing-only; matrix Deleted ledger carries v12 + holds, pins/blob untouched; no push
- 2026-12-11 rulings escrow: R-042/R-043 DROP v3 art-preview-modal/comfyui-workflow-modal + step-screen.vue file-only (screenWatcher draft fields + setSensory/setScreen setters retained); Q1 plain.vue stays BLOCKED live-consumers (7 tamagotchi YAML route blocks resolve via layoutsDirs basename; closureI's definePageMeta-only search missed them — method lesson)
- 2026-12-11 purge v13: `55454ee8` feat(parity): purge batch v13 — deprecated art modals + unwired step (3 deletes struck: art-preview-modal, comfyui-workflow-modal per R-042; step-screen file-only per R-043, draft fields/setters retained; verified diff-filter=D exact, no mismatch)
- Gates: stage-ui typecheck 6 pre-existing only; matrix Deleted ledger carries v13, pins/blob untouched; no push
- 2026-12-11 STT leg: `f5435edd` feat(parity): daemon STT one-shot leg (whisper-local provider daemon-first onto stt.transcribe, local Whisper fallback; 2 paths incl. new tests; 0 new verbs by design)
- Gates: scoped vitest 27 green; stage-ui typecheck 6 pre-existing only; no push
- 2026-12-11 host swap: `bbeedc39` feat(parity): daemon transport in speech host path (ControlStripHost.vue only, +32/−5; helper integration verified post-landing)
- Gates: host + helper tests pass; stage-ui typecheck 6 pre-existing only; no push
- 2026-12-11 transport seam: `60e61d4d` feat(parity): daemon speech transport seam (daemon-rpc timeout/signal + daemon-speech helper + speech() branch; 5 paths, 13 new tests; 0 new verbs by design)
- Speech seam END-TO-END (transport+host+STT): speech.ts + ~33 BLOCKED-B → EVALUABLE (not deletable yet, per-file verify-by-read pending; remote/OpenAI-compatible ~15 eligible pending walks, local-WASM ~12 stay BLOCKED, speech.ts retained thin client)
- Gates: scoped suites 59/59 green; stage-ui typecheck 6 pre-existing only; no push
- 2026-12-11 repoint slice: `3493a825` — elevenlabs native extra/SSML forwarding + MiniMax daemon-first/SSE fallback LANDED (no tradeoff lost); elevenlabs list-models snapshot HELD-closed (coordinator ruling: permanent offline baseline)
- closureJ: 14 remote-family → 0 READY / 3 repointed-or-held / 11 BLOCKED named gaps; no Owned strikes, pins/blob untouched
- Gates: scoped tests 36 green; stage-ui typecheck 6 pre-existing only; no push
- 2026-12-11 Wave-9 probe notes: foundry/guided KEEP-DEFERRED (R-041 stands — live tray entry to guided route, R-033 flow-parity unmet, tabs/modals are index-orphans not dependents); layouts trio NOT deletable (shared default is web implicit fallback, shared stage used by web index.vue — vendor-first or drop row); FlowMDM utils HELD (text-to-motion.ts live imports, needs motion ruling)
- 2026-12-11 registry picker: `021f4c0b` feat(parity): providers registry picker (4 paths: providers_engine.dart providersRegistry() wrapper + providers_screen.dart on-demand Browse picker + 2 tests)
- Picker: no boot fetch, chat rows only (speech/transcription rows correctly excluded), pick prefills id/baseUrl + save kind, credential fields as hint; sanitized error + recovery
- Gates: 27 green; analyze 0 errors; post-commit inspection clean (providers_engine.dart diff empty — no restore needed); no push
- 2026-12-11 purge v14 HOLD (no commit): R-036 verified in escrow; 17/18 files probe-clean; ROOT LIVES via `apps/stage-tamagotchi/src/renderer/pages/onboarding.vue:3,34` named barrel chain → whole tree deferred to terminal tamagotchi wave R-031
- Re-dispatch correction: `onboarding/index.ts` strip is lines 1+3 (`OnboardingDialog` + `export * from './v2'`); barrel file stays on types+v3 (lines 2+4)
- Coordinator decision: NO tam-shell edits in purge lanes; v14 re-rides the terminal wave; no Owned strikes, no strip applied; no push
- 2026-12-11 hearing leg: `b5dde2f0` feat(parity): hearing recording leg daemon-first (2 paths: `hearing-speech-input-pipeline.ts` + new `hearing-pipeline-daemon.test.ts`; whisper-local gated, live path untouched)
- Gates (per landing): 3 new + 4/6 neighbor green; NOT-MINE pre-existing — `modules/index.test.ts` 1 failure + barrel `buildPersonaPrompt`/`joinPersonaPrompt` leak, flagged for later; no push
- 2026-12-11 text-journal tool: `a6da2920` feat(parity): text-journal tool daemon-direct (2 paths: `tools/text-journal.ts` + test; dispatch shape unchanged) + `66097115` fix(parity): repoint text-journal chat test mocks (1 path: `chat/text-journal-tool.test.ts`)
- Gates (per landing): 17/17 green; neighbor repoint 34/34 both suites; no push
- 2026-12-11 B3 probe outcome: corrected identity — `memory-text-journal` needs-more (persist/vector/moment-generation gaps); `memory-short-term` needs-more (STMM scoping + `searchBlocks`/`summarizeBucket`); text-journal repointable-now DONE. Queue pending (NOT minted): STMM scoping ruling with sessions migration (R-046 bundle)
- 2026-12-11 B2 stickers wire ext: `235414af` feat(parity): sticker metadata wire ext (3 paths: `wire.rs` `StickerInfo`/`StickerPutRequest` + optional `label`/`character_id`/`mime_type` with omit-when-None serde test, `core.rs` put echoes / list still `None`, generated TS regen in-commit)
- Gates (per landing): cargo check clean (2 pre-existing warnings), export-check ok, channel tests pass; no push
- 2026-12-11 B2 stickers Flutter overlay: `c6d54cfaa1` feat(parity): sticker stage overlay (4 paths: ephemeral `StickerPlacement` model + `Positioned` overlay stack spawned via daemon `stickers.list`/`get` with drag + 2s expiry sweep mirroring TS `stickers.ts:571`, `stage_screen.dart` hookup, 8 tests)
- Gates (per landing): 8 new + 70 adjacent green, analyze 0 errors; no push
- 2026-12-11 B2 stickers TS mirror: `e10b4824` feat(parity): stickers store daemon-backed (2 paths: `stickers.ts` local-authoritative + daemon best-effort `stickers.put`/`delete` mirrors incl. rename/delete and `getStickerUrl` fallthrough to daemon `stickers.get`; `stickers.test.ts` +8 daemon-mirror cases)
- HELD (not faked): list-metadata — daemon `stickers.list` returns `None` for the new fields (`put` echoes, does not persist), local `libraryMetadata` stays source; context provider HELD — `createStickersContext` sync + no `characterId` on list rows, needs async caller change + store lane. Stack/widget still mounted in Vue (`RendererStage.vue:565` `StickerStack`, widget inside stack) — Flutter overlay does not retire them yet; `airi-card` (`addSticker` at `airi-card.ts:611-627`) inherits the mirror with no edit. Gates: `stickers.test.ts` 22 passed, `context-providers.test.ts` 13 passed, stage-ui typecheck 6 pre-existing only; no push
- Wire-only boundary accepted this wave. QUEUED daemon store lane (stickers table migration + columns + `put` signature persisting metadata) to unblock list-metadata + context provider. Placement verbs explicitly NOT added — ephemeral client state, R-017 precedent. `stickers.ts` + `sticker-stack.vue` + `sticker-widget.vue` stay in Owned (no strike); no push
- 2026-12-11 B1 display descriptor ext: `0e527232` feat(parity): display catalog descriptor ext (2 paths: `crates/anima-channel/src/wire.rs` `CatalogDescriptor` +9 additive optional fields — `previewImage`, `tags`, `groups`, `nsfw`, `externalCatalogId`, `expressionCapabilities`, `motionCapabilities`, `outfits`, `vfxMappings` — all `serde(default, skip_serializing_if = "Option::is_none")`, caps/outfits/vfx verbatim `Value`(s) (specta `Unknown`); old payloads omit new keys, legacy payloads deserialize all-`None` (serde test `catalog_descriptor_metadata_is_optional_and_omitted_when_none`); `Eq` dropped from `CatalogDescriptor`/`DisplayModelListReply` — compile-forced (`Value` payloads are not `Eq`), matching sibling `Value`-bearing structs; generated `packages/server-shared/src/types/generated/anima-channel.ts` regen in-commit; daemon `resolve`/`list` already pass through `StageModelSettings.catalog`, no daemon logic change)
- Gates (per landing): cargo check clean (2 pre-existing warnings), export-check ok, channel tests pass incl. new serde test; 2 daemon `display_model` tests (`gateway_contract_tests.rs` stage-model/resolve + `display_model_execution_tests.rs` golden execution) guard the passthrough, run as gates for this arc. NOTE all-9-unsourced: daemon-side nothing sources/populates the 9 new fields yet — they flow only via the TS mirror (next entry)
- 2026-12-11 B1 display daemon mirror: `44cdae82` feat(parity): display catalog daemon mirror (2 paths, +683/0: `packages/stage-ui/src/stores/display-models.ts` +313 + new `display-models.daemon.test.ts` +370; R-019 binaries stay client-side, metadata-only mirror)
- READ daemon-first (`display-model.list`/`resolve`): merge by id, present daemon fields win incl. `false`/`[]` (`!== undefined && !== null` presence — `nsfw:false` + empty arrays count as present), `None` never clobbers richer local rows, local binary leg (`File`/`url`) preserved, daemon-only rows appended. WRITE: every metadata persist (add, caps extraction, rename/meta/tags/caps update, preview regen) mirrors the full descriptor via gated `settings.set {section:'stage-model', settings:{catalog}}` after the local write (PATCH keeps `modelId`; catalog-only patch; presets excluded; seeded from daemon catalog so daemon-only rows survive); failure local-only (caught+logged, never fails the local write; daemon-down/unsigned/stage-web → local-only, stickers `e10b4824` precedent). Exports `refreshDaemonCatalog` + `mirrorCatalogToDaemon` for the stage-model bridge refresh
- Gates (per landing): `display-models.daemon.test.ts` 8/8 green; `settings/stage-model.test.ts` 5/5 green; stage-ui typecheck 6 pre-existing only (none in touched files). ASI gotcha for future lanes: one added call site kept a stray semicolon on `await mirrorCatalogToDaemon(displayModels.value);` (caps-extraction path) against the file's no-semicolon style — harmless, do not copy
- KNOWN WART (B1): deletes are NOT mirrored — `removeDisplayModel` never calls `mirrorCatalogToDaemon`, and `mirrorCatalogToDaemon` seeds from the daemon catalog so a locally-deleted model can resurrect on the next daemon-first read/refresh. Future lane must propagate deletes or tombstones BEFORE any consumer treats the daemon catalog as authoritative. `display-models.ts` stays in Owned (no strike — binary half retained per R-019, no verdict flips claimed); no push
- 2026-12-11 S1 escrow: `5071a5a6` docs(parity): escrow R-047..R-049 (1 path: `rulings.jsonl` +3): R-047 STMM scope — summaries gain nullable `character_id`/`universe_id` (store migration v11, journal-v8 pattern), `stmm.list/upsert/rebuild` accept optional scope (null = legacy/global), rebuild buckets per character+universe from session metadata, TS merge-by-id heal kept until scoped rows round-trip; `memory-short-term.ts` stays BLOCKED, its local cache must not be deleted until implemented. R-048 context-providers — expressions DROP (live renderer state, impossible daemon-side, R-017 precedent); scenes hint-pending (stays TS until a `chat.send` client-hint field exists, then hint-or-DROP); datetime/eternal daemon-side (S4). R-049 live-session DEFER (port-or-build open product call, Gemini Bidi relay XL; `live-session.ts` + `gemini-live-seams.ts` stay BLOCKED, no code)
- 2026-12-11 S1 sessions.create: `bb6f6371` feat(parity): sessions.create verb (5 paths, +223/0: `wire.rs` +40 typed DTOs, `core.rs` +34, `gateway.rs` +58 gated handler, `gateway_contract_tests.rs` +57, generated TS +34): metadata-stamping (characterId/universeId stamps win over caller keys, trimmed, universe ≤128, blank title → `New chat`, non-object metadata rejected); `sessions.import` ruled NOT-covering for stamped creation (import = id-preserving body transport; create/fork mint daemon ids, bodies cross only via import)
- Gates (per landing): 28 `sessions_*` + 25 channel tests; no push
- 2026-12-11 S1 session mirror: `e980edb4` feat(parity): session store daemon mirror (4 paths, +1188/−1: `composables/daemon-sessions.ts` new +331 wrapping create/list/export/import/delete/fork/activate/universe.set/auto_title via `daemonRequest`/`hasDaemon`, `daemon-sessions.test.ts` +201; `stores/chat/session-store.ts` +272 local-authoritative best-effort mirror, `session-store.daemon.test.ts` +385): daemon-down/unsigned = local-only, failures caught+logged, never fail local; create after local write (+`localSessionId` stamp), body import after `persistSession`/per imported session, fork import→fork→import, delete + `universe.set` after meta writes, activate hint only (per-character index stays TS-owned)
- ID rule (load-bearing): create/fork mint daemon ids with no override → daemon rows bookkeeping-only; bodies via import (id-preserving, lossy text-only JSONL). List merge local-wins on ensure/loadIndex (`sessions.list` limit 200 by id, daemon-only rows adopted index-only/lazy body); `refreshDaemonSessions`/`autoTitleSession` exported
- Gates (per landing): 27/27 new (17 daemon-sessions + 10 session-store.daemon) + 114 consumers green across 7 files; stage-ui typecheck 6 pre-existing only (none in touched files); no push
- S1 arc: makes S2/S3/echo-window possible (R-046 echo-window unblocked in principle, own slice still needed); 0 deletions (honest per precedent, no strikes/verdict flips); next S2 (chat send daemon-direct) then S3/S4 per design; `session-store.ts` stays in Owned (sessions-purge); no push
- 2026-12-11 S2 chat send daemon-direct: `3dc31ee0` feat(parity): chat send daemon-direct (4 paths, +1101/−2: `composables/daemon-chat.ts` new +409 per-turn socket seam — auth → `event.subscribe` `token.delta` → `chat.send`, pre-ack deltas buffered by messageId, done resolves on terminal delta `complete`/`cancelled`/`error`, `cancel()` fires `chat.cancel` never throws + `daemon-chat.test.ts` new +271; `stores/chat.ts` `performSend` routes eligible turns (`hasDaemon`, no tools/VLM/cognition/`triggerOnly`, image attachments ≤4) with card persona as declared sections (`buildPersonaPrompt`, no `system`/`a2ui` keys), `token.delta` feeding the existing pipeline identically to local text-delta, pre-ack fallback to local send (no double-send), post-ack failure a normal turn error, `stopCurrentGeneration` + HMR dispose firing `chat.cancel` for daemon turns; store API unchanged for 24 consumers; nothing deleted — stream-store/merge/draft/constants/intrusions untouched + `chat-daemon.test.ts` new +320): gates 9+4 new, 97/97 across 11 chat suites, stage-ui typecheck 6 pre-existing only (full workspace — advisory's cross-caller concern covered by construction); ORDERING NOTE — subscribe+send both fire in `onopen`, gateway frame-order dependent, two-line fix documented in `daemon-chat.ts` if strict ordering ever required; next S3 (STMM scoping lane, R-047) then S4 (context cutover, 8 deletions); `chat.ts` stays in Owned (no strike); no push
- 2026-12-11 S3 STMM scoping: `bfa4e4c2` feat(parity): STMM scoping + echo wiring (11 paths, +593/−85 incl. 3 compile-forced: v11 nullable scope cols, scoped list/upsert/rebuild/today/yesterday, echo into recent-topics) + `3bdfab41af` feat(parity): STMM scoped pass-through (4 paths, +233/−37: scope threading both spellings, `'global'` sentinel omitted → NULL scope, per-block stamping, row-scope normalization, cache+heal retained per R-047, `searchBlocks`/`summarizeBucket` untouched)
- R-047 implemented END-TO-END (store→daemon→TS); local STMM cache deletion still gated on scoped round-trip parity tests in production use; `memory-short-term.ts` stays in Owned (no strike)
- Gates (per landing): bfa4e4c2 store 41+4 / channel 198 / core 295 / ownership 15 / bin 253 serial green (parallel `chat_send` flake + `settings_registry` stale-keys failure pre-existing, both untouched by this slice); 3bdfab41af 38/38 tests, typecheck 6-pre-existing only; next S4 (context cutover, datetime+eternal daemon-side, expressions DROP execution, scenes hint-pending, 8 deletions); no push
