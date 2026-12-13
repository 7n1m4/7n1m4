# AIRI Rosetta Stone

Concept-to-file-path index for rapid context retrieval. Use this to find where anything lives — UI, data, providers, modules, audio, memory, or the integration plumbing between them.

> **Architecture in one line (user-directed 2026-11-25, updated 2026-12-13):** the Rust daemon/backend is the single source of truth; **Flutter (`apps/flutter`) is the primary and sole active renderer on desktop and mobile**, including native character/model rendering. "Thin client" means no competing state writer, never a reduced UI surface. The Godot renderer was purged from the active architecture (historical files only); the Vue web UI and Electrobun desktop app were deleted 2026-12-13 (web-death C1 `c331e8ed`, C2 `f5d2d3a2`, C3 `f40c2d277`, C4 `ba26e1d8b`) and survive only in git history. **RETIRED entries:** any row below whose path points into `apps/stage-web`, `apps/stage-tamagotchi`, `packages/stage-ui*`, `packages/stage-pages`, `packages/stage-layouts`, or `packages/stage-shared` describes deleted code — treat it as historical evidence, not a live home. Live homes today are the Rust daemon (`crates/anima-daemon/src/gateway.rs` handlers, `crates/anima-core`, `crates/anima-channel`) and the Flutter client (`apps/flutter/lib/`). TS business-logic retirement (`airi-3cp`/`airi-h8du` remote-sync cutover) is a logic slice only; gateway trust gates remain in force. Canonical overview: [`docs/README.md`](./README.md); per-capability status: [`docs/feature-parity-checklist.md`](./feature-parity-checklist.md).
>
> **Relationship to `.agents/skills/`:** The skills directory contains deep-dive domain guides (staged entry points, pitfalls, SOPs). This Rosetta Stone is the dense index layer — use it to locate where something lives; load the corresponding skill for implementation procedure.

---

## 0. Reading Order & Index (Read This First)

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
> | Cross-window state sync — the **canonical BroadcastChannel registry (27 channels as of this pass)** | **13** |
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

