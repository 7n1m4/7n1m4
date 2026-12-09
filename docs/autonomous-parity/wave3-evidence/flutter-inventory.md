# Wave-3 Flutter Inventory — missing callers

> Built 2026-12-09 by `wave3-inventory-b` from: deletion-map.md caller refs,
> frozen blob `flutter_callers`/`verb_summary` (70 verbs, 123 lib dart files),
> `apps/flutter/lib/features/` scan (16 feature dirs), and
> `daemon_client/daemon_client.dart` wrapper audit (79,678 bytes).
>
> **Dedupe rule:** same missing Flutter caller shared by N files = 1 F-item.
> "Wrapper-only" = Dart wrapper in `daemon_client.dart` exists, zero feature
> callers in `apps/flutter/lib` (R-005: counts as no caller).
> **Gate order:** consumers → verb → caller → dynamic-risk (escrow `rulings.jsonl`).

## F-items: screens/functions to create or extend (14)

Feature-dir anchors from lib scan: `chat/` (18 files), `stage/` (22), `settings/` (12),
`onboarding/` (12), `modules/` (4), `providers/` (1), `memory/` (1), `speech/` (1),
`vision/` (1), `peers/` (1), `cards/` (1), `sessions/` (1), `data/` (2), `about/` (2),
`connections/` (1), `home/` (1).

- **F-01 `dating_sim.*` feature screen** — 4 verbs (`dating_sim.get/set/evaluate/
  generate_choices`, `gateway.rs:2386-2460`) wrapper-only (`datingSimGet` etc.,
  test-only callers in `daemon_client_test.dart`). Needed by: `dating-sim.ts`
  (Wave-2 L8 BLOCKED wrapper-only). Create: dating-sim screen under
  `features/` (new dir or `stage/` extension) wiring get/set/evaluate/choices.
- **F-02 `echo.*` feature screen + wrappers** — `echo.upsert/list/delete`
  (`gateway.rs:2528-2591`) blob class `none`: no Dart wrapper, no caller.
  Needed by: `echo-chips.ts` (L2 BLOCKED wrapper-only per R-005 — wrappers must
  be created first, then feature caller in `features/memory/`).
- **F-03 `display-model.resolve` wrapper + catalog screen** — verb implemented
  (`gateway.rs:1067`), blob class `none` (no wrapper). Needed by:
  `display-models.ts` (L7 partial-coverage). Create wrapper + catalog caller
  (candidate host: `features/stage/` or `features/settings/avatar` editor).
- **F-04 `speech.synthesize` playback caller** — wrapper `speechSynthesize`
  (`daemon_client.dart:1588`) exists, feature=0. Needed by: `modules/speech.ts`
  (L8 wrapper-only), `speech-runtime.ts` (HOLD). Host: `features/speech/` (1 file
  today) turn-taking playback path. Pairs with V-05/V-06 daemon allowlist/streaming.
- **F-05 `stt.transcribe` capture caller** — wrapper `sttTranscribe`
  (`daemon_client.dart:1613`) exists, feature=0. Needed by: `modules/hearing.ts`,
  `modules/hearing-store.ts` (L8), HOLD `modules/hearing-speech-input-pipeline.ts`,
  HOLD `ai/models/vad.ts`. Host: `features/speech/` mic-capture flow. Pairs with V-07.
- **F-06 `acp.prompt` session UI** — `acpPrompt` wrapper
  (`daemon_client.dart:2239`) exists; siblings `acp.*` already feature-covered via
  `features/modules/acp_status_screen.dart`. Needed by: ACP prompt surface only
  (no HOLD file cites it directly; extend `acp_status_screen.dart`).
- **F-07 `event_log.append` producer** — `eventLogAppend` wrapper
  (`daemon_client.dart:1279`) exists, feature=0; `event_log.recent/clear` covered.
  Needed by: `event-log.ts` (L2 wrapper-only), HOLD `perf-tracer-bridge.ts` producer leg.
- **F-08 Settings editors for uncovered sections** — blob `settings_sections`
  (25 sections, daemon `core.rs:407-431`): **17 sections show zero Flutter literal
  hits**: audio-device, consciousness, control-strip, dating-sim, faculties,
  hearing, live2d, local-llm, mcp, mmd, onboarding, positioning, spine,
  stage-model, stage-window, user-profile, vision.
  **Erratum (Wave-2 L6, coordinator-recorded):** `spine`, `live2d`, `stage-model`
  DO have real editors in `features/settings/avatar_model_settings_editor.dart`
  (live2d all fields, spine all fields, stage-model `modelId` only) — blob probe
  only tracked `settingsGet('section')` literals. Net missing editors: **14**
  (audio-device, consciousness, control-strip, dating-sim, faculties, hearing,
  local-llm, mcp, mmd, onboarding, positioning*, stage-window, user-profile, vision).
  *positioning card is text-only (`avatar_model_settings_editor.dart:291-296`) →
  full editor needed. Needed by: HOLD `settings/controls-island.ts` (28 ln);
  Wave-2 L6 settings files are consumers-only (Vue retirement in A-lanes, not F).
  Host: `features/settings/` (12 files today). `mmd` already deleted in TS
  (batch-1) — editor exists per deletion-map; included for parity completeness.
