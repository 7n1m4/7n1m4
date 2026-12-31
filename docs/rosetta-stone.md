# AIRI Rosetta Stone

Use the [migration contract](../ARCHITECTURE.md) for the single-process Rust architecture. The table below routes to the native preview. The numbered reference that follows preserves prior Flutter, daemon and web paths for recovering behavior, **not instructions to build those layers**.

## Rune and runtime skill map

Start at the [project skill catalog](./project-specialized-skills.md). All views are under `apps/anima/src/`; services are under `crates/anima-runtime/src/`. File names in each column are relative to those directories.

| Behavior | Rune view or host | Typed runtime |
| --- | --- | --- |
| Startup, profile lock, shutdown and launch at login | `main.rs`, `lib.rs`, `shell.rs`, `settings.rs` | `lib.rs`, `profile.rs`, `events.rs`, `login.rs` |
| [Legacy gateway and daemon RPC migration](../.agents/skills/airi-gateway-websocket-protocol/SKILL.md) | `shell.rs` and the owning Rune action | `lib.rs` (`RuntimeHandle`) and the owning service; no internal transport |
| Navigation, settings, adaptive UI, About | `adaptive.rs`, `settings.rs`, `settings/catalog.rs`, `settings/search.rs`, `settings/appearance.rs`, `settings/health.rs`, `theme.rs` | `settings.rs`, `profile.rs` |
| Model browser, stage default and card preferences | `settings/discover.rs`, `settings/display.rs`, `settings/emotions.rs`, `settings/signals.rs` | `models.rs`, `cards/preferences.rs` |
| Rendering options | `settings/render_options.rs`, `stage/mod.rs` | `settings/render_options.rs`, `display.rs` |
| Local inference and managed downloads | `settings/local_inference.rs`, `onboarding/downloads.rs` | `settings/local_inference.rs`, `engines.rs`, `providers.rs`, `downloads.rs`, `downloads/` |
| Vision preferences | `settings/vision.rs` | `settings.rs` (saved options, not image submission) |
| [Temporary screen awareness](../.agents/skills/airi-proactivity-sensory-telemetry/SKILL.md) | `onboarding/awareness.rs`, `shell.rs` (visibility and shutdown) | `awareness.rs`, `awareness/policy.rs`, `awareness/wayland.rs` (local Wayland window metadata, not pixels or keyboard focus) |
| Chat shortcuts, send, drafts, streaming, provider recovery | `settings/chat_preferences.rs`, `chat/mod.rs`, `chat/surfaces.rs`, `chat/provider_hint.rs` | `settings/chat_preferences.rs`, `composer.rs`, `drafts.rs`, `chat.rs`, `display.rs` |
| Conversation selection, fork and JSONL export | `library.rs`, `chat/mod.rs`, `data.rs` | `sessions.rs`, `transfer.rs`, `chat.rs` |
| First run and starter choices | `onboarding.rs`, `onboarding/pages.rs`, `onboarding/guidance.rs`, `onboarding/vessel.rs`, `onboarding/tools.rs` | `settings.rs`, `onboarding.rs`, `onboarding/selection.rs`, `onboarding/starters.rs`, `provider_tools.rs` |
| Setup listening check and speech sample | `onboarding/hearing.rs`, `onboarding/speech.rs` | `engines.rs`, `voice.rs` |
| [Card documents](../.agents/skills/airi-card-schema/SKILL.md), [outfit defaults](../.agents/skills/airi-modular-outfits-system/SKILL.md) and story | `library.rs`, `story.rs` | `cards.rs` (`select_outfit_document`), `story.rs` |
| [Character rendering and Live2D](../.agents/skills/airi-character-rendering/SKILL.md), backgrounds | `stage/mod.rs`, `stage/worker.rs` | `scenes.rs`; renderer in `crates/anima-render` |
| Captions and control strip | `stage/captions.rs`, `stage/caption_settings.rs`, `stage/strip.rs` | `chat.rs`, `voice.rs`, `settings.rs`, `settings/caption_preferences.rs` |
| Model controls and stickers | `stage/customizer.rs`, `stage/stickers.rs` | `models.rs`, `stickers.rs` |
| User profile | `settings/profile.rs` | `settings.rs`; profile text is consumed by `chat.rs` |
| Providers and integrations | `providers.rs`, `integrations.rs` | `providers.rs`, `provider_tools.rs`, `integrations.rs` |
| Voice profiles and spoken-text preview | `voice.rs`, `voice/profiles.rs` | `settings/voice_profiles.rs`, `voice.rs`, `engines.rs` |
| [Dictation, transcription and playback](../.agents/skills/airi-audio-pipeline/SKILL.md) | `voice.rs` | `device.rs`, `engines.rs`, `voice.rs` |
| Memory and local transfer | `memory.rs`, `data.rs` | `memory.rs`, `transfer.rs` |

Use the [coordinator runbook](./agents/hillclimb-runbook.md) for Rune PNGs and scoped checks, and the [feature checklist](./feature-parity-checklist.md) for cutover status. Names and files do not prove feature parity.

For a single-case slice from the [case ledger](./rune-test-parity.jsonl), follow the [single-case parity reconciliation workflow](../.agents/skills/anima-single-case-parity-reconciliation/SKILL.md) end to end.

## 0. Reading Order & Index (legacy reference)

> **Stop head-sampling.** This document is long by design. Do **not** read only the first ~200 lines. Find the § you need below, jump straight to it, and read that section in full. Each section is self-contained.
>
> | If you are working on… | Go to § |
> | :--- | :--- |
> | App startup, daemon wiring, RPC dispatch | **1, 1b, 6 (providers)** |
> | Any visible surface (Control Strip, Stage, Chat) | **2, 3, 4** (live homes in `apps/flutter/lib/features/stage|chat`) |
> | Flutter-first architecture: Rust daemon backend + Flutter as the sole renderer (Vue/Electrobun RETIRED, web-death C1–C3) | **1, 1b, 14** (+ [`docs/README.md`](./README.md), [`feature-parity-checklist.md`](./feature-parity-checklist.md)) |
> | Anything persisted — cards, chat logs, memory, sync, IndexedDB/localStorage keys | **5** (+ catalog) |
> | Swapping LLM/TTS/STT/vision/image backends, `defineProvider`, local model inference | **6** |
> | Feature modules (card-embedded vs standalone) — consciousness, speech, hearing, vision, discord, etc. | **7** |
> | TTS output, STT input, voice profiles, UST, audio capture | **8** |
> | Long/short-term memory, lifetime synthesis, echo chips, salience/dreaming | **9** |
> | LLM orchestration, ACT pipeline, tool calls, system-prompt composition, dating sim | **10** |
> | Discord bot, slash commands, vision routing | **11** |
> | MCP servers, tool bridges, stdio services | **12** |
> | Historical cross-window state sync and BroadcastChannel registry | **13** |
> | Repo layout — "which package/app owns X" | **14** |
> | Decoding slang a user/agent used ("the tamagotchi", "the brain", "the strip") | **15** |
> | Hard-won pitfalls & failure modes (binary proxies, eventa serializer, eager watchers) | **16** |
> | Removed/legacy surfaces & why they no longer exist (**controls-island, scenes/Stage.vue**) | **17** |
>
> **Glossary of load-bearing terms** (search these exact strings):
> - **`eventa` / `defineInvokeEventa`** — legacy Electrobun IPC (RETIRED with `apps/stage-tamagotchi`); live dispatch is daemon `gateway.rs` RPC. §1, §16 (historical).
> - **`unstorage` + `localforage`** — legacy IndexedDB layers (RETIRED with the web tree); live persistence is daemon-owned (`crates/anima-store`, `docs/data-catalog.md`). §5 (historical).
> - **`BroadcastChannel`** — legacy cross-window sync (RETIRED with stage-web/tamagotchi). Live sync is daemon WebSocket events. §13 (historical).
> - **`defineProvider()`** — legacy TS provider registry (RETIRED, web-death C2/C3); live registry is daemon `providers.*` RPC + Flutter `providers_screen.dart`. §6.
> - **`AiriCard` / `AiriExtension`** — character card schema (CCv2/CCv3 + `extensions.airi`); live homes `crates/anima-core/src/cards.rs` + Flutter `cards_screen.dart`. §3, §7.
> - **`stage-tamagotchi` / `stage-web`** — RETIRED (deleted web-death C1–C3, 2026-12-13); git history only. §14.
> - **Windows vs UI** — legacy split (RETIRED); live surfaces are Flutter screens under `apps/flutter/lib/features/`. §2 (historical pairing).

## Migrated to code docs

Architecture-only Markdown policy: this index and `docs/` keep architecture, decisions and history; per-feature technical detail lives beside the code it documents. The documents below are the source of truth — the `docs/` files that used to carry that detail are architecture pointers only.

- Live2D DSL / runtime — RETIRED with JS toolchain (waves 55–58) and RETIRED w7387 (Rust VM deleted; former live home `crates/anima-core/src/live2d_dsl/`)
- Captions & scenes / actor tokens — RETIRED with `packages/stage-ui/src/components/scenes/` (web-death C3). Compare the Rune stage above with `apps/flutter/lib/legacy/captions/` and the separate `apps/flutter/lib/features/stage/head_tethered_caption.dart`.
- TTS transformer (UST) — RETIRED with `packages/stage-ui/src/stores/modules/README-speech-transformer.md` (web-death C3); live home `apps/flutter/lib/speech/ust_transform.dart`
- Storage / providers / text journal — RETIRED with `packages/stage-ui/src/{database,stores/providers}/README.md` (web-death C2/C3); live homes daemon `crates/anima-core/src/memory/` + `crates/anima-store`
- Cards / CCC / Spine / image journal — RETIRED with the JS toolchain (waves 55–58; `packages/ccc` deleted from tracking); `packages/stage-pages/.../airi-card/README.md`, `packages/stage-ui-spine/README.md`, `packages/stage-ui/src/types/image-journal.ts` RETIRED (web-death C1/C3); live homes `apps/flutter/lib/features/{cards,models}/`, `crates/anima-core/src/cards.rs`
- Content manual stubs — [`docs/content/en/docs/manual/`](./content/en/docs/manual/) — short user-facing stubs that link out to the code-colocated documents above.

---



## 1. Application Entry & Wiring

| Concept | Path | Notes |
| :--- | :--- | :--- |
| **DI composition root** | RETIRED — `apps/stage-tamagotchi/src/main/index.ts` (deleted T3-5a/web-death). Live: daemon `crates/anima-daemon/src/gateway.rs` (`renderer_handlers`) + Flutter `apps/flutter/lib/main.dart` / `app.dart`. |
| **Eventa IPC contract** | RETIRED — `apps/stage-tamagotchi/src/shared/eventa.ts`. Live: daemon wire `crates/anima-channel/src/{wire,dispatch}.rs` + Flutter `apps/flutter/lib/daemon_client/`. |
| **Window managers** | RETIRED — `apps/stage-tamagotchi/src/main/windows/`. Live: Flutter `apps/flutter/lib/navigation/navigation_shell.dart` + `features/stage/stage_screen.dart`. |
| **Renderer bootstrap** | RETIRED — `apps/stage-tamagotchi/src/renderer/`. Live: Flutter `apps/flutter/lib/app.dart`. |
| **Renderer build config** | RETIRED — `apps/stage-tamagotchi/electrobun.config.ts`. Live: `apps/flutter/` host configs. |
| **Web app entry** | RETIRED — `apps/stage-web/src/App.vue` (deleted web-death C1 `c2abbdff3`). Live: Flutter `apps/flutter/lib/app.dart`. |
| **Main process services** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/`. Live: daemon `crates/anima-daemon/src/gateway.rs` handlers. |

---

## 1b. Daemon core (Slice B, airi-uyz.8)

| Concept | Path | Notes |
| :--- | :--- | :--- |
| `CoreService` (daemon-owned core) | `crates/anima-daemon/src/core.rs` | Clone, Arc<Mutex<CoreInner>>; ONLY place daemon touches core state. `open(profile)` fails closed; `snapshot()`; `status_reply()`. |
| `Gateway` (holds core) | `crates/anima-daemon/src/gateway.rs` | `renderer_handlers` registers legacy `renderer.*` RPCs, including `core.status`, `providers.*`, `settings.get`/`.set`, `display-model.resolve`, `vault.*`, `sessions.media.scrub`, `chat.send`/`.cancel`/`.history`, `stmm.*`, `journal.*`, `retrieval.status`, `cards.*`, `sessions.*`, `discord.status`/`.start`/`.stop`, 7 `mcp.*` names (`config.get`/`config.set`/`list_servers`/`status`/`test`/`tools_call`/`tools_list`), 13 `acp.*` names (`acp.answer_permission`/`.cancel`/`.close_session`/`.create_session`/`.delete_session`/`.list_agents`/`.list_sessions`/`.load_session`/`.prompt`/`.resume_session`/`.run`/`.set_config_option`/`.set_mode`), `dating_sim.get`/`.set`/`.evaluate`/`.generate_narrative`, `echo.upsert`/`.list`/`.delete`, `speech.synthesize`, `stt.transcribe`, `llm.complete`, `vision.describe`. Mutating/exec verbs are gated by `allowActions: true` + `allowRemoteActions: true` beyond loopback (`gated(...)`); `acp.list_agents`, `sessions.auto_title` and `providers.models` are implemented, not stubs. `crates/anima-channel/src/dispatch.rs` separately registers **6** built-ins (`runtime.ping`, `runtime.status`, `gateway.config`, `gateway.auth`, `event.subscribe`, `event.unsubscribe`). |
| `CoreStatusReply` (wire DTO) | `crates/anima-channel/src/wire.rs` | additive, read-only, no secrets. |
| `core.status` (RPC action) | `crates/anima-channel/src/dispatch.rs` | resolves via renderer-handler registry by exact action name. |
| `core.status` client call | Flutter `DaemonClient` RPC (`apps/flutter/lib/daemon_client/daemon_client.dart`); the former Rust channel `client.rs` (`GatewayClient`) retired in w7380 Ra — `GatewayClientFrame` wire type in `wire.rs` survives | resolves via the renderer-handler registry; mirrors `runtime_status` reply shape. |
| Daemon-vs-in-app gateway selection | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/daemon-gateway.ts`. Live: Flutter `apps/flutter/lib/connection/connection_settings.dart` (daemon WS/wss gateway, port 6121). |
## 2. Core UI & Surfaces

