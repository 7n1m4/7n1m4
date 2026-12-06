# Port audit — 2026-12-06

Read-only architecture audit of the TS→Rust/Flutter port, executed as 26 parallel
read-only sweepers (Rust crates, Flutter app, Vue reference, manifests, CI, docs,
cross-cutting). Every finding below carries `path:line` evidence from the working
tree at commit `71ea6f04` plus the uncommitted working-tree state. Where the
2026-12-04 audit and the current code disagree, the code wins and the delta is
called out.

## 0. Method and confidence

- 26 sweepers, disjoint file ownership, no builds, no test runs, no edits.
- High-impact claims below were re-verified by the orchestrator against source
  (handler counts, serde attributes, settings-section counts, leaf-key counts).
- Overall confidence: **high** on structure/inventory claims; **medium** on
  "no counterpart exists" claims (Flutter service list may be incomplete).

## 1. Ranked blockers

| # | Blocker | Verdict | Evidence |
|---|---|---|---|
| 1 | Native rendering is Linux-VRM only | partial | `apps/flutter/lib/features/stage/model_runtime.dart:112-128` returns `{vrm}` on Linux and `{}` elsewhere; `apps/flutter/test/vrm_platform_backend_test.dart:95-104` declares only the `linux` plugin class |
| 2 | No Flutter first-run onboarding | gap | `apps/flutter/lib/main.dart:18-46` has no first-run gate; `apps/flutter/lib/app.dart:82-96` goes straight to `NavigationShell`; `apps/flutter/lib/features/onboarding/` contains only `onboarding_rules.dart` + `starter_cards.dart` (zero callers) |
| 3 | Daemon chat turn is tool-less | gap | `crates/anima-core/src/chat.rs:479,764,787,1070` all pass `tools: Vec::new()`; gateway pump `crates/anima-daemon/src/gateway.rs:1373-1470` relays only `Delta`/`MessageDone` |
| 4 | No audio output, no mic/STT in Flutter | gap | `apps/flutter/pubspec.yaml:10-27` has no `audioplayers`/`just_audio`/`flutter_sound`; grep `microphone\|speech_to_text` in `apps/flutter/lib` = 0; `crates/anima-stt/src/lib.rs` has a full mic/VAD/STT stack with no Flutter binding |
| 5 | Control-strip daemon dispatch | partial | `apps/flutter/lib/features/stage/stage_screen.dart:269-296` — only `caption` reaches the daemon (`settingsSet('captions', …)`); `stage` and all other ids are report-only |
| 6 | i18n strategy + en key deficit | gap | `crates/anima-i18n` **is** wired into the daemon (`crates/anima-daemon/Cargo.toml:32`), so the gap is key coverage, not dependents; en `settings.yaml` has **375** leaf keys vs 1109–1367 for every other locale (orchestrator count via YAML parse) |
| 7 | Flutter sync/backup path | partial | `apps/flutter/lib/features/data/data_screen.dart:249-370` has vault archive export/import only; no BYOS/S3/R2 client (grep `sync` in `apps/flutter/lib` finds no outbound sync) |
| 8 | MCP/ACP end-to-end or unlisted | gap | daemon verbs exist (`crates/anima-daemon/src/gateway.rs:2393-2872`), zero Flutter callers (grep `mcp\|acp` in `apps/flutter/lib` = 0); `acp.list_agents` is a stub (`gateway.rs:2866-2872`) |
| 9 | Release builds that launch | partial | macOS `Release.entitlements:4-8` has `network.client`; Android manifest has INTERNET; but no macOS/Windows release workflow, Android signing config not wired in `release-flutter-mobile.yml`, Linux install layout untested in CI |
| 10 | Parity instrumentation honesty | partial | `scripts/gen-manifest/gen-manifest.mjs` exists but **no CI freshness gate** (grep `gen-manifest` in `.github/workflows` = 0); `scripts/tests/handler-count-drift.test.mjs` is never invoked in CI; `docs/autonomous-parity/parity-loop-log.md` last entry 2026-11-27 |

## 2. Critical/high code findings