- **F-09 Chat context/intrusion consumers** — no Flutter caller for context
  assembly/intrusion staging. Needed by HOLD: `chat/context-providers/*` (6 files),
  `chat/context-store.ts`, `chat/hooks.ts`, `chat/compaction.ts`,
  `chat/input-bridge.ts`, `chat/intrusions.ts`, `chat/tool-bridge.ts`,
  `chat/salience.ts`. Host: `features/chat/` (18 files). Pairs with V-20.
  Note: `chat/session-store.ts` L1 gap is verb-missing (sessions.* exist but
  uncovered behaviors) — C-lane must not double-count session UI (covered, below).
- **F-10 Vision/attention screen** — needed by HOLD `modules/screen-watcher.ts`,
  `modules/vision/orchestrator.ts`. Host: `features/vision/` (1 file today).
  Pairs with V-21.
- **F-11 Agentic/proactivity surface** — needed by HOLD `agentic.ts`,
  `agentic-intentions.ts`, `companion.ts`, `entity-ledger.ts`, `presence.ts`,
  `proactivity.ts`, `proactivity-telemetry.ts`, `modules/nan0.ts`,
  `modules/system-one.ts`. Host: new `features/agentic/` or `stage/` extension.
  Pairs with V-18/V-19.
- **F-12 Embassy/peers + cloud/sync screens** — needed by HOLD `embassy-inbox.ts`,
  `peers.ts`, `modules/libp2p.ts`, `modules/cloudflare.ts`,
  `modules/cloudflare-auth.ts`, `modules/cors-proxy-worker-script.ts`,
  `sync-engine.ts`, `sync-engine-merge.ts`, `sync-lease.ts`, `sync-tombstones.ts`.
  Hosts: `features/peers/` (1 file), `features/connections/` (1), `features/data/` (2).
  Pairs with V-23/V-24/V-25/V-29.
- **F-13 Stage library surfaces** — background picker, stickers, widgets,
  animadex wizard, custom characters, gaming, nap-chat, live-session, text-to-motion,
  tools (bash/motion), twitter, discord-outbound, devtools.
  Needed by HOLD: `background.ts`, `stickers.ts`, `stage-widgets.ts`,
  `animadex-wizard.ts`, `custom-characters.ts`, `lhack.ts`, `vhack.ts`,
  `markdown-stress.ts`, `modules/gaming-factorio.ts`, `modules/gaming-module-factory.ts`,
  `nap-chat.ts`, `nap-chat-coordinator.ts`, `modules/live-session.ts`,
  `modules/gemini-live-seams.ts`, `modules/text-to-motion.ts`, `modules/tools/bash.ts`,
  `modules/tools/motion.ts`, `modules/twitter.ts`, `modules/discord-outbound.ts`,
  `devtools/plugin-host-debug.ts`, `devtools/websocket-inspector.ts`,
  `perf-tracer-bridge.ts`, `plugin-host-capabilities.ts`.
  Hosts: `features/stage/` (22), `features/modules/` (4), `features/cards/` (1).
  Pairs with V-27/V-28/V-30/V-31/V-32.
- **F-14 Providers engines screens** — local-engine/provider surfaces beyond the
  single `features/providers/` file. Needed by Wave-2 L5 files (23, all BLOCKED):
  apple-core-ai, elevenlabs (list/native), kokoro/ming3/moss/pocket audio-utils,
  moondream, openai-compatible-builder, registry/* (5), voicevox, web-llm,
  web-rwkv (format/index), web-speech-api, whisper-local, converters,
  sse-audio-stream; plus HOLD `providers/free-ai-catalog.ts`,
  `providers/helpers.ts`, `providers/selectors/*`, `providers/runtime/validation.ts`.
  Pairs with V-01..V-08. Host: `features/providers/` extension.

## Covered callers — no Flutter work (62 verbs feature-class)

Per blob `verb_summary` class `feature` (feature ≥1), incl. `settings.get`
(feature=28), `cards.*` family, `sessions.*` family, `mcp.config.get/set`
(`features/modules/mcp_config_screen.dart`), `discord.status`
(`features/modules/modules_screen.dart`), `journal.append`
(`features/memory/memory_screen.dart`), `acp.*` except `acp.prompt`
(`features/modules/acp_status_screen.dart`), `providers.list/models`,
`chat.history`, `stmm.*`, `retrieval.*`, `vault.*`, `i18n.translate`, `core.status`.

*Settings covered sections (≥1 literal hit):* captions, cards, chat,
chat-provider, discord, general, speech, theme — plus erratum-covered spine,
live2d, stage-model (editors exist; see F-08).