| Concept | Path |
| :--- | :--- |
| **Control Strip** | `apps/flutter/lib/features/stage/stage_control_strip.dart` + `stage_control_strip_state.dart` (daemon `control_strip.dispatch`, see checklist) |
| **Actor Stage** | `apps/flutter/lib/features/stage/stage_screen.dart` + `apps/flutter/lib/ui/model_stage.dart` (native backend `packages/flutter_anima_render`) |
| **Chatbox** | `apps/flutter/lib/features/chat/chat_screen.dart` + `chat_composer_controller.dart` (daemon `chat.send`/`chat.history`/`chat.cancel`) |
| **Control Island (Original)** | ❌ **DEPRECATED / REMOVED** — `stage-islands/controls-island/` removed in `e10223f2e`; successor retired with web-death C1–C3. Live: Control Strip above. |
| **Gemini Control Island** | **RETIRED** — `gemini-controls.vue` removed in `e10223f2e`; successor retired web-death C3. The later Flutter session UI is also retired. |
| **Whisperbox (Input)** | RETIRED — `packages/stage-ui/src/components/scenarios/chat/WhisperDock.vue` (web-death C3). Live: Flutter chat composer (`chat_composer_controller.dart`). |
| **Resource Island** | `apps/flutter/lib/features/stage/resource_status_island.dart` |
| **VRM Character** | `apps/flutter/lib/ui/model_stage.dart` + `packages/flutter_anima_render` (native VRM backend); legacy `stage-ui-three` RETIRED (web-death C3) |
| **Live2D Character** | RETIRED with JS toolchain (waves 55–58); DSL VM RETIRED w7387 (Rust VM deleted); rendering stays license-gated with no native channel; legacy `stage-ui-live2d` RETIRED (web-death C3) |
| **Live2D DSL Playground** | RETIRED — `apps/stage-web/src/pages/playground/live2d.vue` (web-death C1). Former harness `crates/anima-core/src/live2d_dsl/tests_harness.rs` RETIRED w7387. |
| **Spine Character** | `packages/flutter_anima_render` (native Spine channel, Linux) + [`docs/design-spine-model.md`](./design-spine-model.md); legacy `stage-ui-spine` RETIRED (web-death C3) |
| **MMD Character** | `packages/flutter_anima_render` (native MMD channel, Linux); legacy `stage-ui-mmd` RETIRED (web-death C3) |
| **Gemini Panel** | RETIRED — `apps/stage-tamagotchi/src/renderer/pages/notice/gemini.vue` + `live-session.ts` (web-death C1/C3). No current session controller. |
| **System Tray** | RETIRED — `apps/stage-tamagotchi/src/main/tray/index.ts`. No live equivalent (Flutter host tray TBD). |
| **Caption Overlay** | `apps/anima/src/stage/captions.rs`; Flutter comparison: `apps/flutter/lib/legacy/captions/stage_caption_overlay.dart` and `apps/flutter/lib/features/stage/head_tethered_caption.dart` |
| **Widgets Host** | RETIRED as host windows (web-death C1); live GenUI surfaces `apps/flutter/lib/features/chat/genui_surface_controller.dart` |
| **Onboarding V3 (Flutter reference)** | `apps/flutter/lib/features/onboarding/` (18-step flow), `apps/flutter/lib/legacy/onboarding/onboarding_rules.dart` (starter, voice and pacing choices) \| Spec: [`docs/design-onboarding-v3.md`](./design-onboarding-v3.md). Legacy Vue surfaces RETIRED (web-death C1/C3). |

---

## 3. Settings & Editing

| Concept | Path |
| :--- | :--- |
| **AIRI Card Editor** | `apps/flutter/lib/features/cards/cards_screen.dart` (daemon `cards.*`); legacy `packages/stage-pages/.../airi-card/index.vue` RETIRED (web-death C1) |
| **Character Wizard (Guided)** | Flutter flow and draft store: `apps/flutter/lib/features/onboarding/`; retained starter catalog and commit: `apps/flutter/lib/legacy/onboarding/`. Legacy `guided.vue` RETIRED (web-death C1) |
| — Identity Tab | RETIRED — `CardCreationTabIdentity.vue` (web-death C1); live: Flutter cards/onboarding screens |
| — Behavior Tab | RETIRED — `CardCreationTabBehavior.vue` (web-death C1); live: Flutter cards screen |
| — Generation Tab | RETIRED — `CardCreationTabGeneration.vue` (web-death C1); live: Flutter cards screen |
| — Acting Tab | RETIRED — `CardCreationTabActing.vue` (web-death C1); live: Flutter cards screen |
| — Artistry Tab | RETIRED — `CardCreationTabArtistry.vue` (web-death C1); live: Flutter cards screen |
| — Modules Tab | RETIRED — `CardCreationTabModules.vue` (web-death C1); live: Flutter cards screen |
| — Proactivity Tab | RETIRED — `CardCreationTabProactivity.vue` (web-death C1); live: Flutter cards screen |
| **Vision Settings** | `apps/flutter/lib/features/vision/` + `apps/flutter/lib/features/settings/`; legacy `vision.vue` RETIRED (web-death C1) |
| **Module Settings Pages** | `apps/flutter/lib/features/settings/` + `apps/flutter/lib/features/modules/`; legacy `packages/stage-pages/.../modules/` RETIRED (web-death C1) |
| **Provider Config Pages** | `apps/flutter/lib/features/providers/providers_screen.dart`; legacy `packages/stage-pages/.../providers/` RETIRED (web-death C1) |
| **Docs Viewer Sidebar** | RETIRED — `apps/stage-tamagotchi/src/renderer/constants/docs-sidebar.ts` (web-death C1); no live Flutter docs viewer |
| **Docs Viewer Router** | RETIRED — `apps/stage-tamagotchi/src/renderer/pages/settings/docs/[...path].vue` (web-death C1); no live equivalent |

---

## 4. Chatbox Elements

| Concept | Path |
| :--- | :--- |
| **Chat History (Host)** | `apps/flutter/lib/features/chat/chat_screen.dart` (daemon `chat.history`; the former `feed/chat_feed_controller.dart` retired in w7378 D1); legacy `history.vue` RETIRED (web-death C3) |
| **Assistant Bubble** | `apps/flutter/lib/features/chat/chat_screen.dart` (message rendering); legacy `assistant-item.vue` RETIRED (web-death C3) |
| **User Bubble** | `apps/flutter/lib/features/chat/chat_screen.dart`; legacy `user-item.vue` RETIRED (web-death C3) |
| **Bubble Actions Menu** | `apps/flutter/lib/features/chat/chat_screen.dart` (action menu); legacy `action-menu/index.vue` RETIRED (web-death C3) |
| **Bubble Render Parts** | Flutter display and fence handling: `apps/flutter/lib/legacy/chat/`; GenUI: `apps/flutter/lib/features/chat/genui_surface_controller.dart`. Legacy `response-part.vue`/`tool-call-block.vue` RETIRED (web-death C3) |
| **Reasoning Drawer Width** | RETIRED — Vue `assistant-item.vue`/`response-part.vue` sizing rules (web-death C3); live sizing in Flutter `chat_screen.dart` |
| **Director Note Bubble** | RETIRED — `DirectorNoteBubble.vue` (web-death C3); live: Flutter chat feed (director notes via daemon events) |
| **Chat Layout (Widget)** | `apps/flutter/lib/features/chat/chat_screen.dart`; legacy `stage-layouts/ChatArea.vue` RETIRED (web-death C1) |
| **Journal Strip (Chips)** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter chat/memory screens |
| **Mood / Vibe Indicator** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter stage presence chip (`presence_status_chip.dart`) |
| **Toolbar Strip** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter chat composer |
| **Image Attachments (Drop Zone)** | `apps/flutter/lib/features/chat/` (composer image attach, bounded descriptors); legacy `packages/ui/.../basic-text-area.vue` RETIRED (purge batch v1 `8f252e5ac`) |

---

## 5. Data Layer & Persistence

The canonical reference for every storage key, type, and sync behavior is **[`docs/data-catalog.md`](./data-catalog.md)**. Below are the key entry points.

### Architecture
- **Unified storage layer**: RETIRED — `packages/stage-ui/src/database/storage.ts` (`unstorage`, IndexedDB `local:`/`outbox:`) deleted web-death C3. Live: daemon-owned persistence (`crates/anima-store`, `docs/data-catalog.md sessions/summaries/journal` tables); no client-side `local:*` writer survives.
- **Database repos**: RETIRED — `packages/stage-ui/src/database/repos/` (web-death C3). Live: daemon `crates/anima-store` + `crates/anima-core/src/memory/` repos.

### Key Namespaces (quick reference) — RETIRED (deleted web-death C3 `f40c2d277`; live homes in right column)
| Namespace | Status |
| :--- | :--- |
| `local:airi-cards` | RETIRED (web-death C3); live: daemon `cards.*` + `crates/anima-store` |
| `local:chat/sessions/{id}` | RETIRED (web-death C3); live: daemon `sessions.*` + `crates/anima-store` `sessions` table |
| `local:chat/index/{userId}` | RETIRED (web-death C3); live: daemon `sessions.list` |
| `local:memory/text-journal/{userId}` | RETIRED (web-death C3); live: daemon `journal.append`/`journal.search` + `crates/anima-store` |
| `local:memory/short-term/{userId}` | RETIRED (web-death C3); live: daemon `stmm.*` verbs + `summaries` table |
| `local:memory/lifetime/{characterId}` | RETIRED (web-death C3); no live home — lifetime synthesis was TS-only (see §9) |
| `local:memory/echo-chips/{userId}` | RETIRED (web-death C3); live: daemon `crates/anima-core/src/memory/echo.rs` + `echo_chips` table |
| `local:director/sessions/{id}` | RETIRED (web-death C3); live: daemon director handling (`crates/anima-daemon/src/gateway.rs`) |
| `local:characters` | RETIRED (web-death C3); live: daemon `cards.*` |
| `local:providers` | RETIRED (web-death C3); live: daemon `providers.*` |
| `local:sync-metadata/*` | RETIRED (web-death C3; BYOS Batch D) — no live sync metadata |

### Binary Assets (localforage — separate IndexedDB)
| Asset | Key Pattern | Store File |
| :--- | :--- | :--- |
| Background images | `bg-{nanoid}` | RETIRED — `packages/stage-ui/src/stores/background.ts` (web-death C3); live: Flutter `features/stage/stage_scene_manager.dart` builtin scenes |
| Display models (VRM/Live2D/Spine/MMD) | `display-model-{nanoid}` | RETIRED — `packages/stage-ui/src/stores/display-models.ts` (web-death C3); live: daemon `display-model.resolve` + Flutter `model_asset_resolver.dart` |
| Stickers | `sticker-data-{id}` | RETIRED — `packages/stage-ui/src/stores/stickers.ts` (web-death C3); Rune: `apps/anima/src/stage/stickers.rs`; Flutter: `apps/flutter/lib/legacy/stickers/` |
| Custom VRM animations | `custom-vrma-animation-{id}` | RETIRED — `packages/stage-ui-three/src/stores/custom-vrm-animations.ts` (web-death C3); live: Flutter model stage (no custom-VRMA store) |