| Finding | Verdict | Evidence |
|---|---|---|
| Reconnect-budget reset | **fixed, not a bug** | `apps/flutter/lib/daemon_client/daemon_client.dart:433-438` resets `_attempt = 0` on auth success; pinned by `apps/flutter/test/daemon_client_test.dart:1551-1608` |
| `snapshot()` panic on poisoned mutex | not in `anima-render` | no `snapshot()`/`Mutex` in `crates/anima-render`; real pattern is `crates/anima-store/src/lib.rs:78,307` `.expect("database mutex poisoned")` (>50 sites, no recovery) |
| Lip-sync per-utterance seq reset | **fixed** | `apps/flutter/lib/ui/lip_sync_controller.dart:30-35,60-74` keeps a high-water `_nextSeq` across utterances; pinned by `apps/flutter/test/lip_sync_controller_test.dart:23-72` |
| Sessions-export save path | **fixed in Flutter** | `apps/flutter/lib/features/sessions/sessions_screen.dart:88-104` and `data_screen.dart:86-108` both persist the fetched JSONL |
| Silent `unwrap_or_default()` prompt degradation | present | `crates/anima-daemon/src/gateway.rs:1277,1303,1317,2689,2794,2895` |
| `settings_get("mcp")` secret leak | **fixed** | `crates/anima-daemon/src/core.rs:800-816` routes through `mcp_view` → `mask_mcp_config` (`core.rs:379-388`) |
| D-Bus `GetGatewayConfig` token exposure | present (by design) | `crates/anima-daemon/src/gateway.rs:640-655` returns `auth_token`; `crates/anima-daemon/src/main.rs:593-600` audits only Apply/Regenerate |
| `allowActions:true` default on fresh config | absent (fail-closed) | `crates/anima-channel/src/config.rs:95-104`; `crates/anima-daemon/src/gateway.rs:315-340`; test `gateway.rs:6183-6198` |
| `ChatMessage` camelCase/snake_case drift | present | `crates/anima-channel/src/wire.rs:693-711` has no `rename_all` while `ChatDelta` (`:655`) does; generated TS confirms snake_case |
| `ChatDelta.cursor` / `StreamCursor` | dead | `wire.rs:640-652,670` defined+exported; grep `StreamCursor` in `crates/anima-daemon/src` + `crates/anima-core/src` = **0 producers** |
| Dead crates | 5 orphans | no inbound edge for `anima-sync`, `anima-speech`, `anima-stt`, `anima-discord`, `anima-supervisor` (`crates/anima-daemon/Cargo.toml:28-35`); `anima-i18n` **is** a daemon dependency (`crates/anima-daemon/Cargo.toml:32`), so blocker 6 is an en-key deficit, not an orphan |
| genui 0.10.4 | discontinued | `apps/flutter/pubspec.yaml:17`; notice `apps/flutter/assets/notices/THIRD_PARTY_NOTICES.md:160` |
| Dead workspace deps | 5 | `Cargo.toml:49` async-openai, `:90` tokenizers, `:101` global-hotkey, `:102` notify-rust, `:103` auto-launch |
| Duplicate majors | 2 pairs | tungstenite 0.24 (`Cargo.toml:115`) vs tokio-tungstenite 0.30 (`crates/anima-stt/Cargo.toml:29`); cpal 0.18 (`anima-stt/Cargo.toml:27`) vs rodio 0.22→cpal 0.17 (`Cargo.toml:93`) |

## 3. Area verdicts

### Rust

| Area | Verdict | Notes |
|---|---|---|
| Gateway RPC surface | implemented | **56** `m.insert` (orchestrator count, matches `docs/design-daemon-gateway.md:175`); real vs gated vs stub split documented in §2 |
| Wire protocol | partial | 6 `EventTopic`s; no `module:*` lane (documented gap); specta `--check` live |
| Native rendering | partial | VRM/Spine/MMD backed, Live2D reserved-only (`crates/anima-render/cpp/render_contract.h:35-44`, `.cpp:114-117`); C ABI version `"1"` (`src/contract/contract.rs:10`) |
| Store | implemented | 10 tables, schema v7; poisoned mutex unrecoverable; no sync etag table |
| Core memory/grounding | implemented | budgets `7000`/`2500` chars (`grounding.rs:45-73`); auto-title `chat.rs:1014-1110`; dating-sim has **no** daemon verb |
| Settings | implemented | **24** `impl SettingsSection` (orchestrator count, `crates/anima-core/src/settings.rs`) |
| Providers | implemented | **45** provider defs (`crates/anima-llm/src/registry.rs`) |

