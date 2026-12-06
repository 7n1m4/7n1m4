# TS/Vue → Rust/Flutter disassembly drain plan (2026-12-06)

Read-only audit by 6 parallel sweepers (memory, chat, cards/companion, sync/llm, modules, composables). Goal: drain feature-complete TS classes into the Rust daemon + Flutter, then delete the TS files. Ranked safest-first. Every deletion gate names what must be green **before** the TS file is removed.

## Drain ladder (ordered)

### Tier 1 — adapters already thin (keep, never delete)
| Unit | Why keep | Evidence |
|---|---|---|
| `composables/daemon-rpc.ts` | shared `hasDaemon()`/`daemonRequest` transport every adapter keys on | `daemon-rpc.ts:40-105` |
| `daemon-settings.ts`, `daemon-card-metadata.ts`, `daemon-memory.ts`, `daemon-secret-policy.ts` | pure RPC wrappers, no business logic; stage-web fallback lives here | `daemon-memory.ts:17,131-229`, `daemon-secret-policy.ts:28,89-118` |

### Tier 2 — replaceable now (wire TS caller to existing daemon verb, then delete)
| Unit | Daemon verb exists | Flutter consumer exists | Drain | Deletion gate |
|---|---|---|---|---|
| `stores/modules/discord.ts` | `discord.status/start/stop` (`gateway.rs:2607-2631`) + `settings/discord` | `discord_settings_patch.dart`, `modules_screen.dart` | config→settings, service→verbs | Flutter discord module tests green |
| `stores/modules/speech.ts` (settings slice) | `settings/speech` (`settings.rs:1383`) | `speech/` + UST | migrate persisted fields | settings roundtrip + playback tests |
| `memory-short-term.ts` (storage slice) | `stmm.*` (`gateway.rs:1652`) | `memory_screen.dart` | keep IndexedDB as cache | daemon rebuild does real summarization |
| `memory-text-journal.ts` (CRUD slice) | `journal.*` | `memory_ui_test.dart` | preserve Sacred Journal Rule | Rust embedding/search parity |
| `airi-card.ts` (CRUD slice) | `cards.*` (`gateway.rs:1952-2127`) | `cards_crud_test.dart`, `navigation_shell.dart:26-84` | repoint add/update/remove | Flutter card cache + outfit green |

Notes:
- `stores/provider-catalog.ts` is not a "wire the TS caller" drain: its only consumers are the two v2 pages (`packages/stage-pages/src/pages/v2/settings/providers.vue:4`, `packages/stage-pages/src/pages/v2/settings/providers/edit/[providerId]/index.vue:19`) and no app links a `/v2/*` route (`grep -rn "v2/settings/providers" apps packages` = those two files only), so the drain is "delete the store + the two v2 pages".
- `stores/llm.ts` is not a settings/selection slice: selection is daemon-owned (`crates/anima-core/src/settings.rs:1324` `settings/chat-provider`, read at `apps/flutter/lib/features/chat/chat_composer_controller.dart:338`) and `llm.ts` is a streaming/generate facade with 34 non-test callers, so it moved to Tier 4.

### Tier 3 — blocked (missing daemon capability; build verb first)
| Unit | Missing | Notes |
|---|---|---|
| `sync-engine.ts` (~3.7k LOC) | S3/R2 + ElectronFS transports, outbox, reconcile, merge, manifest fetch — `crates/anima-sync` is local-FS snapshots only | highest-value drain; needs daemon BYOS verbs |
| `memory-lifetime.ts` | no `lifetime.*`/`provisioning.*` verbs | add CRUD + resumable provisioning |
| `use-producer.ts` | no `producer.suggest` verb | add daemon LLM dispatch |
| `use-preflight-grounding.ts` | no `grounding.preflight` verb | move quota/KG assembly to daemon |
| `agentic.ts` | no agenticService verbs | autonomous cycle in daemon |
| `companion.ts`, `stickers.ts`, `display-models.ts` (blob slice) | no companion/sticker/asset verbs | daemon asset store |
| `modules/hearing-speech-input-pipeline.ts`, `live-session.ts`, `artistry-autonomous.ts`, `system-one.ts`, `nan0.ts`, `screen-watcher.ts`, `dating-sim.ts`, `proactivity.ts` | no verbs | client-side capture/game logic; settings-only slices drainable |

### Tier 4 — reference-only (web-only, keep)
`use-autonomous-cues.ts` (renderer math), `use-peer-embassy.ts` (Web Crypto/Cloudflare), `use-card-synthesis.ts`, `use-expression-curation.ts`, `modules/cloudflare.ts`, `modules/libp2p.ts`, `use-data-maintenance.ts` (until lifetime verbs exist), `stores/llm.ts` (streaming/generate facade, 34 non-test callers; selection is daemon-owned — `apps/flutter/lib/features/chat/chat_composer_controller.dart:338`).

## Ordered execution (stage-web keeps working at every step)
1. Tier 2 settings/config slices (discord, speech) — lowest risk, no new Rust. `stores/provider-catalog.ts` is a delete-the-v2-pages job, not a wiring one (see the Tier 2 note).
2. `airi-card.ts` CRUD + `memory-*` storage slices — verbs exist; keep IndexedDB cache.
3. New daemon verbs in dependency order: `grounding.preflight` → `producer.suggest` → `lifetime.*`/`provisioning.*` → BYOS sync/outbox → agentic/companion/sticker/asset.
4. After each verb + Flutter consumer is green-verified, flip the TS caller to daemon-only and delete the TS file in the same commit.
5. Tier 4 stays until its web-only surface is explicitly retired.

## Stage-web safety
`hasDaemon()` is false on stage-web, so every adapter keeps its local `else` branch (IndexedDB/localStorage/LLM). Deleting a TS store therefore requires the daemon verb **and** a Flutter consumer first; until then the TS path is the stage-web implementation and must not be removed.