### Sync Engine
- **Orchestrator**: RETIRED — `packages/stage-ui/src/stores/sync-engine.ts` (web-death C3; BYOS/sync deleted Batch D). No live sync engine; daemon owns state.
- **Storage backends**: RETIRED — `ElectronFSClient` / `S3StorageClient` with the web tree.

---

## 6. Provider System

The former web architecture registered TTS, LLM, STT, vision and image generation backends as interchangeable “providers.”

The [provider catalog](./provider-catalog.md) records the deleted web registry. For current OpenAI-compatible routes and local engines see the [native registry guide](../.agents/skills/airi-provider-core-registry/SKILL.md). A saved account is not evidence of a supported adapter.

> **Modular Provider Registry (RETIRED):** the TS `defineProvider()` registry under `packages/stage-ui/src/libs/providers/` was deleted web-death C2 (`f5d2d3a2`, Batch F) + C3 (`f40c2d277`). The daemon and Flutter references below describe the legacy build. Rune uses `apps/anima/src/providers.rs` and `crates/anima-runtime/src/provider_tools.rs`.
| **Provider Registry & API** | RETIRED — `packages/stage-ui/src/libs/providers/providers/registry.ts` (web-death C2/C3). Live: daemon `providers.list`/`.save`/`.delete` + Flutter `providers_screen.dart` |
| **Provider Definitions** | RETIRED — `packages/stage-ui/src/libs/providers/providers/<provider-id>/index.ts` (web-death C2/C3). Live: `crates/anima-core/src/providers.rs` + `crates/anima-speech/src/lib.rs` (TTS registry) |
| **Provider Store & Catalog** | RETIRED — `packages/stage-ui/src/stores/provider-catalog.ts` (web-death C2/C3). Live: daemon `providers.catalog` RPC |
| **Provider Type Definitions** | RETIRED — `packages/stage-ui/src/libs/providers/types.ts` (web-death C2/C3). Live: `crates/anima-channel/src/wire.rs` provider DTOs + Flutter `features/providers/providers_engine.dart` (the former `speech_provider_registry.dart` retired in w7378 D2) |
| **Database Persistence Repo** | RETIRED — `packages/stage-ui/src/database/repos/providers.repo.ts` (web-death C3). Live: daemon `crates/anima-store` provider tables |

### Credential Contract (`requiresCredentials`) — RETIRED (web-death C2 `864e17d21` + C3 `f40c2d277`; historical contract below, live credential shapes in daemon `providers.*` + `crates/anima-channel/src/wire.rs`)

The provider credential contract is a **tri-state**, declared on both
`ProviderDefinition` (`libs/providers/types.ts`) and the converted
`ProviderMetadata` (`stores/providers/types.ts`):

| Value | Meaning | Key field | Blocks connection |
| :--- | :--- | :--- | :--- |
| `false` | Strictly keyless — accepts no key at all | hide | never |
| `{ optional: true }` | Works keyless, a key unlocks paid models / higher quotas | keep, marked optional | never |
| `true` | Key required | keep, marked required | until saved |
| `undefined` | Not declared — treated as required for `cloud`, keyless for `local` | keep | until saved |

**Why the third state.** `false` alone was overloaded across the codebase: some
gates read it as "no key is mandatory", others as "do not show a key field".
Free-tier gateways need both — e.g. Kilo serves `:free` models keyless, but the
same endpoint answers `401 PAID_MODEL_AUTH_REQUIRED` keyless for paid models. A
boolean cannot express "optional, and still show the field".

**Historical only — do not apply:** the TS helpers in `libs/providers/types.ts` are deleted; live credential handling is daemon `providers.*` + wire `hasCredentials` bits (`crates/anima-channel/src/wire.rs:266`):

```ts
isKeylessProvider(x) // strictly keyless, no field
isOptionalKeyProvider(x) // works keyless, field still applies
keylessOrOptionalKey(x) // either → usable without a saved key
```