- Live2D DSL / runtime — [`packages/live2d-runtime/src/dsl/README.md`](../packages/live2d-runtime/src/dsl/README.md) (live survivor); `packages/stage-ui-live2d/src/runtime/README.md` RETIRED (web-death C3)
- Captions & scenes / actor tokens — RETIRED with `packages/stage-ui/src/components/scenes/` (web-death C3); live homes `apps/flutter/lib/features/stage/` (`stage_caption_overlay.dart`, `head_tethered_caption.dart`)
- TTS transformer (UST) — RETIRED with `packages/stage-ui/src/stores/modules/README-speech-transformer.md` (web-death C3); live home `apps/flutter/lib/speech/ust_transform.dart`
- Storage / providers / text journal — RETIRED with `packages/stage-ui/src/{database,stores/providers}/README.md` (web-death C2/C3); live homes daemon `crates/anima-core/src/memory/` + `crates/anima-store`
- Cards / CCC / Spine / image journal — `packages/ccc/README.md` (live survivor); `packages/stage-pages/.../airi-card/README.md`, `packages/stage-ui-spine/README.md`, `packages/stage-ui/src/types/image-journal.ts` RETIRED (web-death C1/C3); live homes `apps/flutter/lib/features/{cards,models}/`, `crates/anima-core/src/cards.rs`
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
| **Web app entry** | RETIRED — `apps/stage-web/src/App.vue` (deleted web-death C1 `c331e8ed`). Live: Flutter `apps/flutter/lib/app.dart`. |
| **Main process services** | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/`. Live: daemon `crates/anima-daemon/src/gateway.rs` handlers. |

---

## 1b. Daemon core (Slice B, airi-uyz.8)

| Concept | Path | Notes |
| :--- | :--- | :--- |
| `CoreService` (daemon-owned core) | `crates/anima-daemon/src/core.rs` | Clone, Arc<Mutex<CoreInner>>; ONLY place daemon touches core state. `open(profile)` fails closed; `snapshot()`; `status_reply()`. |
| `Gateway` (holds core) | `crates/anima-daemon/src/gateway.rs` | `renderer_handlers(&self.core, &self.publisher, …)` (line 845) registers **75** `renderer.*` RPC handler insertions (`m.insert` at 900-2853; 75 distinct registered action names = 74 literals plus the dynamic `mcp.tools_call` loop): `core.status`, `providers.list`/`.save`/`.delete`/`.models`, `settings.get`/`.set`, `display-model.resolve`, `vault.status`/`.secret_key_policy`/`.archive.collect`/`.archive.inspect`/`.archive.apply`, `sessions.media.scrub`, `chat.send`/`.cancel`/`.history`, `stmm.list`/`.upsert`/`.rebuild`/`.delete`, `journal.append`/`.search`/`.delete`, `retrieval.status`, `cards.list`/`.get`/`.import`/`.create`/`.update`/`.delete`/`.metadata`/`.metadata.set`/`.outfits.set`, `sessions.list`/`.export`/`.import`/`.delete`/`.auto_title`/`.fork`/`.activate`/`.universe.set`, `mcp.list_servers`/`.tools_list`/`.tools_call`/`.call_tool`/`.config.get`/`.config.set`/`.status`/`.test`, `discord.status`/`.start`/`.stop`, `acp.run`/`.prompt`/`.list_agents`/`.list_sessions`. Mutating/exec verbs are gated by `allowActions: true` + loopback bind (`gated(...)`); `acp.list_agents`, `sessions.auto_title` and `providers.models` are stubs. `crates/anima-channel/src/dispatch.rs:310-317` separately registers **6** built-ins (`runtime.ping`, `runtime.status`, `gateway.config`, `gateway.auth`, `event.subscribe`, `event.unsubscribe`). |
| `CoreStatusReply` (wire DTO) | `crates/anima-channel/src/wire.rs` | additive, read-only, no secrets. |
| `core.status` (RPC action) | `crates/anima-channel/src/dispatch.rs` | resolves via renderer-handler registry by exact action name. |
| `GatewayClient::core_status` | `crates/anima-channel/src/client.rs` | mirrors `runtime_status`. |
| Daemon-vs-in-app gateway selection | RETIRED — `apps/stage-tamagotchi/src/main/services/airi/daemon-gateway.ts`. Live: Flutter `apps/flutter/lib/connection/connection_settings.dart` (daemon WS/wss gateway, port 6121). |
## 2. Core UI & Surfaces

| Concept | Path |
| :--- | :--- |
| **Control Strip** | `apps/flutter/lib/features/stage/stage_control_strip.dart` + `stage_control_strip_state.dart` (daemon `control_strip.dispatch`, see checklist) |
| **Actor Stage** | `apps/flutter/lib/features/stage/stage_screen.dart` + `apps/flutter/lib/ui/model_stage.dart` (native backend `packages/flutter_anima_render`) |
| **Chatbox** | `apps/flutter/lib/features/chat/chat_screen.dart` + `chat_composer_controller.dart` (daemon `chat.send`/`chat.history`/`chat.cancel`) |
| **Control Island (Original)** | ❌ **DEPRECATED / REMOVED** — `stage-islands/controls-island/` removed in `e10223f2e`; successor retired with web-death C1–C3. Live: Control Strip above. |
| **Gemini Control Island** | ❌ **DEPRECATED / REMOVED** — `gemini-controls.vue` removed in `e10223f2e`; successor retired web-death C3. Live: Flutter live-session surfaces under `apps/flutter/lib/features/speech/`. |
| **Whisperbox (Input)** | RETIRED — `packages/stage-ui/src/components/scenarios/chat/WhisperDock.vue` (web-death C3). Live: Flutter chat composer (`chat_composer_controller.dart`). |
| **Resource Island** | `apps/flutter/lib/features/stage/resource_status_island.dart` |
| **VRM Character** | `apps/flutter/lib/ui/model_stage.dart` + `packages/flutter_anima_render` (native VRM backend); legacy `stage-ui-three` RETIRED (web-death C3) |
| **Live2D Character** | `packages/live2d-runtime` (headless DSL runtime, live survivor) + Flutter stage surfaces; legacy `stage-ui-live2d` RETIRED (web-death C3) |
| **Live2D DSL Playground** | RETIRED — `apps/stage-web/src/pages/playground/live2d.vue` (web-death C1). Live harness: `scripts/tests/live2d-dsl-harness/` + `packages/live2d-runtime/src/testing/harness.ts`. |
| **Spine Character** | `packages/flutter_anima_render` (native Spine channel, Linux) + [`docs/design-spine-model.md`](./design-spine-model.md); legacy `stage-ui-spine` RETIRED (web-death C3) |
| **MMD Character** | `packages/flutter_anima_render` (native MMD channel, Linux); legacy `stage-ui-mmd` RETIRED (web-death C3) |
| **Gemini Panel** | RETIRED — `apps/stage-tamagotchi/src/renderer/pages/notice/gemini.vue` + `live-session.ts` (web-death C1/C3). Live: Flutter `apps/flutter/lib/features/speech/` live-session controller. |
| **System Tray** | RETIRED — `apps/stage-tamagotchi/src/main/tray/index.ts`. No live equivalent (Flutter host tray TBD). |
| **Caption Overlay** | `apps/flutter/lib/features/stage/stage_caption_overlay.dart` + `head_tethered_caption.dart` |
| **Widgets Host** | RETIRED as host windows (web-death C1); live GenUI surfaces `apps/flutter/lib/features/chat/genui_surface_controller.dart` |
| **Onboarding V3 (Canonical)** | `apps/flutter/lib/features/onboarding/` (18-step flow) \| Spec: [`docs/design-onboarding-v3.md`](./design-onboarding-v3.md). Legacy Vue surfaces RETIRED (web-death C1/C3). |

---

## 3. Settings & Editing

| Concept | Path |
| :--- | :--- |
| **AIRI Card Editor** | `apps/flutter/lib/features/cards/cards_screen.dart` (daemon `cards.*`); legacy `packages/stage-pages/.../airi-card/index.vue` RETIRED (web-death C1) |
| **Character Wizard (Guided)** | `apps/flutter/lib/features/onboarding/` (draft store + starter-card commit); legacy `guided.vue` RETIRED (web-death C1) |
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
| **Chat History (Host)** | `apps/flutter/lib/features/chat/chat_screen.dart` + `feed/chat_feed_controller.dart` (daemon `chat.history`); legacy `history.vue` RETIRED (web-death C3) |
| **Assistant Bubble** | `apps/flutter/lib/features/chat/chat_screen.dart` (message rendering); legacy `assistant-item.vue` RETIRED (web-death C3) |
| **User Bubble** | `apps/flutter/lib/features/chat/chat_screen.dart`; legacy `user-item.vue` RETIRED (web-death C3) |
| **Bubble Actions Menu** | `apps/flutter/lib/features/chat/chat_screen.dart` (action menu); legacy `action-menu/index.vue` RETIRED (web-death C3) |
| **Bubble Render Parts** | `apps/flutter/lib/features/chat/chat_message_display.dart` + GenUI surfaces (`genui_surface_controller.dart`); legacy `response-part.vue`/`tool-call-block.vue` RETIRED (web-death C3) |
| **Reasoning Drawer Width** | RETIRED — Vue `assistant-item.vue`/`response-part.vue` sizing rules (web-death C3); live sizing in Flutter `chat_screen.dart` |
| **Director Note Bubble** | RETIRED — `DirectorNoteBubble.vue` (web-death C3); live: Flutter chat feed (director notes via daemon events) |
| **Chat Layout (Widget)** | `apps/flutter/lib/features/chat/chat_screen.dart`; legacy `stage-layouts/ChatArea.vue` RETIRED (web-death C1) |
| **Journal Strip (Chips)** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter chat/memory screens |
| **Mood / Vibe Indicator** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter stage presence chip (`presence_status_chip.dart`) |
| **Toolbar Strip** | RETIRED — `InteractiveArea.vue` (web-death C1); live: Flutter chat composer |
| **Image Attachments (Drop Zone)** | `packages/ui/src/components/form/textarea/basic-text-area.vue` — file drop handling |

---

## 5. Data Layer & Persistence

The canonical reference for every storage key, type, and sync behavior is **[`docs/data-catalog.md`](./data-catalog.md)**. Below are the key entry points.

### Architecture
- **Unified storage layer**: RETIRED — `packages/stage-ui/src/database/storage.ts` (`unstorage`, IndexedDB `local:`/`outbox:`) deleted web-death C3. Live: daemon-owned persistence (`crates/anima-store`, `docs/data-catalog.md sessions/summaries/journal` tables); no client-side `local:*` writer survives.
- **Database repos**: RETIRED — `packages/stage-ui/src/database/repos/` (web-death C3). Live: daemon `crates/anima-store` + `crates/anima-core/src/memory/` repos.

### Key Namespaces (quick reference)
| Namespace | Stores | Sync Behavior |
| :--- | :--- | :--- |
| `local:airi-cards` | All character cards | Merged per-card by timestamp |
| `local:chat/sessions/{id}` | Full chat records | Merged messages + conflict detection |
| `local:chat/index/{userId}` | Session index (organized by character) | Merged per-session |
| `local:memory/text-journal/{userId}` | Long-term memory entries | Merged by ID |
| `local:memory/short-term/{userId}` | Daily summary blocks | Merged by ID |
| `local:memory/lifetime/{characterId}` | Eternal thread artifacts | Universe-scoped key (`{characterId}:{universeId}`); data merged by artifact id (LWW) |
| `local:memory/echo-chips/{userId}` | Semantic bursts | Merged by ID |
| `local:director/sessions/{id}` | Director notes | Full LWW, conflict-protected |
| `local:characters` | Community character catalog | Full LWW |
| `local:providers` | Provider configurations | Full LWW |
| `local:sync-metadata/*` | Internal sync tracking | Skipped by sync |

### Binary Assets (localforage — separate IndexedDB)
| Asset | Key Pattern | Store File |
| :--- | :--- | :--- |
| Background images | `bg-{nanoid}` | RETIRED — `packages/stage-ui/src/stores/background.ts` (web-death C3); live: Flutter `features/stage/stage_scene_manager.dart` builtin scenes |
| Display models (VRM/Live2D/Spine/MMD) | `display-model-{nanoid}` | RETIRED — `packages/stage-ui/src/stores/display-models.ts` (web-death C3); live: daemon `display-model.resolve` + Flutter `model_asset_resolver.dart` |
| Stickers | `sticker-data-{id}` | RETIRED — `packages/stage-ui/src/stores/stickers.ts` (web-death C3); live: Flutter `features/stickers/` |
| Custom VRM animations | `custom-vrma-animation-{id}` | RETIRED — `packages/stage-ui-three/src/stores/custom-vrm-animations.ts` (web-death C3); live: Flutter model stage (no custom-VRMA store) |

### Sync Engine
- **Orchestrator**: RETIRED — `packages/stage-ui/src/stores/sync-engine.ts` (web-death C3; BYOS/sync deleted Batch D). No live sync engine; daemon owns state.
- **Storage backends**: RETIRED — `ElectronFSClient` / `S3StorageClient` with the web tree.

---

## 6. Provider System

The provider architecture lets TTS, LLM, STT, vision, and image generation backends be registered as interchangeable "providers."

For a complete, categorized index of every registered provider, see **[`docs/provider-catalog.md`](./provider-catalog.md)**.

> **Modular Provider Registry (RETIRED):** the TS `defineProvider()` registry under `packages/stage-ui/src/libs/providers/` was deleted web-death C2 (`f5d2d3a2`, Batch F) + C3 (`f40c2d277`). Live registry: daemon `providers.*` RPC (`crates/anima-daemon/src/gateway.rs`) + Flutter `apps/flutter/lib/features/providers/providers_screen.dart`; provider definitions/catalog live in `crates/anima-core/src/providers.rs`.
| **Provider Registry & API** | RETIRED — `packages/stage-ui/src/libs/providers/providers/registry.ts` (web-death C2/C3). Live: daemon `providers.list`/`.save`/`.delete` + Flutter `providers_screen.dart` |
| **Provider Definitions** | RETIRED — `packages/stage-ui/src/libs/providers/providers/<provider-id>/index.ts` (web-death C2/C3). Live: `crates/anima-core/src/providers.rs` + `crates/anima-speech/src/lib.rs` (TTS registry) |
| **Provider Store & Catalog** | RETIRED — `packages/stage-ui/src/stores/provider-catalog.ts` (web-death C2/C3). Live: daemon `providers.catalog` RPC |
| **Provider Type Definitions** | RETIRED — `packages/stage-ui/src/libs/providers/types.ts` (web-death C2/C3). Live: `crates/anima-channel/src/wire.rs` provider DTOs + Flutter `speech_provider_registry.dart` |
| **Database Persistence Repo** | RETIRED — `packages/stage-ui/src/database/repos/providers.repo.ts` (web-death C3). Live: daemon `crates/anima-store` provider tables |

### Credential Contract (`requiresCredentials`)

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

**Use the helpers** in `libs/providers/types.ts`, never a raw comparison:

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

Every credential gate must go through one of these three helpers:
`stores/providers/selectors/config.ts`, `stores/providers/runtime/instances.ts`
(the keyless connect path), `stores/providers/runtime/validation.ts`, and the
onboarding consciousness/hearing steps.

> **Kilo precedent:** `libs/providers/providers/kilo/index.ts` is the reference
> optional-key provider. Any provider declaring `requiresCredentials: true` whose
> free tier works keyless should migrate to `{ optional: true }`.

### Provider Contract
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

### Inference Protocol (Local Models)
- **Protocol contract**: `packages/stage-ui/src/libs/inference/protocol.ts` — message types (`load-model`, `run-inference`, `cancel`, `unload-model`) and responses (`progress`, `model-ready`, `inference-result`, `error`).
- **Coordinator**: `packages/stage-ui/src/libs/inference/coordinator.ts` — serialized model loads via `getLoadQueue()`.
- **GPU Resource Coordinator**: `packages/stage-ui/src/libs/inference/gpu-resource-coordinator.ts` — VRAM bookkeeping, pressure telemetry, device-loss fallback.
- **WebGPU detection**: `packages/stage-shared/src/webgpu/detect.ts`.
- **Workers vs Adapters**: Worker implementations live in **`packages/stage-ui/src/workers/`** (`kokoro`, `web-llm`, `web-rwkv`, `vad`, `blip`, `moondream`, `attention-guard`, `background-removal`, `moss`, `pocket-tts`); thin **`adapters/`** in `libs/inference/` bridge workers → provider contract. **Exception**: `whisper` worker is at `libs/workers/worker.ts`, not under `workers/`.

### Local TTS Reference (Kokoro)
- **Worker**: `packages/stage-ui/src/workers/kokoro/worker.ts`
- **Adapter**: `packages/stage-ui/src/libs/inference/adapters/kokoro.ts` — uses load queue, GPU coordinator, device-loss promotion.
- **Provider page**: `packages/stage-pages/src/pages/settings/providers/speech/kokoro-local.vue`

### Local VLM Reference (Moondream2)
- **Worker**: `packages/stage-ui/src/workers/moondream/worker.ts`
- **Adapter**: `packages/stage-ui/src/libs/inference/adapters/moondream.ts` — uses `createGpuWorkerHost`, priority queuing, OOM circuit breaker.
- **Provider store**: `packages/stage-ui/src/stores/providers/moondream/index.ts` — `createMoondreamChatProvider` implementing `ChatProvider` with `/chat/completions` interception.
- **Provider page**: `packages/stage-pages/src/pages/settings/providers/chat/moondream-local.vue`

### Local LLM Reference (Web-RWKV)
- **Worker**: `packages/stage-ui/src/workers/web-rwkv/worker.ts` — WebGPU RNN executor using `@cryscan/web-rwkv-wasm`.
- **Adapter**: `packages/stage-ui/src/libs/inference/adapters/web-rwkv.ts` — manages OPFS cache, VRAM estimates, load tokens, and quantization resolution.
- **Provider store**: `packages/stage-ui/src/stores/providers/web-rwkv/index.ts` — `createWebRwkvChatProvider` with single-slot model caching and streaming chat loops.
- **Provider page**: `packages/stage-pages/src/pages/settings/providers/chat/web-rwkv.vue`
- **Domain skill**: [`.agents/skills/airi-rwkv-webgpu-engine/SKILL.md`](../.agents/skills/airi-rwkv-webgpu-engine/SKILL.md)
- **Quantization Architecture**: See [`docs/design-web-rwkv-quantization-architecture.md`](./design-web-rwkv-quantization-architecture.md). Always use `Session.from_prefab` for quantized models (Int8/NF4); `Session.from_reader` in-browser shader quantization corrupts weights.

---

## 7. Module System

AIRI's "modules" are feature domains stored in `packages/stage-ui/src/stores/modules/`. They come in two flavors:

### Card-Embedded Modules
These are serialized inside the AIRI card (`extensions.airi`) and travel with the character profile.

| Module | Store File | Config Location |
| :--- | :--- | :--- |
| **Consciousness (LLM)** | `packages/stage-ui/src/stores/modules/consciousness.ts` | `extensions.airi.modules.consciousness` (provider, model) |
| **Speech (TTS)** | `packages/stage-ui/src/stores/modules/speech.ts` | `extensions.airi.modules.speech` (provider, model, voice_id, pitch, rate, ssml, language) |
| **VRM** | (card editor only) | `extensions.airi.modules.vrm` (source: file/url) |
| **Live2D** | (card editor only) | `extensions.airi.modules.live2d` (source, expressions, model params, motion mappings) |
| **Artistry (Image Gen)** | `packages/stage-ui/src/stores/modules/artistry.ts` | `extensions.airi.artistry` (provider, model, prompt, spawnMode, autonomous) |
| **Generation** | (card editor only) | `extensions.airi.generation` (maxTokens, temperature, topP, contextWidth, compaction) |
| **Acting** | (card editor only) | `extensions.airi.acting` (modelExpressionPrompt, speechExpressionPrompt, idleAnimations) |
| **Heartbeats / Proactivity** | `packages/stage-ui/src/stores/proactivity.ts` (runtime) | `extensions.airi.heartbeats` (interval, prompt, schedule) |
| **Screen Watching** | `packages/stage-ui/src/stores/modules/screen-watcher.ts` (runtime) | `extensions.airi.screenWatching` (sourceId, interval, gatingMode, sentinel, interestTags; see `docs/design-attention-ecology-screen-watching.md`) |
| **Short-Term Memory** | `packages/stage-ui/src/stores/memory-short-term.ts` (runtime) | `extensions.airi.shortTermMemory` (windowSize, tokenBudgetPerDay) |

### Standalone Modules
These use `localStorage` for settings and are **not** serialized inside the AIRI card.

| Module | Store File | Settings Page | Settings Key |
| :--- | :--- | :--- | :--- |
| **Hearing (STT)** | `packages/stage-ui/src/stores/modules/hearing.ts` | `modules/hearing.vue` | `settings/hearing/*` |
| **Vision (VLM)** | `packages/stage-ui/src/stores/modules/vision.ts` | `modules/vision.vue` | `settings/vision/*` |
| **Discord** | `packages/stage-ui/src/stores/modules/discord.ts` | `modules/messaging-discord.vue` | `settings/discord/*` |
| **Twitter** | `packages/stage-ui/src/stores/modules/twitter.ts` | — | `settings/twitter/*` |
| **Live Session (Gemini)** | `packages/stage-ui/src/stores/modules/live-session.ts` | `notice/gemini.vue` | `settings/gemini/*` |
| **Artistry Autonomous** | `packages/stage-ui/src/stores/modules/artistry-autonomous.ts` | — | in-memory (director notes in IndexedDB) |
| **Gaming: Factorio** | `packages/stage-ui/src/stores/modules/gaming-factorio.ts` | — | `settings/factorio/*` |
| **System 1 (Jev / Laya)** | `packages/stage-ui/src/stores/modules/system-one.ts` | `modules/system-one.vue` | `settings/system-one/*` (fast non-autoregressive discrete decisions; see `docs/design-jev-integrations.md`) |

### Module Wiring Pattern
Each module typically follows:
1. A **Pinia store** in `stores/modules/` with `useLocalStorage`-backed settings (or IndexedDB via `storage`)
2. A **provider adapter** in the provider system (for LLM/TTS/STT/Vision modules)
3. A **settings page** in `packages/stage-pages/src/pages/settings/modules/`
4. For card-embedded modules: a slot in `extensions.airi.*` inside `AiriExtension`

---

## 8. Audio Pipeline

### TTS Flow (Output)
```text
LLM output text → VoiceProfile (effects + UST transforms) → SpeechProvider.speech().fetch() → Worker inference → PCM → WAV → Playback
```

Implementation guides: [speech runtime](../.agents/skills/airi-speech-runtime/SKILL.md) owns intents, host lifetime, cancellation and playback ordering; [conversational pacing](../.agents/skills/airi-conversational-pacing/SKILL.md) owns filler policy, preparation and answer handoff.

### Thinking filler recovery

`libs/pacing/turn-pacing-coordinator.ts` keeps retry diagnostics (`cacheMissReason` / `cacheMissError`) separate from terminal `cutoffReason`; setting the latter on a recoverable miss prevents the playback bridge from admitting subsequent fillers. In `use-turn-pacing.ts`, coordinator cancellation callbacks stop bridge preparation/playback without recursively canceling the turn. `pacing-playback-bridge.ts` checks cancellation after cache lookup and decode, and persists fallback bytes only after successful decoding and duration validation. `maxFillerSynthesisBudgetMs` independently budgets uncached phrases, so saved `maxSynthesisBudgetMs` values only constrain dynamic asides. Keep the synthesis budget defaults and bounds aligned across `types/pacing.ts`, `types/card.schema.ts`, and the card editor.

### STT Flow (Input)
```text
Microphone → VadDetector → AudioBuffer → STTProvider inference → text → chatOrchestrator.ingest
```

### Key Files
| Concept | Path |
| :--- | :--- |
| **Speech provider selection** | `packages/stage-ui/src/stores/modules/speech.ts` — active provider, model, voice, pitch, rate, SSML, language |
| **Hearing provider selection** | `packages/stage-ui/src/stores/modules/hearing.ts` — active provider, model, auto-send, detection mode (VAD/manual), device settings |
| **Speech runtime** | `packages/stage-ui/src/stores/speech-runtime.ts` — wraps `createSpeechPipelineRuntime()` |
| **Audio context / character speaking** | `packages/stage-ui/src/stores/audio.ts` — `audio-context` and `character-speaking` stores |
| **Audio input devices** | `packages/stage-ui/src/stores/settings/audio-device.ts` |
| **Voice profiles** | `settings/speech/voice-profiles` (localStorage) — `VoiceProfile[]` with effects (pitch, rate, volume, equalizer, ASMR, radio, robot, reverb, spatial) and UST (universal speech transformer) config |
| **UST processing** | Packaged within the provider fetch flow — strips asterisks, mutes narrative brackets, replaces tildes, strips emojis before text reaches TTS |
| **Audio Studio** | [`feat-audio-studio.md`](./feat-audio-studio.md) — full spec for the voice profile management UI |
| **Kokoro worker** | `packages/stage-ui/src/workers/kokoro/worker.ts` — reference local TTS implementation |
| **Kokoro adapter** | `packages/stage-ui/src/libs/inference/adapters/kokoro.ts` — load queue, GPU coordinator, device-loss promotion, WAV encoding |
| **Whisper worker** | `packages/stage-ui/src/libs/workers/worker.ts` — reference local STT implementation (note: lives under `libs/workers/`, NOT `workers/`) |
| **Whisper adapter** | `packages/stage-ui/src/libs/inference/adapters/whisper.ts` |
| **Audio Studio UST proposal** | [`proposal-higgs-audio-v3-tts-integration.md`](./proposal-higgs-audio-v3-tts-integration.md) |
| **MOSS-TTS-Nano proposal** | [`proposal-moss-tts-nano-provider-unified-webgpu.md`](./proposal-moss-tts-nano-provider-unified-webgpu.md) |
| **Conversational Pacing & Thinking Fillers proposal** | [`proposal-conversational-pacing-thinking-fillers.md`](./proposal-conversational-pacing-thinking-fillers.md) — dynamic audio thinking fillers, CoT cue interception, post-CoT text velocity |
| **GPT-SoVITS ONNX analysis** | [`analysis-gpt-sovits-onnx-webgpu-viability.md`](./analysis-gpt-sovits-onnx-webgpu-viability.md) — technical evaluation & ONNX WebGPU vetting checklist |
| **Text-to-Motion design** | [`design-text-to-motion.md`](./design-text-to-motion.md) (supercedes `proposal-text-to-vrma-system.md`) |
| **Audio pipelines (transcribe)** | `packages/audio-pipelines-transcribe/` — audio transcription pipeline implementations |
| **Audio pipelines (general)** | `packages/pipelines-audio/` — general audio pipeline utilities |
| **Model drivers** | `packages/model-driver-lipsync/` (lipsync) \| `packages/model-driver-mediapipe/` (face/body tracking) |

---

## 9. Memory Systems

### Long-Term Memory (Text Journal)
- **Store**: `packages/stage-ui/src/stores/memory-text-journal.ts`
- **Repo**: `packages/stage-ui/src/database/repos/text-journal.repo.ts` — `local:memory/text-journal/{userId}`
- **Tool integration**: `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/text-journal.ts` — exposes `create` and `search` actions to the LLM
- **Search index**: `packages/stage-ui/src/libs/search/layered-memory.ts` — `Transformers.js` / Orama / Voy, stored in separate `airi-search-index` IndexedDB

### Knowledge Graph (Entity Ledger)
- **Store**: `packages/stage-ui/src/stores/entity-ledger.ts`
- **Repo**: `packages/stage-ui/src/database/repos/entity-ledger.repo.ts` — `local:entity-ledger:{characterId}`
- **Priming Engine**: `packages/stage-ui/src/libs/search/ledger-priming.ts` — Turn knowledge extraction, System 1 zero-shot entity classification, candidate mention proposal
- **Core Lib**: `packages/stage-ui/src/libs/search/entity-ledger.ts` — in-memory normalized Maps (`entities`, `claims`, `sources`, `byAlias`, `byObjectPredicate`)
- **Inspector Modal**: `packages/stage-pages/src/pages/settings/modules/components/EntityDetailModal.vue` — cognitive audit trail, dialogue turn provenance, manual classification, noise deletion

### Short-Term Memory (Daily Summaries)
- **Store**: `packages/stage-ui/src/stores/memory-short-term.ts`
- **Repo**: `packages/stage-ui/src/database/repos/short-term-memory.repo.ts` — `local:memory/short-term/{userId}`
- **Settings**: `packages/stage-pages/src/pages/settings/modules/memory-short-term.vue`
- **Config**: `extensions.airi.shortTermMemory` — `windowSize` (default 3) and `tokenBudgetPerDay` (default 1000)
- **Rebuilding**: `rebuildFromHistory()` and `rebuildToday()` process daily buckets scoped to the character's `tokenBudgetPerDay`

### Lifetime Memory (Eternal Thread)
- **Store**: `packages/stage-ui/src/stores/memory-lifetime.ts`
- **Repo**: `packages/stage-ui/src/database/repos/lifetime-memory.repo.ts`
- **Provisioning session repo**: `packages/stage-ui/src/database/repos/provisioning-session.repo.ts`
- **Pipeline**:
  1. `collectSourceDocs()` aggregates data across three tiers: raw turn history (`chatSessionsRepo`), short-term memory blocks (`shortTermMemoryRepo`), long-term journal entries (`textJournalRepo`)
  2. Chunking processes documents in chunks defined by `contextLimitTokens` (~64K tokens default), extracting key facts using `ChunkArchiveJsonSchema`
  3. Base synthesis flattens facts and writes the first canonical profile via `buildBaseArchivePrompt` with `LifetimeArchiveJsonSchema`
  4. **Pass 1 (Dedupe & Core Framing)**: Compresses base content into bullet lists using `DistillPass1Schema`; desired bullet counts scaled dynamically by `ratio = targetTokens / 1000`
  5. **Pass 2 (Caveman Refinement)**: Final compaction to `targetTokens`, removing articles/pleasantries, pruning duplicates
- **Modals**: `packages/stage-pages/src/pages/settings/modules/components/LifetimeProvisioningModal.vue` | `LifetimeHistoryModal.vue`

### Echo Chips
- **Store**: `packages/stage-ui/src/stores/echo-chips.ts`
- **Repo**: `packages/stage-ui/src/database/repos/echo-chips.repo.ts` — `local:memory/echo-chips/{userId}`
- **Salience Gate (provenance)**: Echo-Chips now rides on a 0.1B RWKV-7 WebGPU state-vector salience sensor (Phase 4b provenance: L9–L11 Δh vote-2of3 @ 1.5× gave Recall 0.818 / Precision 0.90 / F1 0.857 / FPR 0.125). It marks high-intensity turns before the Echo-Chips batch is considered; the 0.1B model itself does **not** generate the tags (Phase 3 showed 0/14 structured output — capability ceiling on raw prompt completion).

### Director Notes

Implementation guide: [Director orchestration](../.agents/skills/airi-director-orchestration/SKILL.md) covers Studio Base/Layer ownership, actor manifestations and decision/note lifecycle.

- **Repo**: `packages/stage-ui/src/database/repos/director-notes.repo.ts` — `local:director/sessions/{sessionId}`
- **Autonomous execution**: `packages/stage-ui/src/stores/modules/artistry-autonomous.ts`

### Proactivity / Heartbeats
- **Store**: `packages/stage-ui/src/stores/proactivity.ts` — idle heartbeat loop, sensor compilation, registered tool resolution

### Peers & Nap-chat
- **Peer types & predicates**: `packages/stage-shared/src/peers.ts` — `Peer` (`SameAccountDevice` | `ExternalFriend`), `isNapChatEligible`, `isCompanionAllowedForFriend`, `resolveAmbassadorTagline`
- **Roster store**: `packages/stage-ui/src/stores/peers.ts` — `usePeersStore` (`roster`, `friends`, `devices`) | **Repo**: `packages/stage-ui/src/database/repos/peers.repo.ts` — `local:peers/roster`
- **Nap-chat state**: `packages/stage-ui/src/stores/nap-chat.ts` — `useNapChatStore` (controls, candidate selection, recap delivery) | **Coordinator**: `packages/stage-ui/src/stores/nap-chat-coordinator.ts` — `useNapChatCoordinatorStore` (trigger evaluation + turn state machine)
- **Dialog sessions**: per-pair nap-chat sessions live in the `napchat` universe (`universeId`), keyed by `napPeerId` on `ChatSessionMeta` — see `packages/stage-ui/src/stores/chat/session-store.ts` `createSession`
- **Idle predicate**: `packages/stage-ui/src/stores/proactivity-telemetry.ts` — `isUserAway(currentIdleSec?, afkThresholdMinutes)` (pure; an absent reading means the user is present)

### Transport Seam (pluggable adapters)
Canonical contract (upstream-aligned):
- **Canonical module**: `packages/stage-shared/src/transport.ts` — `TransportAdapter` interface: `TransportId` (`'cloudflare-edge' | 'libp2p-mesh' | 'loopback'`), `TransportStatus`, `TransportMessage<T>`, `TransportHandler<T>`, and the upstream lifecycle/delivery methods `start` / `stop` / `sendToPeer` / `broadcast` / `subscribe`. Also exports `CloudflareEdgeTransportConfig` and `createLoopbackTransport()`.
- **Optional sovereignty extras (fork-only, all optional so upstream adapters port verbatim)**: `TransportCapabilities` (`isLocalOnly`, `supportsMultiParty`, `supportsMeshGossip`, `requiresExternalRelay`) exposed as `capabilities?`, plus `initialize?`, `dispose?`, `publish?`. Sovereign builds gate relay-requiring adapters via `capabilities?.requiresExternalRelay`.
- **Back-compat shim**: `packages/stage-shared/src/transport-adapter.ts` re-exports `./transport` (legacy `@proj-anima/stage-shared/transport-adapter` imports keep resolving).
- **Registry contract**: `packages/stage-shared/src/transport-registry.ts` — `TransportRegistry` (`register` / `get` / `list` / `initialize(id, sovereign)`).
- **Sovereign implementation**: `apps/stage-tamagotchi/src/main/services/airi/transport-registry.ts` — `createTransportRegistry()`; refuses adapters with `requiresExternalRelay === true` in sovereign mode and calls `adapter.initialize ?? adapter.start`.
- **Adapters**: `apps/stage-tamagotchi/src/main/services/airi/libp2p/transport-adapter.ts` (`createLibp2pTransportAdapter`); `packages/stage-ui/src/libs/transport/cloudflare-edge-transport.ts`; `packages/stage-ui/src/libs/transport/embassy-socket.ts`.
- **Exports**: `packages/stage-shared/src/index.ts` re-exports `./transport` (and the legacy `./transport-adapter`); `packages/stage-shared/package.json` exposes a `./transport` subpath.

---

## 10. Engine & Subsystems

| Concept | Path |
| :--- | :--- |
| **ACT Pipeline (Parser)** | `packages/stage-ui/src/composables/llm-marker-parser.ts` |
| **ACT Pipeline (Execution)** | `packages/stage-ui-three/src/composables/vrm/expression.ts` |
| **Artistry / ComfyUI** | `apps/stage-tamagotchi/src/main/services/airi/widgets/providers/comfyui.ts` |
| **Artistry Bridge** | `apps/stage-tamagotchi/src/main/services/airi/widgets/artistry-bridge.ts` |
| **Scene / Background Layer** \| `packages/stage-ui/src/components/scenes/RendererStage.vue` (Layer) \| `packages/stage-pages/src/pages/settings/scene/index.vue` (UI) |
| **Background Picker Dialog** | `packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundPicker.vue` |
| **Image Journal Store** | `packages/stage-ui/src/stores/background.ts` |
| **Stage Style / Gallery** | `packages/stage-pages/src/pages/settings/scene/index.vue` |
| **Model Position / Lights** | `packages/stage-ui/src/components/scenarios/settings/model-settings/vrm.vue` |
| **Control Island State** \| `packages/stage-ui/src/stores/settings/controls-island.ts` (Shared) \| `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts` (Renderer) |
| **VRM Animations** \| `packages/stage-ui-three/src/assets/vrm/animations/index.ts` (Assets) \| `packages/stage-ui-three/src/stores/model-store.ts` (State) |
| **Custom VRM Animations** | `packages/stage-ui-three/src/stores/custom-vrm-animations.ts` |
| **Spine Store** | `packages/stage-ui-spine/src/stores/spine.ts` — model loading, animation state |
| **MMD Store** | `packages/stage-ui-mmd/src/stores/mmd.ts` — model loading, animation state |
| **Character Artistry DNA** | `packages/stage-ui/src/constants/prompts/character-defaults.ts` |
| **STT / Microphone** \| `apps/stage-tamagotchi/src/renderer/pages/index.vue` (Tamagotchi) \| `apps/stage-web/src/pages/index.vue` (Web) |
| **Gemini Live (Bidi WebSocket)** | `packages/stage-ui/src/stores/modules/live-session.ts` |
| **LLM Meta-Tools** | `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/` |
| **Multi-Step Tool Gating** | `packages/stage-ui/src/stores/llm.ts` — `maxSteps: 10` |

### System Prompt Builder

The "system prompt builder" is the composition layer that templates all the moving parts — character card fields, acting prompts, artistry instructions, memory context, and runtime overlays (like dating sim storyline guidance) — into a single system prompt at runtime.

| Concept | Path |
| :--- | :--- |
| **Core builder** | `packages/stage-ui/src/stores/modules/airi-card.ts` — `buildSystemPrompt()` (line 1170). Composes: `card.systemPrompt` + nickname + description + personality + scenario + greetings + acting prompts + artistry widget instruction + dating sim storyline (if active). Exported as computed `systemPrompt` on the store. |
| **Session enrichment** | `packages/stage-ui/src/stores/chat/session-store.ts` — `refreshActiveSystemMessage()` (line 745). Takes the base system prompt and further injects memory context (short-term summaries, lifetime memory), environmental awareness, and context awareness. Manages persona blocks (head + tail) to prevent prompt pollution across sessions. |
| **Short-term memory injection** | `packages/stage-ui/src/stores/chat/session-store.ts` — `buildShortTermMemoryContext()` (line 199). Slices daily summaries by `windowSize` and appends as hidden context. |
| **Dating sim hooks** | `packages/stage-ui/src/stores/modules/airi-card.ts` — `buildSystemPrompt()` checks `datingSimStore.enabled` and `activeStoryline`, then injects: storyline premise, character appearances for the story, scene/setting. Disables the default `card.scenario` when dating sim is active. |
| **Producer composables** | `packages/stage-ui/src/composables/use-producer.ts` — composes system prompts for interactive roleplay scenarios. |
| **Artistry autonomous** | `packages/stage-ui/src/stores/modules/artistry-autonomous.ts` — composes system prompts for visual interest grading. |
| **Memory lifetime** | `packages/stage-ui/src/stores/memory-lifetime.ts` — composes system prompts for the lifetime memory synthesis pipeline. |
| **Live session** | `packages/stage-ui/src/stores/modules/live-session.ts` — injects `systemPrompt` into Gemini Live WebSocket context. |

### Dating Sim Engine

A game layer on top of the Actor Stage with deep Live2D integration. Implements Amagami-inspired mechanics (intimacy, tension, action points, time-of-day) with branching choices, storyline presets, and mood-driven character reactions.

| Concept | Path |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/stores/dating-sim.ts` — game state, variables, choices, settings, mood computation |
| **Overlay UI** | `packages/stage-ui/src/components/scenes/DatingSimOverlay.vue` — renders choices, subtitles, game HUD on stage |
| **Story Selector** | `packages/stage-ui/src/components/scenes/StorySelectorModal.vue` — curated storyline presets picker |
| **Storyline presets** | `packages/stage-ui/src/constants/dating-sim/storylines.ts` — preset definitions |
| **Settings page** | `packages/stage-pages/src/pages/settings/dating-sim.vue` |
| **Renderer Stage integration** | `packages/stage-ui/src/components/scenes/RendererStage.vue` — listens for dating-sim events (motion triggers, expression changes, costume swaps) |
| **Control Strip integration** | `packages/stage-ui/src/components/scenarios/layout/ControlStrip.vue` — adjusts stage size when dating sim is on/off |

**Key types:** `GamePhase` (`'idle' | 'conversation' | 'map' | 'action'`), `MoodState` (`'low' | 'normal' | 'high' | 'max'`), `Choice`

**Settings (localStorage):** `airi:dating-sim:game-mode` (`open_ended`/`goal_driven`), `airi:dating-sim:max-score`, `airi:dating-sim:max-turns-temp`, `airi:dating-sim:scenery-route`, `airi:dating-sim:show-choice-weights`, `airi:producer:context-depth`

---

## 11. Discord Integration

| Concept | Path |
| :--- | :--- |
| **Service (main process)** | `apps/stage-tamagotchi/src/main/services/airi/discord/index.ts` |
| **Slash command definitions** | `packages/stage-ui/src/stores/modules/discord.ts` (`COMMANDS_VERSION` — currently `11`; bump on command-shape change to force re-registration) |
| **Settings store** | `packages/stage-ui/src/stores/modules/discord.ts` |
| **Settings page** | `packages/stage-pages/src/pages/settings/modules/messaging-discord.vue` |
| **Vision plumbing** | Intercepts Discord attachments → `chatOrchestrator.ingest` as base64 |
| **Tool call availability** | Discord messages flow through the same `performSend` pipeline as desktop inputs. Tools are NOT passed explicitly by the Discord store, but `chat.ts:297` falls through to `toolsResolver.value` (set to `builtinTools` at `index.vue:728`). All built-in tools (text journal, widgets, stickers, MCP, dating sim) are available from Discord. The only exception is VLM turns (image attachments) — tools are stripped for all sources, not just Discord. |
| **Full spec** | [`feat-discord-revamp.md`](./feat-discord-revamp.md) |
| **Architecture doc** | [`design-discord-bot-integration.md`](./design-discord-bot-integration.md) |

---

## 12. MCP Architecture

| Concept | Path |
| :--- | :--- |
| **Config file** | `%AppData%/airi/mcp.json` (Electrobun `userData`) |
| **Electrobun service manager** | `apps/stage-tamagotchi/src/main/services/airi/mcp-servers/index.ts` — stdio connection, lifecycle, tool listing/delegation |
| **IPC Eventa contracts** | `electronMcpListTools`, `electronMcpCallTool` in `apps/stage-tamagotchi/src/shared/eventa.ts` |
| **Renderer bridge** | `packages/stage-ui/src/stores/mcp-tool-bridge.ts` — exposes `listTools()`, `callTool()`, `getRuntimeStatus()` cross-window via `window.__AIRI_MCP_BRIDGE__` |
| **Builtin meta-tools** | `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/mcp.ts` — `mcp_list_tools`, `mcp_call_tool` |
| **Settings** | `packages/stage-ui/src/stores/mcp.ts` — server command, args, connected state |
| **Google Search Grounding (Gemini)** | `packages/stage-ui/src/stores/modules/live-session.ts` — conditioned on `isGroundingEnabled` |

---

## 13. BroadcastChannels

Cross-window communication relies on named `BroadcastChannel` instances. This is the **canonical registry** — the source of truth is the code (`grep -r "BroadcastChannel" packages apps`), not this table; keep both in sync when adding a channel.

> ⚠️ **Two API styles coexist.** Most channels use VueUse `useBroadcastChannel({ name })`; two use the raw `new BroadcastChannel(...)` constructor (`airi::beat-sync`, `dating-sim-sync`). **Naming is inconsistent** — three conventions are in use: `airi-kebab`, `airi:snake`, and the odd `airi::beat-sync` (double colon). Match the exact existing string when adding a sender or receiver; do not "normalize."
>
> **Ownership rules** (no `pinia-plugin-synced` in this fork): single persistence owner per namespace (`isMainWindow()` leader writes, secondaries `hydrateFromStorage()` + live deltas), follower-only secondaries, watchers never re-emit snapshots. Full SOPs in `airi-broadcast-channels` §2.5–2.7.

| Channel Name | Publisher / Domain | Purpose |
| :--- | :--- | :--- |
| `airi-chat-input-bridge` | chat orchestrator | Ingestion pipeline — secondary windows post input to main window |
| `airi-chat-stream` (`CHAT_STREAM_CHANNEL_NAME`) | `stores/chat/session-store.ts` (constant) | Streaming LLM deltas + journal refresh events across windows |
| `airi-chat-present` | `scenes/ControlStripHost.vue` | Chat presence/active-state relay |
| `airi-caption-overlay` | caption window | Caption text relay to the overlay window |
| `airi:cards-sync` | `modules/airi-card.ts` | AIRI card modifications across windows |
| `airi:background-sync` | `stores/background.ts` | Background image changes |
| `airi:display-models-sync` | `stores/display-models.ts` | Display model import/deletion |
| `airi:director-notes-sync` | director-notes system | Director note creation/archival (see §16) |
| `airi:short-term-memory-sync` | `stores/memory-short-term.ts` | Short-term memory block updates |
| `airi:lifetime-memory-sync` | `stores/memory-lifetime.ts` | Lifetime memory artifact changes |
| `airi-stores-live2d` | `stage-ui-three/src/stores/model-store.ts` | **Three.js / VRM** model-store sync (misleading name — it is VRM, not Live2D) |
| `airi-stores-stage-ui-live2d` | `stage-ui-live2d/src/stores/live2d.ts` | **Live2D** model-store sync (view updates, emotion/motion triggers) |
| `airi-stores-stage-ui-spine` | `stage-ui-spine/src/stores/spine.ts` | **Spine** model animation-state sync |
| `airi-stores-stage-ui-mmd` | `stage-ui-mmd/src/stores/mmd.ts` | **MMD/PMX** model animation-state sync |
| `airi-stage-model-ready` | `renderer/pages/actor.vue` | Model-loaded handshake so secondary windows know the stage model is ready |
| `airi-speaking-state` | `scenes/ControlStripHost.vue` | Character-speaking on/off relay for view sync |
| `airi:stage-capture` | `settings/airi-card/CardListItem.vue` | Stage screenshot / capture request (avatar preview snapshots) |
| `airi:stage-selfie-viewfinder` | `renderer/pages/actor.vue` | Selfie camera viewfinder overlay toggle (WYSIWYG selfie feature) |
| `airi-intrusion-staging` | `stores/chat/intrusion-staging.ts` | Staged chat "intrusion"/proactive-message relay across windows |
| `airi:context-bridge-dedupe` | `stores/mods/api/context-bridge.ts` | Dedupes context-bridge messages across windows |
| `airi:store-reload` | `stores/sync-engine.ts` | Signals windows to reload in-memory store state after a sync/import |
| `airi:artistry-processing-state` | `modules/artistry-autonomous.ts` | Artistry generation in-progress state relay |
| `airi-theme-sync` | `packages/ui/src/composables/use-theme.ts` | Theme/hue changes across windows |
| `airi-control-strip-actions` | `renderer/pages/customizer.vue` | Control-strip customizer action bus |
| `airi:custom-vrma-sync` | `stage-ui-three/src/stores/custom-vrm-animations.ts` | Custom VRMA animation import/deletion sync |
| `airi::beat-sync` | `stage-shared/src/beat-sync/eventa.ts` | **(raw `new BroadcastChannel`, note `::`)** Audio beat detection & lip-sync amplitude relay across processes/windows |
| `dating-sim-sync` | `stores/dating-sim.ts` | **(raw `new BroadcastChannel`)** Dating-sim game-state sync across windows; a dedicated `live2d-dsl-bridge` channel relays DSL motion commands |
| `airi:inference:web-llm` | `stage-ui/src/libs/inference/adapters/web-llm-channel.ts` | Single-owner WebLLM coordinator (leader election over BroadcastChannel, preventing multi-window VRAM duplication) |
| `airi:nan0:state-sync` | `stage-ui/src/stores/modules/nan0.ts` | Single-owner Nan0 cognition state sync (Main Stage Window leader broadcasts emotional vectors, reflex badges, and executive decisions to secondary windows like Chatbox) |

---


## 14. Key Directories

| Directory | Role |
| :--- | :--- |
| `packages/stage-ui` | Core business logic, components, Pinia stores, database layer, inference |
| `packages/stage-ui/src/stores/modules/` | All feature modules (consciousness, speech, hearing, vision, discord, artistry, etc.) |
| `packages/stage-ui/src/stores/chat/` | Chat-specific stores (session, stream, context, orchestrator) & decomposed pure helpers (error-formatter, tool-bridge, intrusions, grounding-assembler) |
| `packages/stage-ui/src/stores/providers/` | Provider adapter helpers and converters |
| `packages/stage-ui/src/database/` | `storage.ts` + `repos/` (persistence layer) |
| `packages/stage-ui/src/libs/inference/` | Protocol, coordinator, GPU resource tracking, per-model adapters |
| `packages/stage-ui/src/libs/search/` | Semantic search index (`layered-memory.ts`) |
| `packages/stage-ui/src/workers/` | Web Worker implementations (kokoro, whisper, moss-nano) |
| `packages/stage-ui/src/composables/` | Business-oriented Vue composables |
| `packages/stage-ui/src/components/scenarios/` | Scenario-specific UI components |
| `packages/stage-ui-three` | Three.js 3D rendering, VRM |
| `packages/stage-ui-live2d` | Live2D rendering |
| `packages/stage-ui-spine` | Spine rendering |
| `packages/stage-ui-mmd` | MMD/PMX rendering (MikuMikuDance) |
| `packages/stage-ui-three-performance-runtime` | Performance runtime for three.js |
| `packages/stage-pages` | Shared settings pages, card editor, module pages |
| `packages/stage-shared` | Constants (`emotions.ts`, `events.ts`), utilities (`text.ts` — `healMozibake`) |
| `packages/stage-layouts` | Layout components shared across apps |
| `packages/ui` | Primitive components built on reka-ui |
| `packages/i18n` | Central translations (YAML managed via `scripts/yaml-manager.js`) |
| `packages/audio-pipelines-transcribe/` | Audio transcription pipelines |
| `packages/model-driver-lipsync/` | Lipsync driver for model expressions |
| `packages/model-driver-mediapipe/` | MediaPipe driver for face/body tracking |
| `packages/plugin-protocol/` | Plugin protocol definitions |
| `packages/plugin-sdk/` | Plugin SDK for extensions |
| `packages/server-runtime/` | Server runtime (powers services/ and plugins/) |
| `packages/server-sdk/` | Server SDK |
| `packages/server-shared/` | Shared server types |
| `packages/stream-kit/` | Streaming utilities |
| `packages/electron-eventa/` | Electron Eventa bindings |
| `packages/font-*` | Font packages (allseto, departure-mono, xiaolai) |
| `apps/flutter` | Flutter — primary and sole active renderer on desktop and mobile (`lib/daemon_client/`, `lib/speech/`, `lib/features/`, `lib/ui/`); full stage-UI surface including native character/model rendering. Holds view state and client-local audio only. |
| `godot/` | ❌ Retired 2026-11-25 — Godot purged from the active architecture by user decision; not a maintained surface or parity target. Historical research: `docs/research-godot-renderer-spike.md`. |
| `apps/stage-tamagotchi` | Electrobun app (main + renderer). Behaviour reference for the Flutter port; re-backed to the daemon when it answers on the session bus, with an in-app fallback elsewhere. Its TS shell is parity-gated, not a second renderer. |
| `apps/stage-web` | Vue web UI — behaviour reference for Flutter parity, hosted at `/airi/web-stage/` on GitHub Pages via `.github/workflows/deploy-frontends.yml` (build with `pnpm run build:web:pages`). Its opt-in TS remote-sync backend (`apps/server`) is a separate business-logic slice under the maintainer-approved, in-progress `airi-3cp`/`airi-h8du` cutover, not a renderer dependency. |
| `apps/stage-pocket` | ❌ Purged 2026-11. Capacitor mobile app replaced by Flutter (`apps/flutter`), which ships to Android/iOS as a thin daemon client. |
| `apps/server` | Dedicated backend service for the Web Stage (`apps/stage-web`) topology (WebSocket channel server, API proxy, storage). Required for web-stage deployments. |
| `.github/workflows/deploy-frontends.yml` | Frontends CI deploy workflow (builds Docs to `/airi/` root and Web Stage to `/airi/web-stage/`; local build via `pnpm run build:pages`) |
| `docs/design-web-stage-pages-deployment.md` | Web Stage GitHub Pages deployment architecture & surface reference |
| `apps/stage-tamagotchi/src/main/services/airi/` | Main process services (discord, widgets, MCP) |
| `scripts/` | Utility scripts (`yaml-manager.js`, `pr_summary.sh`) |
| `crates/` | Rust runtime core: `anima-daemon` (owns state; hosts the WS/wss gateway via `anima-channel`), `anima-core`, and domain crates (stt / llm / speech / render / store / sync / ...). The Slint native shell was removed; the Godot renderer is retired and Flutter is the sole active renderer. |
| `docs/` | Proposal docs, reference sheets, how-to guides |
| `docs/content/en/docs/` | In-app manual content |
| `scripts/motion-export/` | ONNX texture-export lineage (`compile_onnx.py`, `inspect_sampler.py`, `test_onnx_parity.py`) |
| `docs/proposal-echo-chips-rwkv-synthesis.md` | Echo chips synthesis proposal |
| `docs/memory_lab/` | Memory-lab experimental docs (rich journal, activation, STMM/LTMM specs) |
| `docs/design-text-to-motion.md` | Supersedes `proposal-text-to-vrma-system.md` as canonical motion design |
| `docs/project-testing-parity.md` | Canonical test suite catalog, assertion boundaries, runner matrix, and regression protection blueprint |

---

## 15. Nicknames Index

| Nickname | Resolves To |
| :--- | :--- |
| **"chatbox"** | `ChatArea.vue` / `InteractiveArea.vue` / `renderer/pages/chat.vue` |
| **"control strip" / "the strip"** | `ControlStrip.vue` / `ControlStripHost.vue` (always-on-top status bar / mini-control tray) |
| **"the island" / "original island" / "og island"** | ❌ Deprecated — was `controls-island/index.vue` (removed `e10223f2e`). Now resolves to the Control Strip (`ControlStripHost.vue`) — see §17. |
| **"the floating widget" / "the standalone window" / "the tamagotchi"** | Actor Stage Window — window manager `apps/stage-tamagotchi/src/main/windows/stage/`, UI `packages/stage-ui/src/components/scenes/RendererStage.vue` (formerly `scenes/Stage.vue`, §17). |
| **"the rich journal"** | `design-prospective-rich-journal.md` |
| **"dreaming"** | Memory consolidation via proactive idle tasks |
| **"vibe indicator"** | Emotional dashboard in the chatbox |
| **"pencil artistry"** | `CardCreationTabArtistry.vue` |
| **"the staging_widgets thing"** | `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/widgets.ts` |
| **"the backends"** | `packages/stage-ui/src/stores/providers.ts` |
| **"the brain"** | `packages/stage-ui/src/stores/modules/` |
| **"chat bubble context menu"** | `action-menu/index.vue` |
| **"bubble layer" / "user bubble layer"** | `user-item.vue` |
| **"edit mode"** | Inline editing inside `user-item.vue` |
| **"system prompt builder"** | `buildSystemPrompt()` in `airi-card.ts` (core) + `refreshActiveSystemMessage()` in `session-store.ts` (enrichment). The composition layer that templates character card, acting, artistry, memory, and runtime overlays into the final system prompt. |

---

## 16. Lessons Learned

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
- **Key Mitigation Rules**: (1) Exactly ONE `import.meta.hot.dispose()` callback per module to prevent Vite `disposeMap` overwrites; (2) `hmrEpoch` checks post-await in streaming loops; (3) Controlled accept callbacks for ABI invalidation before store patching; (4) Repository-relative links and `pnpm -F @proj-anima/stage-tamagotchi dev` execution.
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
> ⚠️ **Upstream Divergence Warning (`controls-island`)**: Upstream (`moeru-ai/airi`) still actively maintains and patches `controls-island` (e.g. Wayland hover fixes, menus). In this fork, the entire monolithic island was deleted in `e10223f2e` when the desktop architecture was decoupled into the standalone **Actor Stage** (`windows/stage`, `RendererStage.vue`) and **Control Strip** (`windows/main`, `ControlStrip.vue`). All upstream PRs or commits modifying `controls-island` are obsolete for this fork and must be ignored during upstream review.

| Removed path | Removed in | Replaced by | Why removed |
| :--- | :--- | :--- | :--- |
| `apps/stage-tamagotchi/src/renderer/components/stage-islands/controls-island/index.vue` | `e10223f2e` | `packages/stage-ui/src/components/scenes/ControlStripHost.vue` + settings stores `packages/stage-ui/src/stores/settings/controls-island.ts` (shared) & `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts` (renderer) | Control UI consolidated into the Control Strip + settings stores; stray "island" assets removed in the captions overhaul |
| `apps/stage-tamagotchi/src/renderer/components/stage-islands/controls-island/gemini-controls.vue` | `e10223f2e` | `apps/stage-tamagotchi/src/renderer/pages/notice/gemini.vue` + `stores/modules/live-session.ts` | Gemini Bidi session UI moved to a dedicated `notice` panel, out of the island overlay |
| `packages/stage-ui/src/components/scenes/Stage.vue` | `0cd85fb09` | `packages/stage-ui/src/components/scenes/RendererStage.vue` | Stage/background layer rewritten; the WYSIWYG selfie/camera capture feature landed on `RendererStage.vue` |

### Partially alive (name kept, surface changed)

| Surface | Status | Current home |
| :--- | :--- | :--- |
| Control Strip / "the strip" / `controls-island` **store** | ✅ **Active** | `packages/stage-ui/src/stores/settings/controls-island.ts` (shared) + `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts` (renderer) + `packages/stage-ui/src/components/scenes/ControlStripHost.vue` (UI shell). The *settings stores* still exist under the old `controls-island` name; the old *component directory* is gone. |
| `customizer` window / `pages/customizer.vue` | ✅ **Active** | Unchanged — Control Strip customizer action bus uses `airi-control-strip-actions` channel (§13) |
| `widgets` window / `artistry-bridge.ts` | ✅ **Active** | `main/services/airi/widgets/` + `renderer/stores/tools/builtin/widgets.ts` |

## Relevant Skills

- [[airi-app-entry-wiring]]
- [[airi-artistry-comfyui-widgets]]
- [[airi-binary-safety]]
- [[airi-broadcast-channels]]
- [[airi-caption-subsystem]]
- [[airi-character-rendering]]
- [[airi-codebase-verification]]
- [[airi-code-testing-hygiene]]
- [[airi-data-persistence]]
- [[airi-dating-sim-engine]]
- [[airi-desktop-chatbox]]
- [[airi-desktop-lifecycle-power-throttling]]
- [[airi-infra-library-references]]
- [[airi-interaction-pipelines]]
- [[airi-ipc-eventa]]
- [[airi-llm-dispatch-gateway]]
- [[airi-local-inference-engines]]
- [[airi-mcp-integration]]
- [[airi-memory-retrieval-engine]]
- [[airi-memory-systems]]
- [[airi-release-packaging-deploy]]
- [[airi-scenes-backgrounds]]
- [[airi-stage-ui-surfaces]]
- [[airi-tool-registry-builtin-tools]]

### Repo-Wide Lint Sweeps: The Regex Rule That Must Not Be Applied

- **Never rewrite a regex to satisfy `regexp/no-super-linear-backtracking`, `regexp/no-misleading-capturing-group`, `regexp/optimal-quantifier-concatenation`, `regexp/no-dupe-disjunctions` or `regexp/no-unused-capturing-group` without reading the surrounding test that pins behaviour.** A sweep that treated these as safe autofixes damaged two benchmark scripts and broke them silently — lint-clean, wrong. The two cases:
  - `scripts/tests/locomo-benchmark/span-reader.mjs` — the activity capture was made eager, which lost spans on newline inputs (`'i like playing chess\nand more'` returned `[]` instead of `['playing chess']`) and displaced the ranked candidate (correct answer moved from rank 0 to 1 and 2).
  - `scripts/expression-classifier-audit.ts` — `down`/`upper` were dropped from the alternation and `\d+` loosened to `\d`, so `ex_down`, `ex_u_down`, `ex_down_left` and `ex_xdown` stopped classifying as `procedural_eye`.
- **Verification that the rule is a false positive here**: both sites parse bounded data, not attacker input. `airi-card.ts` parses spine keys from `Object.keys()` of a card extension's expression map; `span-reader.mjs` parses benchmark evidence passages. Measured worst case with a 40 KB hostile input is 0.056 ms and 0.036 ms respectively — linear, not the polynomial blow-up the rule warns about. That is why `eslint.config.js` disables them globally rather than per-file, and why the comment there names the alternatives so a future sweep does not "helpfully" re-apply them.
- **Sweep collateral to check in every file**: `const all = …filter(x => x.usable).length` collapsing into the identical `const usable = …filter(x => x.usable).length` above it (silently breaks any "used / total" display); `lastIndexOf('[')` parsing replacing a regex (mis-parses nested brackets rather than rejecting them); deleted `describe` blocks and individual `expect(...)` assertions (the most dangerous class — a green suite with less coverage); `console.log`→`console.info` and `catch(e)`→`catch` are safe and mechanical; and event renames MUST be applied to both the `defineEmits` type and every listener/emit site, or the failure is silent at runtime.
- **Generated bundles are not source**: `packages/stage-ui/src/utils/spine-converter/SpineSkeletonDataConverter.js` (emscripten `Module(moduleArg = {})` prelude), `packages/stage-ui/src/workers/moss/tokenizer_sandbox.js` (`__esm`/`__defProp` prelude), `packages/stage-ui/src/workers/moss/browser_onnx_runtime.js`, and `packages/i18n/src/dist-lite/**` (gitignored build output) are machine-written and are exempted in `eslint.config.js`. Hand-linting them produces thousands of errors describing the generator's choices.