### Flutter

| Area | Verdict | Notes |
|---|---|---|
| Stage / model runtime | partial | Linux-VRM only; Live2D blocked by `ModelRuntimeBlocker.cubismLicense` (`model_runtime.dart:80-85`) |
| Chat | implemented | send/stream/cancel + GenUI + cursor dedupe; **no tool loop** |
| Audio/speech | partial | RMS analysis only; no playback, no mic |
| Onboarding | gap | rules + inert starter cards, no flow |
| Settings editors | partial | 12 of 24 daemon sections have a real editor |
| Data/sessions | partial | export saves; no cloud sync |
| Golden replay | implemented | `apps/flutter/test/golden_fixtures_test.dart` reads `crates/anima-channel/fixtures/golden/` (62 fixtures) |

### Vue reference

- Stores still owning logic (largest): `sync-engine.ts` (~3.7k LOC), `chat.ts`, `display-models.ts`,
  `airi-card.ts`, `memory-lifetime.ts`, `memory-text-journal.ts`, `companion.ts`.
- Repointed to daemon RPC: characters, memory (short/long/lifetime), provider-catalog, onboarding, settings sections.
- No Rust/Flutter counterpart (keep as reference, not deletion candidates yet): PWA/devtools stores,
  V-HACK/L-HACK, vision orchestrator, `mods/api/*` channel server.

### Manifests / CI / docs

- `docs/port-manifest/*`: generator exists, **no freshness gate**; `ipc-channels.md` raw-literal section is
  corrupted by an over-broad generator regex; 34 ticks / ~80 waivers.
- CI: strong Rust/TS/Flutter gates (`ci.yml`), but no `gen-manifest --check`, no `handler-count-drift`,
  `flutter-desktop-hosts` does not build release binaries, Wayland smoke is schedule/dispatch only.
- Docs defects: `docs/data-catalog.md` misses ~18 daemon settings sections and the `sessions`/`stmm` schemas;
  `docs/project-testing-parity.md` counts only Vitest (actual: 39 Rust integration files, 103 Rust unit-test
  files, 127 Flutter test files, 62 golden fixtures); one weak checklist anchor
  (`crates/anima-core/src/chat.rs:918,944` unverified in that pass, since confirmed real).

## 4. Test and fixture reality

- Rust: 39 integration test files across 12 crates, 103 files with `#[cfg(test)]`, 62 golden fixtures.
- Flutter: 126 test files in `apps/flutter/test/` + 1 in `packages/flutter_anima_render/test/`.
- Binary-fixture-dependent suites silently skip when assets are absent (`.gitignore:87` excludes
  `**/assets/vrm/models/*`), which is why the VRM integration tests are `#[ignore]`d in the working tree.
- Daemon tests are in-process handler/store tests (`gateway_contract_tests.rs:1-15`), not real-WS;
  `ENV_LOCK` makes them parallelism-sensitive.

## 5. Recommended order of work

1. Close the en `settings.yaml` 734-key deficit (`crates/anima-i18n` is already wired into the daemon — `crates/anima-daemon/Cargo.toml:32` — so this is a key-coverage gap, not a wiring one).
2. Add a tool loop to `send_message_inner` + gateway pump (blocker 3).
3. Add `audioplayers` playback and a mic/STT path bound to `crates/anima-stt` (blocker 4).
4. Build the Flutter V3 onboarding flow against the already-present daemon draft/completed flags (blocker 2).
5. Extend native rendering beyond Linux-VRM; stage Live2D behind the licensing gate (blocker 1).
6. Make parity instrumentation honest: `gen-manifest --check` + `handler-count-drift` in CI, or mark
   `docs/autonomous-parity/` superseded (blocker 10).
7. Fix `ChatMessage` serde drift, remove or populate `StreamCursor`, mask MCP inline args, stop carrying
   forward stale `allowActions`.
8. Delete the 5 orphan crates or wire them; drop the 5 dead workspace deps; collapse duplicate majors.

## 6. Explicit non-findings

- The reconnect-budget reset bug, the lip-sync per-utterance seq bug, the `settings_get("mcp")` leak and the
  `allowActions` default are **already fixed** in the current tree; the 2026-12-04 audit rows are stale.
- No `snapshot()` poisoned-mutex panic exists in `crates/anima-render`.