The two predicates are deliberately distinct because they answer different
questions: `keylessOrOptionalKey` gates *connection* ("can this run now"),
while `isOptionalKeyProvider` gates *affordance* ("should the input still be
rendered"). Collapsing them into one `!== false`-style check is how the original
bug shipped — it also made `isProviderConfigured` a tautology.

In the deleted TS client, every credential gate went through one of these three helpers:
`stores/providers/selectors/config.ts`, `stores/providers/runtime/instances.ts`
(the keyless connect path), `stores/providers/runtime/validation.ts`, and the
onboarding consciousness/hearing steps.

> **Historical Kilo precedent:** `libs/providers/providers/kilo/index.ts` was the reference
> optional-key provider. Any provider declaring `requiresCredentials: true` whose
> free tier worked keyless migrated to `{ optional: true }`.

### Provider Contract — RETIRED (deleted web-death C2/C3; live contract is daemon `providers.*` RPC + wire DTOs in `crates/anima-channel/src/wire.rs`)
Every provider implements this shape (defined in `providers.ts`):
```typescript
interface ProviderMetadata {
  id: string
  category: 'chat' | 'embed' | 'speech' | 'transcription' | 'vision'
  tasks: string[]
  deployment: 'local' | 'cloud'
  defaultOptions: () => Record<string, unknown>
  createProvider: (config) => Provider | Promise<Provider>
  capabilities: {
    listModels?: (config) => Promise<ModelInfo[]>
    listVoices?: (config) => Promise<VoiceInfo[]>
    loadModel?: (config, hooks?) => Promise<void>
    getSpeechCapabilities?: (config) => Promise<SpeechCapabilitiesInfo | null>
    supportsSSML?: boolean
    supportsPitch?: boolean
  }
  validators: {
    validateProviderConfig: (config) => Promise<ProviderValidationResult>
  }
}
```

### Inference Protocol (Local Models) — RETIRED (deleted web-death C3 `f40c2d277`; live: daemon local-inference handlers + Flutter speech engines, see §6 notes above)
- **Protocol contract**: RETIRED — `packages/stage-ui/src/libs/inference/protocol.ts` (web-death C3)
- **Coordinator**: RETIRED — `packages/stage-ui/src/libs/inference/coordinator.ts` (web-death C3)
- **GPU Resource Coordinator**: RETIRED — `packages/stage-ui/src/libs/inference/gpu-resource-coordinator.ts` (web-death C3)
- **WebGPU detection**: RETIRED — `packages/stage-shared/src/webgpu/detect.ts` (web-death C3)
- **Workers vs Adapters**: RETIRED — `packages/stage-ui/src/workers/` + `libs/inference/adapters/` (web-death C3). Exception note (whisper worker under `libs/workers/`) is historical.

### Local TTS Reference (Kokoro) — RETIRED (deleted web-death C3 `f40c2d277`); live: `crates/anima-speech/src/client_kokoro.rs`
- **Worker**: RETIRED — `packages/stage-ui/src/workers/kokoro/worker.ts` (web-death C3)
- **Adapter**: RETIRED — `packages/stage-ui/src/libs/inference/adapters/kokoro.ts` (web-death C3)
- **Provider page**: RETIRED — `packages/stage-pages/src/pages/settings/providers/speech/kokoro-local.vue` (web-death C1)

### Local VLM reference (Moondream2)

For the optional download, follow `apps/anima/src/onboarding/pages.rs` through `crates/anima-runtime/src/downloads.rs` to the pinned catalog, transfer and cache. Verified bytes do not provide a Moondream inference engine or a screen source. Flutter vision and daemon handling are comparison material. The web implementation was retired in `f40c2d277`.
- **Worker**: RETIRED — `packages/stage-ui/src/workers/moondream/worker.ts` (web-death C3)
- **Adapter**: RETIRED — `packages/stage-ui/src/libs/inference/adapters/moondream.ts` (web-death C3)
- **Provider store**: RETIRED — `packages/stage-ui/src/stores/providers/moondream/index.ts` (web-death C3)
- **Provider page**: RETIRED — `packages/stage-pages/src/pages/settings/providers/chat/moondream-local.vue` (web-death C1)

### Local Web-RWKV — RETIRED as web surface (deleted web-death C3 `f40c2d277`); live RWKV work is native (`crates/anima-core` references) — see quantization design doc below
- **Worker**: RETIRED — `packages/stage-ui/src/workers/web-rwkv/worker.ts` (web-death C3)
- **Adapter**: RETIRED — `packages/stage-ui/src/libs/inference/adapters/web-rwkv.ts` (web-death C3)
- **Provider store**: RETIRED — `packages/stage-ui/src/stores/providers/web-rwkv/index.ts` (web-death C3)
- **Provider page**: RETIRED — `packages/stage-pages/src/pages/settings/providers/chat/web-rwkv.vue` (web-death C1)
- [RWKV WebGPU engine (historical)](./project-specialized-skills.md#retired-topics)
- **Quantization Architecture**: See [`docs/design-web-rwkv-quantization-architecture.md`](./design-web-rwkv-quantization-architecture.md). Always use `Session.from_prefab` for quantized models (Int8/NF4); `Session.from_reader` in-browser shader quantization corrupts weights.

---

## 7. Module System — RETIRED as TS stores (deleted web-death C3 `f40c2d277`); live module homes are daemon `crates/anima-core/src/` services + Flutter `apps/flutter/lib/features/{modules,speech,vision,providers}/` screens

AIRI's "modules" were feature domains stored in the deleted `packages/stage-ui/src/stores/modules/`. They came in two flavors:

### Card-Embedded Modules
These are serialized inside the AIRI card (`extensions.airi`) and travel with the character profile.

| Module | Store File | Config Location |
| :--- | :--- | :--- |
| **Consciousness (LLM)** | RETIRED — `packages/stage-ui/src/stores/modules/consciousness.ts` (web-death C3); live: daemon LLM handling + Flutter `features/modules/modules_screen.dart` (`consciousness` section) | `extensions.airi.modules.consciousness` (provider, model) |
| **Speech (TTS)** | RETIRED — `packages/stage-ui/src/stores/modules/speech.ts` (web-death C3); live: `crates/anima-speech` + Flutter `lib/speech/` | `extensions.airi.modules.speech` (provider, model, voice_id, pitch, rate, ssml, language) |
| **VRM** | (card editor only) RETIRED — Flutter cards screen | `extensions.airi.modules.vrm` (source: file/url) |
| **Live2D** | (card editor only) RETIRED — Flutter cards screen | `extensions.airi.modules.live2d` (source, expressions, model params, motion mappings) |
| **Artistry (Image Gen)** | RETIRED — `packages/stage-ui/src/stores/modules/artistry.ts` (web-death C3); image generation disabled (deprecated 2026-11-25) | `extensions.airi.artistry` (provider, model, prompt, spawnMode, autonomous) |
| **Generation** | (card editor only) RETIRED — Flutter cards screen | `extensions.airi.generation` (maxTokens, temperature, topP, contextWidth, compaction) |
| **Acting** | (card editor only) RETIRED — Flutter cards screen | `extensions.airi.acting` (modelExpressionPrompt, speechExpressionPrompt, idleAnimations) |
| **Heartbeats / Proactivity** | RETIRED — `packages/stage-ui/src/stores/proactivity.ts` (web-death C3); live: daemon heartbeat handling + `crates/anima-core/src/cards.rs` heartbeat config | `extensions.airi.heartbeats` (interval, prompt, schedule) |
| **Screen Watching** | RETIRED — `packages/stage-ui/src/stores/modules/screen-watcher.ts` (web-death C3); no persistent watcher in Rune; the separate Screen setup preview requires fresh consent | `extensions.airi.screenWatching` (sourceId, interval, gatingMode, sentinel, interestTags; see `docs/design-attention-ecology-screen-watching.md`) |
| **Short-Term Memory** | RETIRED — `packages/stage-ui/src/stores/memory-short-term.ts` (web-death C3); live: daemon `stmm.*` + `crates/anima-core/src/memory/short_term.rs` | `extensions.airi.shortTermMemory` (windowSize, tokenBudgetPerDay) |

### Standalone Modules
These use `localStorage` for settings and are **not** serialized inside the AIRI card.

| Module | Store File | Settings Page | Settings Key |
| :--- | :--- | :--- | :--- |
| **Hearing (STT)** | RETIRED — `packages/stage-ui/src/stores/modules/hearing.ts` (web-death C3); native: `crates/anima-stt` + Rune `apps/anima/src/voice.rs` | `modules/hearing` RETIRED (web-death C1) | `settings/hearing/*` (daemon section) |
| **Vision (VLM)** | RETIRED — `packages/stage-ui/src/stores/modules/vision.ts` (web-death C3); live: Flutter `features/vision/` | `modules/vision` RETIRED (web-death C1) | `settings/vision/*` (daemon section) |
| **Discord** | RETIRED — `packages/stage-ui/src/stores/modules/discord.ts` (web-death C3); live: daemon `discord.*` + Flutter `features/modules/discord_settings_patch.dart` | `modules/messaging-discord` RETIRED (web-death C1) | `settings/discord/*` (daemon section) |
| **Twitter** | RETIRED — `packages/stage-ui/src/stores/modules/twitter.ts` (web-death C3); no live home | — | `settings/twitter/*` RETIRED |
| **Live Session (Gemini)** | RETIRED — `packages/stage-ui/src/stores/modules/live-session.ts` (web-death C3); the later relay and direct session are also retired | `notice/gemini` RETIRED (web-death C1) | `settings/gemini/*` RETIRED |
| **Artistry Autonomous** | RETIRED — `packages/stage-ui/src/stores/modules/artistry-autonomous.ts` (web-death C3); image generation disabled | — | in-memory (director notes in IndexedDB) RETIRED |
| **Gaming: Factorio** | RETIRED — `packages/stage-ui/src/stores/modules/gaming-factorio.ts` (web-death C3); no live home | — | `settings/factorio/*` RETIRED |
| **System 1 (Jev / Laya)** | RETIRED — `packages/stage-ui/src/stores/modules/system-one.ts` (web-death C3; Laya Batch B `9322ccba6`); no live home | `modules/system-one` RETIRED (web-death C1) | `settings/system-one/*` RETIRED (fast non-autoregressive discrete decisions; see `docs/design-jev-integrations.md`) |

### Module Wiring Pattern — RETIRED (historical)
Each module historically followed:
1. A **Pinia store** in the deleted `stores/modules/` with `useLocalStorage`-backed settings (or IndexedDB via `storage`) — RETIRED web-death C3
2. A **provider adapter** in the provider system (for LLM/TTS/STT/Vision modules) — RETIRED web-death C2/C3; live: daemon `providers.*`
3. A **settings page** in the deleted `packages/stage-pages/src/pages/settings/modules/` (web-death C1) — live: Flutter `features/settings/` + `features/modules/`
4. For card-embedded modules: a slot in `extensions.airi.*` inside `AiriExtension` (live: `crates/anima-core/src/cards.rs`)

---

## 8. Audio Pipeline

### TTS Flow (Output) — RETIRED as web pipeline (deleted web-death C3 `f40c2d277`); live flow is daemon speech (`crates/anima-speech`) → Flutter `lib/speech/` playback (`speech_intent_queue.dart`, `pcm_player.dart`):
```text
LLM output text → VoiceProfile (effects + UST transforms) → SpeechProvider.speech().fetch() → Worker inference → PCM → WAV → Playback
```

Implementation guides: [speech runtime](../.agents/skills/airi-speech-runtime/SKILL.md) owns intents, host lifetime, cancellation and playback ordering; [conversational pacing](../.agents/skills/airi-conversational-pacing/SKILL.md) owns filler policy, preparation and answer handoff.

### Thinking filler recovery — historical web pipeline (retired in `f40c2d277`)

Rune Chat offers one reviewed card phrase for the next Send. Follow `apps/anima/src/chat/pacing.rs` into `crates/anima-runtime/src/chat/pacing.rs` and `voice/filler.rs`. Flutter's `features/speech/pacing_decisions.dart` and `features/speech/turn_pacing_controller.dart` are comparison sources. The cache recovery notes below describe the retired web implementation.

`libs/pacing/turn-pacing-coordinator.ts` keeps retry diagnostics (`cacheMissReason` / `cacheMissError`) separate from terminal `cutoffReason`; setting the latter on a recoverable miss prevents the playback bridge from admitting subsequent fillers. In `use-turn-pacing.ts`, coordinator cancellation callbacks stop bridge preparation/playback without recursively canceling the turn. `pacing-playback-bridge.ts` checks cancellation after cache lookup and decode, and persists fallback bytes only after successful decoding and duration validation. `maxFillerSynthesisBudgetMs` independently budgets uncached phrases, so saved `maxSynthesisBudgetMs` values only constrain dynamic asides. Keep the synthesis budget defaults and bounds aligned across `types/pacing.ts`, `types/card.schema.ts`, and the card editor.

### STT Flow (Input) — RETIRED as web pipeline (deleted web-death C3 `f40c2d277`)

For Rune dictation see the [audio pipeline](../.agents/skills/airi-audio-pipeline/SKILL.md). The flow below is historical:
```text
Microphone → VadDetector → AudioBuffer → STTProvider inference → text → chatOrchestrator.ingest
```

### Key Files — RETIRED entries marked inline; live homes noted per row
| Concept | Path |
| :--- | :--- |
| **Speech provider selection** | RETIRED — `packages/stage-ui/src/stores/modules/speech.ts` (web-death C3); live: daemon `providers.*` + Flutter `features/providers/providers_engine.dart` (the former `lib/speech/speech_provider_registry.dart` retired in w7378 D2) |
| **Hearing provider selection** | RETIRED — `packages/stage-ui/src/stores/modules/hearing.ts` (web-death C3); native: `crates/anima-runtime/src/engines.rs` + `crates/anima-stt` |
| **Speech runtime** | RETIRED — `packages/stage-ui/src/stores/speech-runtime.ts` (web-death C3); live: Flutter `speech_intent_queue.dart` + daemon `crates/anima-speech` |
| **Audio context / character speaking** | RETIRED — `packages/stage-ui/src/stores/audio.ts` (web-death C3); live: Flutter `lib/speech/` (amplitude/lip-sync) |
| **Audio input devices** | RETIRED — `packages/stage-ui/src/stores/settings/audio-device.ts` (web-death C3); live: Flutter `features/settings/` (`audio-device` section) |
| **Voice profiles** | The web localStorage key is retired. Rune Voice edits `voiceProfiles` inside the profile's `settings/speech` section, not a new store. |
| **UST processing** | Compare the native speech path above with the retained Flutter `lib/speech/ust_transform.dart`; do not introduce a second playback queue. |
| **Audio Studio** | [`feat-audio-studio.md`](./feat-audio-studio.md) — full spec for the voice profile management UI (historical) |
| **Kokoro worker** | RETIRED — `packages/stage-ui/src/workers/kokoro/worker.ts` (web-death C3); live: `crates/anima-speech/src/client_kokoro.rs` |
| **Kokoro adapter** | RETIRED — `packages/stage-ui/src/libs/inference/adapters/kokoro.ts` (web-death C3); live: `crates/anima-speech` client |
| **Whisper worker** | RETIRED — `packages/stage-ui/src/libs/workers/worker.ts` (web-death C3); live: `crates/anima-stt/src/stt/whisper_local.rs` |
| **Whisper adapter** | RETIRED — `packages/stage-ui/src/libs/inference/adapters/whisper.ts` (web-death C3); live: `crates/anima-stt` |
| **Audio Studio UST proposal** | [`proposal-higgs-audio-v3-tts-integration.md`](./proposal-higgs-audio-v3-tts-integration.md) (historical) |
| **MOSS-TTS-Nano proposal** | [`proposal-moss-tts-nano-provider-unified-webgpu.md`](./proposal-moss-tts-nano-provider-unified-webgpu.md) (historical) |
| **Conversational Pacing & Thinking Fillers proposal** | [`proposal-conversational-pacing-thinking-fillers.md`](./proposal-conversational-pacing-thinking-fillers.md) — historical proposal for dynamic fillers and reasoning cues. For Rune's one-send choice see [conversational pacing](../.agents/skills/airi-conversational-pacing/SKILL.md). |
| **GPT-SoVITS ONNX analysis** | [`analysis-gpt-sovits-onnx-webgpu-viability.md`](./analysis-gpt-sovits-onnx-webgpu-viability.md) — technical evaluation & ONNX WebGPU vetting checklist (historical) |
| **Text-to-Motion design** | [`design-text-to-motion.md`](./design-text-to-motion.md) (supercedes `proposal-text-to-vrma-system.md`) |
| **Audio pipelines (transcribe)** | RETIRED with the JS toolchain (waves 55–58); live transcription is `crates/anima-stt` + Flutter `speech/` |
| **Audio pipelines (general)** | RETIRED with the JS toolchain (waves 55–58); live audio is `crates/anima-speech` / `crates/anima-stt` + Flutter `speech/` |
| **Model drivers** | RETIRED with the JS toolchain (waves 55–58); live lip-sync is Flutter `speech/` + `crates/anima-render` |
---

## 9. Memory Systems

### Long-Term Memory (Text Journal) — RETIRED as TS store (web-death C3 `f40c2d277`); live: daemon `journal.*` + `crates/anima-core/src/memory/journal.rs`
- **Store**: RETIRED — `packages/stage-ui/src/stores/memory-text-journal.ts` (web-death C3)
- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/text-journal.repo.ts` — `local:memory/text-journal/{userId}` (web-death C3); live: daemon `journal.append`/`journal.search` + `crates/anima-store`
- **Tool integration**: RETIRED — `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/text-journal.ts` (deleted with `apps/stage-tamagotchi`, T3-5a); live: daemon tool bridge (`crates/anima-core/src/tool_bridge.rs`)
- **Search index**: RETIRED — `packages/stage-ui/src/libs/search/layered-memory.ts` (`Transformers.js` / Orama / Voy, `airi-search-index` IndexedDB) (web-death C3); live: daemon `retrieval.status` + `crates/anima-core/src/memory/retrieval.rs`

### Knowledge Graph (Entity Ledger) — RETIRED (deleted web-death C3 `f40c2d277`); no live home
- **Store**: RETIRED — `packages/stage-ui/src/stores/entity-ledger.ts` (web-death C3)
- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/entity-ledger.repo.ts` — `local:entity-ledger:{characterId}` (web-death C3)
- **Priming Engine**: RETIRED — `packages/stage-ui/src/libs/search/ledger-priming.ts` (web-death C3)
- **Core Lib**: RETIRED — `packages/stage-ui/src/libs/search/entity-ledger.ts` (web-death C3)
- **Inspector Modal**: RETIRED — `packages/stage-pages/src/pages/settings/modules/components/EntityDetailModal.vue` (web-death C1)

### Short-Term Memory (Daily Summaries) — RETIRED as TS store (web-death C3 `f40c2d277`); live: daemon `stmm.*` + `crates/anima-core/src/memory/short_term.rs`
- **Store**: RETIRED — `packages/stage-ui/src/stores/memory-short-term.ts` (web-death C3)
- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/short-term-memory.repo.ts` — `local:memory/short-term/{userId}` (web-death C3); live: daemon `summaries` table + `stmm.*` verbs
- **Settings**: Rune `apps/anima/src/settings/signals.rs`; retained Flutter comparison `apps/flutter/lib/legacy/settings/memory_signals_screen.dart`. The web settings page retired with the TypeScript client.
- **Config**: `extensions.airi.shortTermMemory` — `windowSize` (default 3) and `tokenBudgetPerDay` (default 1000) (live home: `crates/anima-core/src/cards.rs`)
- **Rebuilding**: `rebuildFromHistory()` and `rebuildToday()` (RETIRED web-death C3); live: daemon `stmm.rebuild` / `stmm.rebuild_today` / `stmm.ensure_yesterday`

### Lifetime Memory (Eternal Thread) — RETIRED (deleted web-death C3 `f40c2d277`); no live home (synthesis was TS-only)
- **Store**: RETIRED — `packages/stage-ui/src/stores/memory-lifetime.ts` (web-death C3)
- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/lifetime-memory.repo.ts` (web-death C3)
- **Provisioning session repo**: RETIRED — `packages/stage-ui/src/database/repos/provisioning-session.repo.ts` (web-death C3)
- **Pipeline** (historical):
  1. `collectSourceDocs()` aggregates data across three tiers: raw turn history (`chatSessionsRepo`), short-term memory blocks (`shortTermMemoryRepo`), long-term journal entries (`textJournalRepo`)
  2. Chunking processes documents in chunks defined by `contextLimitTokens` (~64K tokens default), extracting key facts using `ChunkArchiveJsonSchema`
  3. Base synthesis flattens facts and writes the first canonical profile via `buildBaseArchivePrompt` with `LifetimeArchiveJsonSchema`
  4. **Pass 1 (Dedupe & Core Framing)**: Compresses base content into bullet lists using `DistillPass1Schema`; desired bullet counts scaled dynamically by `ratio = targetTokens / 1000`
  5. **Pass 2 (Caveman Refinement)**: Final compaction to `targetTokens`, removing articles/pleasantries, pruning duplicates
- **Modals**: RETIRED — `packages/stage-pages/src/pages/settings/modules/components/LifetimeProvisioningModal.vue` | `LifetimeHistoryModal.vue` (web-death C1)

### Echo Chips — RETIRED as TS store (web-death C3 `f40c2d277`); live: daemon `crates/anima-core/src/memory/echo.rs` + `echo_chips` table
- **Store**: RETIRED — `packages/stage-ui/src/stores/echo-chips.ts` (web-death C3)
- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/echo-chips.repo.ts` — `local:memory/echo-chips/{userId}` (web-death C3); live: daemon `echo_chips` table
- **Salience Gate (provenance)**: Echo-Chips in the deleted TS design rode on a 0.1B RWKV-7 WebGPU state-vector salience sensor (Phase 4b provenance: L9–L11 Δh vote-2of3 @ 1.5× gave Recall 0.818 / Precision 0.90 / F1 0.857 / FPR 0.125). It marks high-intensity turns before the Echo-Chips batch is considered; the 0.1B model itself does **not** generate the tags (Phase 3 showed 0/14 structured output — capability ceiling on raw prompt completion). (Historical provenance retained.)

### Director Notes

[Director orchestration (historical)](./project-specialized-skills.md#retired-topics) covered Studio Base/Layer ownership, actor manifestations and decision/note lifecycle.

- **Repo**: RETIRED — `packages/stage-ui/src/database/repos/director-notes.repo.ts` — `local:director/sessions/{sessionId}` (web-death C3); live: daemon director handling (`crates/anima-daemon/src/gateway.rs`)
- **Autonomous execution**: RETIRED — `packages/stage-ui/src/stores/modules/artistry-autonomous.ts` (web-death C3); image generation disabled

### Proactivity / Heartbeats — RETIRED as TS store (web-death C3 `f40c2d277`); live: daemon heartbeat handling + `crates/anima-core/src/cards.rs` heartbeat config
- **Store**: RETIRED — `packages/stage-ui/src/stores/proactivity.ts` (web-death C3) — idle heartbeat loop, sensor compilation, registered tool resolution (historical)

### Peers & Nap-chat — RETIRED (deleted web-death C3 `f40c2d277`); no live home (Flutter `features/peers/peer_predicates.dart` also retired in w7378 D1)
- **Peer types & predicates**: RETIRED — `packages/stage-shared/src/peers.ts` (web-death C3); Flutter `peer_predicates.dart` retired in w7378 D1 with no replacement — do not look for live `Peer`/`isNapChatEligible` equivalents
- **Roster store**: RETIRED — `packages/stage-ui/src/stores/peers.ts` + repo `packages/stage-ui/src/database/repos/peers.repo.ts` — `local:peers/roster` (web-death C3); no live home
- **Nap-chat state**: RETIRED — `packages/stage-ui/src/stores/nap-chat.ts` + coordinator `packages/stage-ui/src/stores/nap-chat-coordinator.ts` (web-death C3); no live home
- **Dialog sessions**: RETIRED — per-pair nap-chat sessions in the `napchat` universe (`packages/stage-ui/src/stores/chat/session-store.ts` `createSession`) (web-death C3); live sessions: daemon `sessions.*`
- **Idle predicate**: RETIRED — `packages/stage-ui/src/stores/proactivity-telemetry.ts` (web-death C3); no live home

### Transport Seam (pluggable adapters) — RETIRED (deleted web-death C3 `f40c2d277` + T3-5a `7c945b5d4`); live transport is daemon WS/wss gateway (`crates/anima-daemon` + `crates/anima-channel`)
Canonical contract (upstream-aligned, historical):
- **Canonical module**: RETIRED — `packages/stage-shared/src/transport.ts` (web-death C3) — `TransportAdapter` interface: `TransportId` (`'cloudflare-edge' | 'libp2p-mesh' | 'loopback'`), `TransportStatus`, `TransportMessage<T>`, `TransportHandler<T>`, and the upstream lifecycle/delivery methods `start` / `stop` / `sendToPeer` / `broadcast` / `subscribe`. Also exports `CloudflareEdgeTransportConfig` and `createLoopbackTransport()`.
- **Optional sovereignty extras (fork-only, all optional so upstream adapters port verbatim)**: `TransportCapabilities` (`isLocalOnly`, `supportsMultiParty`, `supportsMeshGossip`, `requiresExternalRelay`) exposed as `capabilities?`, plus `initialize?`, `dispose?`, `publish?`. Sovereign builds gate relay-requiring adapters via `capabilities?.requiresExternalRelay`.
- **Back-compat shim**: RETIRED — `packages/stage-shared/src/transport-adapter.ts` (web-death C3)
- **Registry contract**: RETIRED — `packages/stage-shared/src/transport-registry.ts` (web-death C3)
- **Sovereign implementation**: RETIRED — `apps/stage-tamagotchi/src/main/services/airi/transport-registry.ts` (T3-5a `7c945b5d4`)
- **Adapters**: RETIRED — `apps/stage-tamagotchi/src/main/services/airi/libp2p/transport-adapter.ts` (T3-5a); `packages/stage-ui/src/libs/transport/cloudflare-edge-transport.ts`; `packages/stage-ui/src/libs/transport/embassy-socket.ts` (web-death C3)
- **Exports**: RETIRED — `packages/stage-shared/src/index.ts` + `package.json` `./transport` subpath (web-death C3)

---

## 10. Engine & Subsystems — RETIRED web rows marked inline (web-death C1/C3 + T3-5a); live homes are daemon `crates/anima-core/src/` + Flutter `apps/flutter/lib/`

| Concept | Path |
| :--- | :--- |
| **ACT Pipeline (Parser)** | RETIRED — `packages/stage-ui/src/composables/llm-marker-parser.ts` (web-death C3); live: daemon marker parsing (`crates/anima-daemon/src/events.rs`) + Flutter chat/stage decoders |
| **ACT Pipeline (Execution)** | RETIRED — `packages/stage-ui-three/src/composables/vrm/expression.ts` (web-death C3); live: `crates/anima-render/src/vrm/expression.rs` + Flutter `features/stage/model_expression.dart` |
| **Artistry / ComfyUI** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/widgets/providers/comfyui.ts` (T3-5a `7c945b5d4`); image generation disabled (deprecated 2026-11-25) |
| **Artistry Bridge** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/widgets/artistry-bridge.ts` (T3-5a); no live home |
| **Scene / Background Layer** | RETIRED — `packages/stage-ui/src/components/scenes/RendererStage.vue` (web-death C3) + `packages/stage-pages/src/pages/settings/scene/index.vue` (web-death C1); live: Flutter `features/stage/stage_screen.dart` + `ui/model_stage.dart` |
| **Background Picker Dialog** | RETIRED — `packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundPicker.vue` (web-death C3); live: Flutter `features/stage/stage_scene_manager.dart` |
| **Image Journal Store** | RETIRED — `packages/stage-ui/src/stores/background.ts` (web-death C3); live: Flutter stage scene/background state |
| **Stage Style / Gallery** | RETIRED — `packages/stage-pages/src/pages/settings/scene/index.vue` (web-death C1); live: Flutter `features/stage/` |
| **Model Position / Lights** | RETIRED — `packages/stage-ui/src/components/scenarios/settings/model-settings/vrm.vue` (web-death C3); live: Flutter model customizer screen |
| **Control Island State** | RETIRED — `packages/stage-ui/src/stores/settings/controls-island.ts` (web-death C3) + `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts` (T3-5a); live: daemon `settings/control-strip` + Flutter `stage_control_strip_state.dart` |
| **VRM Animations** | RETIRED — `packages/stage-ui-three/src/assets/vrm/animations/index.ts` + `packages/stage-ui-three/src/stores/model-store.ts` (web-death C3); live: `packages/flutter_anima_render` + Flutter `ui/model_stage.dart` |
| **Custom VRM Animations** | RETIRED — `packages/stage-ui-three/src/stores/custom-vrm-animations.ts` (web-death C3); no live equivalent (Flutter model stage has no custom-VRMA store) |
| **Spine Store** | RETIRED — `packages/stage-ui-spine/src/stores/spine.ts` (web-death C3); live: `crates/anima-render/src/spine/` + `packages/flutter_anima_render` |
| **MMD Store** | RETIRED — `packages/stage-ui-mmd/src/stores/mmd.ts` (web-death C3); live: `crates/anima-render/src/mmd_native/` + `packages/flutter_anima_render` |
| **Character Artistry DNA** | RETIRED — `packages/stage-ui/src/constants/prompts/character-defaults.ts` (web-death C3); native starter data: `crates/anima-runtime/src/onboarding/starters.rs`; Flutter reference: `apps/flutter/lib/legacy/onboarding/starter_cards.dart` |
| **STT / Microphone** | RETIRED — `apps/stage-tamagotchi/src/renderer/pages/index.vue` (T3-5a) + `apps/stage-web/src/pages/index.vue` (web-death C1); native: `apps/anima/src/voice.rs` + `crates/anima-runtime/src/device.rs` |
| **Gemini Live (Bidi WebSocket)** | RETIRED — `packages/stage-ui/src/stores/modules/live-session.ts` (web-death C3); no current relay or direct session |
| **LLM Meta-Tools** | RETIRED — `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/` (T3-5a); live: daemon tool bridge (`crates/anima-core/src/tool_bridge.rs`) |
| **Multi-Step Tool Gating** | RETIRED — `packages/stage-ui/src/stores/llm.ts` — `maxSteps: 10` (web-death C3); live: daemon chat/tool handling (`crates/anima-core/src/chat.rs`) |

### System Prompt Builder — RETIRED as TS stores (web-death C3 `f40c2d277`); live builder: daemon `crates/anima-core/src/chat.rs` (`build_system_prompt_with_persona` → `build_system_prompt_inner`) + grounding (`crates/anima-core/src/grounding.rs`)

The "system prompt builder" is the composition layer that templates all the moving parts — character card fields, acting prompts, artistry instructions, memory context, and runtime overlays (like dating sim storyline guidance) — into a single system prompt at runtime.

| Concept | Path |
| :--- | :--- |
| **Core builder** | RETIRED — `packages/stage-ui/src/stores/modules/airi-card.ts` — `buildSystemPrompt()` (line 1170) (web-death C3); live: daemon `crates/anima-core/src/chat.rs` (`build_system_prompt_with_persona`). Composed: `card.systemPrompt` + nickname + description + personality + scenario + greetings + acting prompts + artistry widget instruction + dating sim storyline (if active). |
| **Session enrichment** | RETIRED — `packages/stage-ui/src/stores/chat/session-store.ts` — `refreshActiveSystemMessage()` (line 745) (web-death C3); live: daemon `crates/anima-core/src/chat.rs` (`build_system_prompt_inner`) + `grounding.rs` memory injection. |
| **Short-term memory injection** | RETIRED — `packages/stage-ui/src/stores/chat/session-store.ts` — `buildShortTermMemoryContext()` (line 199) (web-death C3); live: daemon grounding STMM continuity (`crates/anima-core/src/grounding.rs`). |
| **Dating sim hooks** | RETIRED — `packages/stage-ui/src/stores/modules/airi-card.ts` — `buildSystemPrompt()` dating-sim check (web-death C3); live: daemon grounding + `crates/anima-core/src/dating_sim.rs` (core only, no verb) |
| **Producer composables** | RETIRED — `packages/stage-ui/src/composables/use-producer.ts` (web-death C3); no live home |
| **Artistry autonomous** | RETIRED — `packages/stage-ui/src/stores/modules/artistry-autonomous.ts` (web-death C3); image generation disabled |
| **Memory lifetime** | RETIRED — `packages/stage-ui/src/stores/memory-lifetime.ts` (web-death C3); no live home |
| **Live session** | RETIRED — `packages/stage-ui/src/stores/modules/live-session.ts` (web-death C3); no current relay |

### Dating Sim Engine — RETIRED as TS store/UI (web-death C3 `f40c2d277` + C1 `c2abbdff3`); live: pure core `crates/anima-core/src/dating_sim.rs` + `dating_sim_choices.rs` + Flutter `features/dating_sim/dating_screen.dart` (no daemon verb)

A game layer on top of the Actor Stage with deep Live2D integration. Implements Amagami-inspired mechanics (intimacy, tension, action points, time-of-day) with branching choices, storyline presets, and mood-driven character reactions.

| Concept | Path |
| :--- | :--- |
| **Store** | RETIRED — `packages/stage-ui/src/stores/dating-sim.ts` (web-death C3); live core: `crates/anima-core/src/dating_sim.rs` (`DatingSim`/`Variables`) + `dating_sim_choices.rs` (choice parser) |
| **Overlay UI** | RETIRED — `packages/stage-ui/src/components/scenes/DatingSimOverlay.vue` (web-death C3); live: Flutter `features/dating_sim/dating_screen.dart` |
| **Story Selector** | RETIRED — `packages/stage-ui/src/components/scenes/StorySelectorModal.vue` (web-death C3); live: Flutter dating screen |
| **Storyline presets** | RETIRED — `packages/stage-ui/src/constants/dating-sim/storylines.ts` (web-death C3); live: `crates/anima-core/src/storylines.rs` |
| **Settings page** | RETIRED — `packages/stage-pages/src/pages/settings/dating-sim.vue` (web-death C1); no live equivalent |
| **Renderer Stage integration** | RETIRED — `packages/stage-ui/src/components/scenes/RendererStage.vue` (web-death C3); live: Flutter stage surfaces |
| **Control Strip integration** | RETIRED — `packages/stage-ui/src/components/scenarios/layout/ControlStrip.vue` (web-death C3); live: Flutter control strip |

**Key types:** `GamePhase` (`'idle' | 'conversation' | 'map' | 'action'`), `MoodState` (`'low' | 'normal' | 'high' | 'max'`), `Choice` (historical; live core types in `crates/anima-core/src/dating_sim.rs`)

**Settings (localStorage):** `airi:dating-sim:game-mode` (`open_ended`/`goal_driven`), `airi:dating-sim:max-score`, `airi:dating-sim:max-turns-temp`, `airi:dating-sim:scenery-route`, `airi:dating-sim:show-choice-weights`, `airi:producer:context-depth` — RETIRED (web-death C3); no live settings keys

---

## 11. Discord Integration — RETIRED as Electrobun service (T3-5a `7c945b5d4`); live: daemon `discord.*` (`crates/anima-daemon/src/gateway.rs`) + Flutter modules screen

| Concept | Path |
| :--- | :--- |
| **Service (main process)** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/discord/index.ts` (T3-5a); live: daemon `discord.status`/`discord.start`/`discord.stop` (`gateway.rs`) |
| **Slash command definitions** | RETIRED — `packages/stage-ui/src/stores/modules/discord.ts` (`COMMANDS_VERSION` — currently `11`; bump on command-shape change to force re-registration) (web-death C3); no live equivalent recorded |
| **Settings store** | RETIRED — `packages/stage-ui/src/stores/modules/discord.ts` (web-death C3); live: daemon `settings/discord` section + Flutter `features/modules/discord_settings_patch.dart` |
| **Settings page** | RETIRED — `packages/stage-pages/src/pages/settings/modules/messaging-discord.vue` (web-death C1); live: Flutter `features/modules/modules_screen.dart` (Discord editor) |
| **Vision plumbing** | RETIRED — intercepted Discord attachments → `chatOrchestrator.ingest` as base64 (web-death C3); live: daemon chat ingest |
| **Tool call availability** | RETIRED — Discord messages flowed through the same `performSend` pipeline as desktop inputs; tools fell through to `toolsResolver.value` (`chat.ts:297`, `index.vue:728`) (web-death C3/T3-5a); live: daemon tool bridge |
| **Full spec** | [`feat-discord-revamp.md`](./archive/feat-discord-revamp.md) (historical) |
| **Architecture doc** | [`design-discord-bot-integration.md`](./archive/design-discord-bot-integration.md) (historical) |

---

## 12. MCP Architecture — RETIRED as Electrobun surface (T3-5a `7c945b5d4` + web-death C3 `f40c2d277`); live: daemon `mcp.*` verbs (`crates/anima-daemon/src/gateway.rs`) + `crates/anima-mcp` + Flutter `features/modules/mcp_config_screen.dart`

| Concept | Path |
| :--- | :--- |
| **Config file** | RETIRED — `%AppData%/airi/mcp.json` (Electrobun `userData`) (T3-5a); live: daemon `mcp.config.get`/`.set` |
| **Electrobun service manager** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/mcp-servers/index.ts` (T3-5a); live: `crates/anima-mcp/src/client.rs` (stdio client) |
| **IPC Eventa contracts** | RETIRED — `electronMcpListTools`, `electronMcpCallTool` in `apps/stage-tamagotchi/src/shared/eventa.ts` (T3-5a); live: daemon wire (`crates/anima-channel`) |
| **Renderer bridge** | RETIRED — `packages/stage-ui/src/stores/mcp-tool-bridge.ts` (web-death C3); live: daemon tool bridge |
| **Builtin meta-tools** | RETIRED — `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/mcp.ts` (T3-5a); live: daemon `mcp.tools_call` |
| **Settings** | RETIRED — `packages/stage-ui/src/stores/mcp.ts` (web-death C3); live: daemon `mcp.config.*` + Flutter `mcp_config_screen.dart` |
| **Google Search Grounding (Gemini)** | RETIRED — `packages/stage-ui/src/stores/modules/live-session.ts` (web-death C3); no current relay |

---

## 13. BroadcastChannels — RETIRED (deleted web-death C1/C3 + T3-5a `7c945b5d4`); live cross-surface sync is daemon WebSocket events (`crates/anima-channel` + Flutter `daemon_client`)

Cross-window communication historically relied on named `BroadcastChannel` instances. This was the **canonical registry** below — the source of truth was the (now deleted) code, not this table. Retained as historical evidence.

> ⚠️ **Two API styles coexisted.** Most channels used VueUse `useBroadcastChannel({ name })`; two used the raw `new BroadcastChannel(...)` constructor (`airi::beat-sync`, `dating-sim-sync`). **Naming was inconsistent** — three conventions were in use: `airi-kebab`, `airi:snake`, and the odd `airi::beat-sync` (double colon).
>
> **Ownership rules** (no `pinia-plugin-synced` in this fork): single persistence owner per namespace (`isMainWindow()` leader writes, secondaries `hydrateFromStorage()` + live deltas), follower-only secondaries, watchers never re-emit snapshots. Full SOPs in `airi-broadcast-channels` §2.5–2.7 (historical).

| Channel Name | Publisher / Domain | Purpose | Status |
| :--- | :--- | :--- | :--- |
| `airi-chat-input-bridge` | chat orchestrator | Ingestion pipeline — secondary windows post input to main window | RETIRED (web-death C3) |
| `airi-chat-stream` (`CHAT_STREAM_CHANNEL_NAME`) | `stores/chat/session-store.ts` (constant) | Streaming LLM deltas + journal refresh events across windows | RETIRED (web-death C3) |
| `airi-chat-present` | `scenes/ControlStripHost.vue` | Chat presence/active-state relay | RETIRED (web-death C3) |
| `airi-caption-overlay` | caption window | Caption text relay to the overlay window | RETIRED (web-death C3) |
| `airi:cards-sync` | `modules/airi-card.ts` | AIRI card modifications across windows | RETIRED (web-death C3) |
| `airi:background-sync` | `stores/background.ts` | Background image changes | RETIRED (web-death C3) |
| `airi:display-models-sync` | `stores/display-models.ts` | Display model import/deletion | RETIRED (web-death C3) |
| `airi:director-notes-sync` | director-notes system | Director note creation/archival (see §16) | RETIRED (web-death C3) |
| `airi:short-term-memory-sync` | `stores/memory-short-term.ts` | Short-term memory block updates | RETIRED (web-death C3) |
| `airi:lifetime-memory-sync` | `stores/memory-lifetime.ts` | Lifetime memory artifact changes | RETIRED (web-death C3) |
| `airi-stores-live2d` | `stage-ui-three/src/stores/model-store.ts` | **Three.js / VRM** model-store sync (misleading name — it is VRM, not Live2D) | RETIRED (web-death C3) |
| `airi-stores-stage-ui-live2d` | `stage-ui-live2d/src/stores/live2d.ts` | **Live2D** model-store sync (view updates, emotion/motion triggers) | RETIRED (web-death C3) |
| `airi-stores-stage-ui-spine` | `stage-ui-spine/src/stores/spine.ts` | **Spine** model animation-state sync | RETIRED (web-death C3) |
| `airi-stores-stage-ui-mmd` | `stage-ui-mmd/src/stores/mmd.ts` | **MMD/PMX** model animation-state sync | RETIRED (web-death C3) |
| `airi-stage-model-ready` | `renderer/pages/actor.vue` | Model-loaded handshake so secondary windows know the stage model is ready | RETIRED (T3-5a) |
| `airi-speaking-state` | `scenes/ControlStripHost.vue` | Character-speaking on/off relay for view sync | RETIRED (web-death C3) |
| `airi:stage-capture` | `settings/airi-card/CardListItem.vue` | Stage screenshot / capture request (avatar preview snapshots) | RETIRED (web-death C3) |
| `airi:stage-selfie-viewfinder` | `renderer/pages/actor.vue` | Selfie camera viewfinder overlay toggle (WYSIWYG selfie feature) | RETIRED (T3-5a) |
| `airi-intrusion-staging` | `stores/chat/intrusion-staging.ts` | Staged chat "intrusion"/proactive-message relay across windows | RETIRED (web-death C3) |
| `airi:context-bridge-dedupe` | `stores/mods/api/context-bridge.ts` | Dedupes context-bridge messages across windows | RETIRED (web-death C3) |
| `airi:store-reload` | `stores/sync-engine.ts` | Signals windows to reload in-memory store state after a sync/import | RETIRED (web-death C3) |
| `airi:artistry-processing-state` | `modules/artistry-autonomous.ts` | Artistry generation in-progress state relay | RETIRED (web-death C3) |
| `airi-theme-sync` | `packages/ui/src/composables/use-theme.ts` | Theme/hue changes across windows | RETIRED (purge batch v1 `8f252e5ac`) |
| `airi-control-strip-actions` | `renderer/pages/customizer.vue` | Control-strip customizer action bus | RETIRED (T3-5a/web-death C1) |
| `airi:custom-vrma-sync` | `stage-ui-three/src/stores/custom-vrm-animations.ts` | Custom VRMA animation import/deletion sync | RETIRED (web-death C3) |
| `airi::beat-sync` | `stage-shared/src/beat-sync/eventa.ts` | **(raw `new BroadcastChannel`, note `::`)** Audio beat detection & lip-sync amplitude relay across processes/windows | RETIRED (web-death C3) |
| `dating-sim-sync` | `stores/dating-sim.ts` | **(raw `new BroadcastChannel`)** Dating-sim game-state sync across windows; a dedicated `live2d-dsl-bridge` channel relays DSL motion commands | RETIRED (web-death C3) |
| `airi:inference:web-llm` | `stage-ui/src/libs/inference/adapters/web-llm-channel.ts` | Single-owner WebLLM coordinator (leader election over BroadcastChannel, preventing multi-window VRAM duplication) | RETIRED (web-death C3) |
| `airi:nan0:state-sync` | `stage-ui/src/stores/modules/nan0.ts` | Single-owner Nan0 cognition state sync (Main Stage Window leader broadcasts emotional vectors, reflex badges, and executive decisions to secondary windows like Chatbox) | RETIRED (web-death C3) |

---


## 14. Key Directories — RETIRED rows marked inline (web-death C1–C3 + T3-5a); live rows are daemon/Flutter and surviving packages

| Directory | Role |
| :--- | :--- |
| `packages/stage-ui` | RETIRED (web-death C3 `f40c2d277`) — was: core business logic, components, Pinia stores, database layer, inference |
| `packages/stage-ui/src/stores/modules/` | RETIRED (web-death C3) — was: all feature modules (consciousness, speech, hearing, vision, discord, artistry, etc.) |
| `packages/stage-ui/src/stores/chat/` | RETIRED (web-death C3) — was: chat-specific stores (session, stream, context, orchestrator) & decomposed pure helpers (error-formatter, tool-bridge, intrusions, grounding-assembler) |
| `packages/stage-ui/src/stores/providers/` | RETIRED (web-death C2/C3) — was: provider adapter helpers and converters |
| `packages/stage-ui/src/database/` | RETIRED (web-death C3) — was: `storage.ts` + `repos/` (persistence layer) |
| `packages/stage-ui/src/libs/inference/` | RETIRED (web-death C3) — was: protocol, coordinator, GPU resource tracking, per-model adapters |
| `packages/stage-ui/src/libs/search/` | RETIRED (web-death C3) — was: semantic search index (`layered-memory.ts`) |
| `packages/stage-ui/src/workers/` | RETIRED (web-death C3) — was: Web Worker implementations (kokoro, whisper, moss-nano) |
| `packages/stage-ui/src/composables/` | RETIRED (web-death C3) — was: business-oriented Vue composables |
| `packages/stage-ui/src/components/scenarios/` | RETIRED (web-death C3) — was: scenario-specific UI components |
| `packages/stage-ui-three` | RETIRED (web-death C3) — was: Three.js 3D rendering, VRM |
| `packages/stage-ui-live2d` | RETIRED (web-death C3) — was: Live2D rendering |
| `packages/stage-ui-spine` | RETIRED (web-death C3) — was: Spine rendering |
| `packages/stage-ui-mmd` | RETIRED (web-death C3) — was: MMD/PMX rendering (MikuMikuDance) |
| `packages/stage-ui-three-performance-runtime` | RETIRED (web-death C3) — was: performance runtime for three.js |
| `packages/stage-pages` | RETIRED (web-death C1 `c2abbdff3`) — was: shared settings pages, card editor, module pages |
| `packages/stage-shared` | RETIRED (web-death C3) — was: constants (`emotions.ts`, `events.ts`), utilities (`text.ts` — `healMozibake`) |
| `packages/stage-layouts` | RETIRED (web-death C1 `c2abbdff3`) — was: layout components shared across apps |
| `packages/ui` | RETIRED with the JS toolchain (waves 55–58) — was: reka-ui primitive components; no live UI package (Flutter owns the surface) |
| `packages/i18n` | RETIRED (web-death C3) — was: central translations (YAML managed via `scripts/yaml-manager.js`, also deleted waves 55–58); live strings in Flutter ARB `apps/flutter/lib/l10n/app_en.arb` (generated `app_localizations*.dart` alongside); no `crates/anima-i18n` crate exists |
| `packages/audio-pipelines-transcribe/` | RETIRED with the JS toolchain (waves 55–58) — was: audio transcription pipelines; live: `crates/anima-stt` |
| `packages/model-driver-lipsync/` | RETIRED with the JS toolchain (waves 55–58) — was: lipsync driver; live: Flutter `speech/` + `crates/anima-render` |
| `packages/model-driver-mediapipe/` | RETIRED with the JS toolchain (waves 55–58) — was: MediaPipe face/body tracking |
| `packages/plugin-protocol/` | RETIRED with the JS toolchain (waves 55–58) — was: plugin protocol definitions |
| `packages/plugin-sdk/` | RETIRED with the JS toolchain (waves 55–58) — was: plugin SDK |
| `packages/server-runtime/` | RETIRED with the JS toolchain (waves 55–58) — was: server runtime; live gateway is `crates/anima-channel` + `crates/anima-daemon` |
| `packages/server-sdk/` | RETIRED with the JS toolchain (waves 55–58) — was: server SDK |
| `packages/server-shared/` | RETIRED — Rust serde types in `crates/anima-channel/src/wire.rs` define the wire format. CI checks shared golden JSON with `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`. Flutter checks codec conformance in `apps/flutter/test/golden_fixtures_test.dart`. |
| `packages/stream-kit/` | RETIRED with the JS toolchain (waves 55–58) — was: streaming utilities |
| `packages/electron-eventa/` | RETIRED as active surface — Electron Eventa bindings (deleted waves 55–58; Electrobun app deleted web-death C1–C3) |
| `packages/font-*` | RETIRED with the JS toolchain (waves 55–58) — was: allseto, departure-mono, xiaolai font packages |
| `packages/flutter_anima_render` | Live — native render plugin (VRM/Spine/MMD channels, Linux) linking `crates/anima-render` |
| `apps/flutter` | Flutter — primary and sole active renderer on desktop and mobile (`lib/daemon_client/`, `lib/speech/`, `lib/features/`, `lib/ui/`); full stage surface including native character/model rendering. Holds view state and client-local audio only. |
| `godot/` | ❌ Retired 2026-11-25 — Godot purged from the active architecture by user decision; not a maintained surface or parity target. Historical research: `docs/research-godot-renderer-spike.md`. |
| `apps/stage-tamagotchi` | RETIRED — Electrobun app (main + renderer) deleted T3-5a `7c945b5d4` (web-death). Was: behaviour reference for the Flutter port. |
| `apps/stage-web` | RETIRED — Vue web UI deleted web-death C1 `c2abbdff3`. Was: behaviour reference for Flutter parity. Its former opt-in TS remote-sync backend (`apps/server`) has 0 tracked files at HEAD and is not a renderer dependency. |
| `apps/stage-pocket` | ❌ Purged 2026-11. Capacitor mobile app replaced by Flutter (`apps/flutter`), which ships to Android/iOS as a thin daemon client. |
| `apps/server` | RETIRED as web-stage backend — dedicated backend service for the deleted Web Stage topology (WebSocket channel server, API proxy, storage) (web-death C1). 0 tracked files at HEAD (`git ls-files apps/server` is empty); not required for Flutter/daemon topology. |
| `.github/workflows/deploy-frontends.yml` | RETIRED (deleted web-death C4 `ba26e1d8b`) — was: frontends CI deploy workflow |
| `docs/design-web-stage-pages-deployment.md` | Web Stage GitHub Pages deployment architecture & surface reference (historical) |
| `apps/stage-tamagotchi/src/main/services/airi/` | RETIRED (T3-5a) — was: main process services (discord, widgets, MCP) |
| `scripts/` | RETIRED — was: utility scripts (`yaml-manager.js`, `pr_summary.sh`); 0 tracked files under `scripts/` at HEAD (`git ls-files scripts/` is empty), deleted with the JS toolchain (waves 55–58) |
| `crates/` | Rust runtime core: `anima-daemon` (owns state; hosts the WS/wss gateway via `anima-channel`), `anima-core`, and domain crates (stt / llm / speech / render / store / sync / ...). The Slint native shell was removed; the Godot renderer is retired and Flutter is the sole active renderer. |
| `docs/` | Proposal docs, reference sheets, how-to guides |
| `docs/content/en/docs/` | User-guide source content for the external docs site (no in-app Flutter viewer; About links out) |
| `scripts/motion-export/` | RETIRED (historical lineage) — was: ONNX texture-export scripts (`compile_onnx.py`, `inspect_sampler.py`, `test_onnx_parity.py`); 0 tracked files under `scripts/` at HEAD |
| `docs/proposal-echo-chips-rwkv-synthesis.md` | Echo chips synthesis proposal (historical) |
| `docs/memory_lab/` | Memory-lab experimental docs (rich journal, activation, STMM/LTMM specs) (historical) |
| `docs/design-text-to-motion.md` | Supersedes `proposal-text-to-vrma-system.md` as canonical motion design |
| `docs/project-testing-parity.md` | RETIRED (wave57, 2026-12-14) — historical catalog of the deleted JS/Vitest suite (assertion boundaries, runner matrix, regression protection blueprint); kept as a historical record, not a live canonical test catalog |

---

## 15. Nicknames Index — RETIRED resolutions updated; live homes are Flutter/daemon (§§2–14)

| Nickname | Resolves To |
| :--- | :--- |
| **"chatbox"** | RETIRED — was `ChatArea.vue` / `InteractiveArea.vue` / `renderer/pages/chat.vue` (web-death C1/C3 + T3-5a); live: Flutter `features/chat/chat_screen.dart` |
| **"control strip" / "the strip"** | RETIRED — was `ControlStrip.vue` / `ControlStripHost.vue` (web-death C3); live: Flutter `features/stage/stage_control_strip.dart` |
| **"the island" / "original island" / "og island"** | ❌ Deprecated — was `controls-island/index.vue` (removed `e10223f2e`); its successor retired web-death C1–C3. Live analogue: Control Strip (§17). |
| **"the floating widget" / "the standalone window" / "the tamagotchi"** | RETIRED — was Actor Stage Window (`apps/stage-tamagotchi/src/main/windows/stage/`, `packages/stage-ui/src/components/scenes/RendererStage.vue`; formerly `scenes/Stage.vue`, §17) (T3-5a/web-death C3); live: Flutter stage screen |
| **"the rich journal"** | `design-prospective-rich-journal.md` (historical design doc) |
| **"dreaming"** | Memory consolidation via proactive idle tasks (historical; live heartbeat config in daemon `crates/anima-core/src/cards.rs`) |
| **"vibe indicator"** | RETIRED — was emotional dashboard in the chatbox (web-death C3); live: Flutter stage presence chip |
| **"pencil artistry"** | RETIRED — was `CardCreationTabArtistry.vue` (web-death C1); image generation disabled — no live equivalent |
| **"the staging_widgets thing"** | RETIRED — was `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/widgets.ts` (T3-5a); live: Flutter GenUI surfaces |
| **"the backends"** | RETIRED — was `packages/stage-ui/src/stores/providers.ts` (web-death C2/C3); live: daemon `providers.*` |
| **"the brain"** | RETIRED — was `packages/stage-ui/src/stores/modules/` (web-death C3); live: daemon `crates/anima-core/src/` services |
| **"chat bubble context menu"** | RETIRED — was `action-menu/index.vue` (web-death C3); live: Flutter chat bubble actions |
| **"bubble layer" / "user bubble layer"** | RETIRED — was `user-item.vue` (web-death C3); live: Flutter chat screen |
| **"edit mode"** | RETIRED — was inline editing inside `user-item.vue` (web-death C3); no live equivalent recorded |
| **"system prompt builder"** | RETIRED — was `buildSystemPrompt()` in `airi-card.ts` (core) + `refreshActiveSystemMessage()` in `session-store.ts` (enrichment); live: daemon `crates/anima-core/src/chat.rs` (§10). The composition layer templates character card, acting, artistry, memory, and runtime overlays into the final system prompt. |

---

## 16. Lessons Learned — RETIRED/HISTORICAL (web-death C1–C3 + T3-5a; retained as dated evidence, not live homes)

### Ingestion & Input Pipeline

- **Main vs. Secondary Windows**: The Main Window is the Control Strip (serving `/` or `#` route, where `isMainWindow` is `true`). Secondary windows (Chatbox `#/chat`, Actor Stage `#/actor`) are not the main window.
- **Fire-and-Forget Pitfall**: Input textareas in secondary windows call `chatStore.ingest`, which historically posted to the main window over `BroadcastChannel('airi-chat-input-bridge')`. If the main window was deadlocked or HMR-reloaded, the message was swallowed.
- **Verification Loop**: Each `ingest` generates a `clientMessageId`, returns a promise with a 5-second timeout watching for `session-updated` broadcasts. On timeout, the UI restores draft text and shows a toast.
- **Unicode Healing**: `healMozibake` in `packages/stage-shared/src/text.ts` repairs mis-decoded UTF-8 byte streams. Iterate by code point (`for (const char of text)`) not by index — supplementary plane characters (emojis, ZWJs) split into invalid surrogates under indexed access.
- **Shared Chat Composer logic**: The input ingestion pipelines for desktop layouts (`ChatArea.vue`) and mobile portrait views (`MobileInteractiveArea.vue`) are unified using the `useChatComposer` composable, ensuring synchronized attachments capabilities and safe chat error handling (preventing incorrect `.pop()` bugs when message ingestion rejections occur).

### OpenAI-Compatible Tool Calls (Bridging & Gateways)

- **Manual Tool Call Indexing**: When manually constructing a tool call object inside the orchestrator pipeline (e.g., for bridged tool executions generated by parsing token markers), you **MUST** include the `"index": 0` field in the `tool_calls` object. Strict OpenAI/DeepSeek API gateways (like Console Go / OpenCode) enforce validation schemas on tool chunk structures; omitting the `index` property results in an immediate `400 Bad Request: Upstream request failed` error, even if the payload's structure is otherwise correct.

### Toast Notifications & Event Bridging

1. Renderer invokes `electronShowToast` (`defineInvokeEventa` in `shared/eventa.ts`).
2. Main process (`apps/stage-tamagotchi/src/main/index.ts`) handles it, targets the visible Chatbox (fallback: Actor Stage → Control Strip), and emits `electronShowToastEvent`.
3. Target window's `App.vue` listens and calls `toast()` from `vue-sonner`.
4. **Eventa Context Pitfall**: `targetWin.webContents.send('eventa:event:electron:show-toast', payload)` bypasses Eventa's serializer. Correct dispatch:
   ```typescript
   const { context, dispose } = createContext(ipcMain, targetWin)
   context.emit(electronShowToastEvent, payload)
   dispose()
   ```

### Autonomous Artistry & Director Notes Sync

- **Flow**: LLM turn triggers `runArtistTask` → Director LLM grades visual interest (1-100) → saves `DirectorNote` via `recordDirectorDecision()` → `history.vue` reactively merges notes with chat messages, sorted by `createdAt`, rendered by `DirectorNoteBubble.vue`.
- **Cross-Window Sync**: Pinia stores are per-window. Writing to IndexedDB from one window doesn't update in-memory state in others. Fix: broadcast modifications over `BroadcastChannel('airi:director-notes-sync')` — each store instance listens, filters by active `sessionId`, and updates locally.

### Model Persistence & IndexedDB Serialization

- **Vue 3 Reactivity vs Native Binary Serialization**: `JSON.stringify()` on native Web API binary objects (`File`, `Blob`, `ArrayBuffer`) strips non-enumerable prototype getters and returns `{}`. Passing objects containing `File` references through `JSON.stringify(model)` destroys binary payloads on disk. Always un-proxy models using `toRaw(model)` and `toRaw(model.file)` before calling `localforage.setItem(id, cleanModel)`.
- **Eager Component Watchers on Store Data**: Attaching `{ deep: true }` watchers to store data inside UI wrapper components (`mmd.vue`, `live2d.vue`, `vrm-expressions.vue`) causes watchers to fire immediately when the component mounts on model selection or page navigation. Avoid eager persistence watchers in UI components — delegate storage actions to explicit store methods triggered by user events or debounced handlers.
- **Centralized Model Mapping Persistence**: Store model mappings (`emotionMappings`, `motionMappings`, `hiddenExpressions`, `hiddenMotions`, `favoriteExpressions`) directly on `DisplayModelFile` (1:1 with the model object) using a single store action (`displayModelsStore.updateDisplayModelMappings()`) to prevent scattered duplicate write paths.
- **Lightweight Model Catalog vs On-Demand Binary Loading**: Catalog items in `displayModels.value` carry lightweight metadata (name, format, tags, groups, previewImage) with `file: undefined` to prevent multi-megabyte `File`/`Blob` memory bloat across local models. Full model binary payloads must be loaded on-demand via `displayModelsStore.getDisplayModel(id)`.

### HMR & State Lifecycle Resilience

- **HMR State & Multi-Window Pitfalls**: Without `acceptHMRUpdate`, saving `.ts` store files triggers full page reloads across open Electron windows. Wiring soft HMR (`acceptHMRUpdate`) patches store state in-place, but requires 0A–0D taxonomy gates: (0A) Prerequisite module splits for multi-store files (`hearing.ts`, `character/index.ts`); (0B) Pure state stores; (0C) Vertical completion gate landing single `dispose` ledgers, `effectScope()` disposers, async epoch guards, and `acceptHMRUpdate` atomically in one change; (0D) Hard invalidation (`import.meta.hot.invalidate()`) for WebGPU allocators, workers, and AudioContext.
- **Key Mitigation Rules**: (1) Exactly ONE `import.meta.hot.dispose()` callback per module to prevent Vite `disposeMap` overwrites; (2) `hmrEpoch` checks post-await in streaming loops; (3) Controlled accept callbacks for ABI invalidation before store patching; (4) Repository-relative links and `cargo test --workspace --locked` execution.
- **Canonical Reference**: Full technical architecture, remedies, and mitigation strategies are documented in [`docs/project-hmr-resilience-architecture.md`](./project-hmr-resilience-architecture.md).

### Multi-Window Single-Leader Cognition (Nan0 & Stage Architecture)

- **Single-Owner Invariant**: `Nan0Kernel` is strictly owned, instantiated, and executed by the **Main Window (`#/`)**, where `isMainWindow()` is `true`. Secondary windows (such as Desktop Chatbox `#/chat` and Actor Stage `#/actor`) are UI display mirrors.
- **Why Secondary Windows Must NOT Run Nan0Kernel**: Instantiating a second kernel or running `prepareTurn()` in secondary windows creates split-brain state, duplicate System 1 shadow inference, double emotional decay, and competing `localStorage` writes.
- **Enforcement & Guard**: `ensureKernel()` and `prepareTurn()` explicitly enforce `if (!isMainWindow()) throw/warn`. Secondary windows hydrate on mount/card change via `hydrateFromStorage()` and receive live streaming state over `BroadcastChannel('airi:nan0:state-sync')`.
- **Regression Protection**: Tested under `packages/stage-ui/src/stores/modules/nan0.test.ts` ("strictly prohibits secondary windows from running prepareTurn or booting Nan0Kernel").

### Proactive Heartbeats vs. Dream State Gating Invariants

- **Heartbeats Are For Active Users**: Heartbeats represent an active desktop companion checking in periodically (`now - lastHeartbeatTime >= intervalMs`).
- **Presence Gate (`pauseWhenAfk`)**: The only presence gate on heartbeats is to prevent speaking to an empty desk (`idleTimeSec >= afkThresholdMinutes`, default 5m). When the user is away, heartbeats pause to conserve tokens and avoid talking to an empty room.
- **The Inverted Inactivity Antipattern (Deadlock)**: Never require the user to be inactive/idle (`idleTimeSec >= interval`) to trigger a heartbeat. Requiring continuous inactivity prevents the AI from speaking while the user is using the PC, and mathematically deadlocks with `pauseWhenAfk` whenever `intervalMinutes > afkThresholdMinutes`.
- **Dream State Is The Strict Inverse**: Background memory consolidation (`dreamState`) strictly requires the user to BE away (`strictAfkGating: true`, `idleTimeSec >= afkThresholdMinutes`). Never conflate Dream State's idle requirement with Heartbeats. Pure gating logic is centralized in `evaluateHeartbeatGating` (`proactivity-telemetry.ts`) and tested under `packages/stage-ui/src/stores/proactivity.test.ts`.

### Web-RWKV In-Browser Quantization (`from_reader` vs `from_prefab`)

- **The "Broken Kernel" Fallacy**: When testing quantized RWKV models in-browser, `Int8` and `NF4` via `Session.from_reader()` emit corrupted token salad. Do NOT conclude the WGSL quantization matrix-vector kernels are broken. The kernels run identically and cleanly in native Rust and in the browser.
- **Root Cause**: The compute shader quantization pass (`quantize_mat_int8.wgsl` / `quantize_mat_nf4.wgsl`) executed on-the-fly during `Session.from_reader()` suffers from buffer synchronization / workgroup race issues inside browser WebGPU, corrupting weights during quantization.
- **Canonical Remedy**: Deliver quantized models as pre-baked `.prefab` CBOR binaries loaded via `Session.from_prefab(bytes, SessionType.Chat)`. This bypasses in-browser quantization entirely, loads in ~5.8s, saves 38%–58% in download size and VRAM, and yields 100% coherent English with native `<think>` reasoning. Details in [`docs/design-web-rwkv-quantization-architecture.md`](./design-web-rwkv-quantization-architecture.md).

---

## 17. Deprecated & Removed Surfaces

> **Do not resurrect these paths.** They were removed deliberately. Cite them as deprecated; if you find a reference, retarget it to the current replacement.
>
> ⚠️ **Upstream Divergence Warning (`controls-island`)**: Upstream (`moeru-ai/airi`) still actively maintains and patches `controls-island` (e.g. Wayland hover fixes, menus). In this fork, the entire monolithic island was deleted in `e10223f2e` when the desktop architecture was decoupled into the standalone **Actor Stage** (`windows/stage`, `RendererStage.vue`) and **Control Strip** (`windows/main`, `ControlStrip.vue`). All upstream PRs or commits modifying `controls-island` are obsolete for this fork and must be ignored during upstream review. Both successors later retired with the web tree (web-death C1–C3 + T3-5a); live homes are §2/§14.

| Removed path | Removed in | Replaced by | Why removed |
| :--- | :--- | :--- | :--- |
| `apps/stage-tamagotchi/src/renderer/components/stage-islands/controls-island/index.vue` | `e10223f2e` | RETIRED successor — was `packages/stage-ui/src/components/scenes/ControlStripHost.vue` + settings stores (web-death C3); live: Flutter control strip (§2) | Control UI consolidated into the Control Strip + settings stores; stray "island" assets removed in the captions overhaul |
| `apps/stage-tamagotchi/src/renderer/components/stage-islands/controls-island/gemini-controls.vue` | `e10223f2e` | RETIRED successor — was `apps/stage-tamagotchi/src/renderer/pages/notice/gemini.vue` + `stores/modules/live-session.ts` (T3-5a/web-death C3); Flutter successor also retired | Gemini Bidi session UI moved to a dedicated `notice` panel, out of the island overlay |
| `packages/stage-ui/src/components/scenes/Stage.vue` | `0cd85fb09` | RETIRED successor — was `packages/stage-ui/src/components/scenes/RendererStage.vue` (web-death C3); live: Flutter `ui/model_stage.dart` | Stage/background layer rewritten; the WYSIWYG selfie/camera capture feature landed on `RendererStage.vue` |
| `apps/stage-web` + `packages/stage-ui*` + `packages/stage-pages` + `packages/stage-layouts` + `packages/stage-shared` | web-death C1 `c2abbdff3`, C2 `864e17d21`, C3 `f40c2d277` | Flutter `apps/flutter` + daemon `crates/` | Web tree deleted 2026-12-13; git history is the sole behaviour reference |
| `apps/stage-tamagotchi` | T3-5a `7c945b5d4` | Flutter `apps/flutter` + daemon gateway | Electrobun desktop deleted; daemon WS/wss is the data plane |

### Partially alive (name kept, surface changed) — all rows RETIRED below (web-death C1–C3 + T3-5a)

| Surface | Status | Current home |
| :--- | :--- | :--- |
| Control Strip / "the strip" / `controls-island` **store** | ❌ **RETIRED** (was Active) | Was: `packages/stage-ui/src/stores/settings/controls-island.ts` + `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts` + `ControlStripHost.vue` (web-death C3/T3-5a). Live: daemon `settings/control-strip` + Flutter `stage_control_strip_state.dart`. |
| `customizer` window / `pages/customizer.vue` | ❌ **RETIRED** (was Active) | Was: Control Strip customizer action bus `airi-control-strip-actions` (§13) (T3-5a/web-death C1). No live equivalent recorded. |
| `widgets` window / `artistry-bridge.ts` | ❌ **RETIRED** (was Active) | Was: `main/services/airi/widgets/` + `renderer/stores/tools/builtin/widgets.ts` (T3-5a). Live analogue: Flutter GenUI surfaces; image generation disabled. |

## Relevant Skills

Use the [Rune and runtime skill map](#rune-and-runtime-skill-map) for common tasks and the [full catalog](./project-specialized-skills.md) for domain guides.

## Historical TypeScript tooling

### Repo-Wide Lint Sweeps: The Regex Rule That Must Not Be Applied

- **Never rewrite a regex to satisfy `regexp/no-super-linear-backtracking`, `regexp/no-misleading-capturing-group`, `regexp/optimal-quantifier-concatenation`, `regexp/no-dupe-disjunctions` or `regexp/no-unused-capturing-group` without reading the surrounding test that pins behaviour.** A sweep that treated these as safe autofixes damaged two benchmark scripts and broke them silently — lint-clean, wrong. The two cases:
  - `scripts/tests/locomo-benchmark/span-reader.mjs` — the activity capture was made eager, which lost spans on newline inputs (`'i like playing chess\nand more'` returned `[]` instead of `['playing chess']`) and displaced the ranked candidate (correct answer moved from rank 0 to 1 and 2).
  - `scripts/expression-classifier-audit.ts` — `down`/`upper` were dropped from the alternation and `\d+` loosened to `\d`, so `ex_down`, `ex_u_down`, `ex_down_left` and `ex_xdown` stopped classifying as `procedural_eye`.
- **Verification that the rule is a false positive here**: both sites parse bounded data, not attacker input. `airi-card.ts` parses spine keys from `Object.keys()` of a card extension's expression map; `span-reader.mjs` parses benchmark evidence passages. Measured worst case with a 40 KB hostile input is 0.056 ms and 0.036 ms respectively — linear, not the polynomial blow-up the rule warns about. That is why `eslint.config.js` disables them globally rather than per-file, and why the comment there names the alternatives so a future sweep does not "helpfully" re-apply them.
- **Sweep collateral to check in every file**: `const all = …filter(x => x.usable).length` collapsing into the identical `const usable = …filter(x => x.usable).length` above it (silently breaks any "used / total" display); `lastIndexOf('[')` parsing replacing a regex (mis-parses nested brackets rather than rejecting them); deleted `describe` blocks and individual `expect(...)` assertions (the most dangerous class — a green suite with less coverage); `console.log`→`console.info` and `catch(e)`→`catch` are safe and mechanical; and event renames MUST be applied to both the `defineEmits` type and every listener/emit site, or the failure is silent at runtime.
- **Generated bundles are not source**: `packages/stage-ui/src/utils/spine-converter/SpineSkeletonDataConverter.js` (emscripten `Module(moduleArg = {})` prelude), `packages/stage-ui/src/workers/moss/tokenizer_sandbox.js` (`__esm`/`__defProp` prelude), `packages/stage-ui/src/workers/moss/browser_onnx_runtime.js`, and `packages/i18n/src/dist-lite/**` (gitignored build output) are machine-written and are exempted in `eslint.config.js`. Hand-linting them produces thousands of errors describing the generator's choices.
