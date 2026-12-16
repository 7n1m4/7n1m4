# Upstream Integration Audit — Anima vs `moeru-ai/airi` (2026-12-16)

Consolidated from two read-only scout sweeps (`upstream-audit-core`, `upstream-audit-stage`)
against a sparse fetch of upstream at `d01230b` (8,466 paths) and the live local tree.
Every `path:line` below was spot-verified against source during those sweeps; rows the
budget could not open are marked `[INFERENCE]`. Repo-relative paths only.

- **Upstream:** `moeru-ai/airi` — full-stack web app (Vue/Electron/Capacitor, browser
  WebGL renderers, Nitro/cloud server, DuckDB-WASM memory).
- **Anima:** Rust daemon (`anima-daemon`/`anima-core`/`anima-channel`/`anima-llm`/
  `anima-store`/`anima-local-llm`/`anima-mcp`/`anima-acp`/`anima-speech`/`anima-stt`/
  `anima-render`/`anima-mmd`) + single Flutter UI (`apps/flutter/lib/`), native C++
  renderer shells (`cpp/`), `packages/flutter_anima_render`. Local-first SQLite,
  plain-ZIP vault, loopback/LAN WebSocket gateway on port 6121.

## Executive summary & architecture verdict

**Verdict: the port is architecturally sound and mostly live, but the seams, not the
subsystems, are broken.** The daemon owns state and business logic; Flutter is the sole
UI; `anima-channel` and Flutter share golden JSON fixtures for the serde wire format.
117 WS RPC verbs, 9 `EventTopic`s, and 8 D-Bus methods exist (see
`front-back-interaction-matrix.md`); 107 of 117 verbs have a live Flutter caller.

Three failure classes dominate, and they are all *wiring*, not *missing engines*:

1. **Gated-off live paths.** Chat never passes `toolsEnabled` (P0-1); local GGUF ignores
   `req.tools` (P1); settings sections exist in the editor with zero runtime readers
   (P2 inventory).
2. **Shared-socket / shared-map races.** `event.unsubscribe` on the shared
   `DaemonClient` kills sibling screens (P0-5); concurrent `chat.send` clobbers the
   cancel token (P1); synthesis is unabortable and head-of-line blocks the whole speech
   queue (P1); duplicate intent IDs orphan the previous sink (P1).
3. **Write-only metadata presented as live.** Outfits/VFX/capability flags, control
   strip, vision, dating-sim settings, and ~30 other settings fields persist and
   round-trip but are never consumed (P1/P2). Users author state the stage never applies.

Data-loss risk is concentrated in one place: the vault archive (P0-2) — `"characters"`
always exports 0 cards, scoped `journal_entries`/`summaries` restore into global NULL
scope, and `memory_embeddings`/`echo_chips`/`settings` are never restored.

Correctness of the *documented* retirements is good: Discord is an honest stub
(`stub: true`), `i18n.translate` is a registered error, Live2D fails loud without a
user-fetched Cubism Core, MMD Ammo physics and the web stack are explicit non-goals.
The parity gaps worth porting are: viseme lip-sync, streaming TTS chunker, named motion
playback + crossfade (+ `.vrma`), ACT dispatch, and (only if 2D cards matter) Tachie.

Recommended order: fix the P0 list (all ≤ ~1h each; several are <2 min), then the P1
speech/cancel races, then decide wire-vs-label for every write-only surface, then port.

---

## P0 — Broken core features, data loss, security gate bypass

Ranked by user impact. Each fix is a runtime bugfix (Red→Green), not a feature port.

### P0-1. MCP & built-in tools unreachable in Flutter chat — tools dead end-to-end
- `crates/anima-daemon/src/gateway.rs:1825` — `req.tools_enabled.unwrap_or(false)` defaults to `false`.
- `crates/anima-core/src/chat.rs:1222` — `collect_tool_specs` skipped whenever `!tools_enabled`.
- `apps/flutter/lib/daemon_client/daemon_client.dart:998-1015` (`chatSend`) and
  `apps/flutter/lib/features/chat/chat_composer_controller.dart:804-810` — never pass
  `toolsEnabled` (nor `sceneHint`/`triggerOnly`).
- Result: configured MCP servers and built-in tools never execute during normal chat.
  This single omission nullifies the MCP settings UI, `mcp.tools_*` verbs, and the
  built-in tool registry for the primary chat path.

### P0-2. Vault archive export/restore data loss + cross-character scope leak
- `crates/anima-daemon/src/gateway.rs:1686` (`vault.archive.collect`) and `:1778`
  (`sessions.media.scrub`) pass `&[]` for `card_dirs`.
- `crates/anima-core/src/vault.rs:692-715` only scans filesystem `card_dirs`; never reads
  SQLite `cards` → selecting `"characters"` in `features/data/data_screen.dart` **always
  exports 0 cards**.
- `crates/anima-core/src/vault.rs:630-648` — `collect_archive` selects `journal_entries`
  without `character_id`/`universe_id`, hardcodes both to `None`.
- `crates/anima-core/src/vault.rs:985-1015` — `commit_archive` inserts restored
  `summaries`/`journal_entries` without scope (leaks scoped memories into global NULL
  scope across all characters/universes) and never restores `memory_embeddings`
  (exported as `memory/memory_embeddings.json`), `echo_chips`, `settings`, or `characters`.

### P0-3. SQLite `providers` primary key breaks multi-instance + drops `accountId`/`extra_json`
- `crates/anima-store/src/lib.rs:88-94` — `providers.id text primary key`. Migration v9
  (`lib.rs:315-343`) adds `instance_id` without changing the PK.
- `crates/anima-store/src/lib.rs:871-873` — `upsert_instance` calls `upsert`
  (`on conflict(id) do update`), overwriting the primary row instead of inserting instance 2.
- `crates/anima-daemon/src/core.rs:1480,1543` — `save_provider` fetches existing secrets
  via `repo.get(id)` ignoring `instance_id`.
- `crates/anima-daemon/src/core.rs:1512-1525` — drops `accountId`/`extra_json` on save,
  breaking `cloudflare-workers-ai` (requires `account_id`, `crates/anima-llm/src/common.rs:24`).

### P0-4. `McpConfigScreen` forwards masked secrets; no Add/Delete server UI
- `apps/flutter/lib/features/modules/mcp_config_screen.dart:382-480` — forwards masked
  `env` values (`"********"`) from `mcp.config.get` verbatim into `mcp.test`,
  `mcp.tools_list`, `mcp.tools_call`; omits `token`/`headers`.
- `crates/anima-daemon/src/gateway.rs:3965-4060,4150,5798-5845` — builds MCP clients from
  raw RPC payload, never resolves stored unmasked secrets from `settings/mcp`.
- `apps/flutter/lib/features/modules/mcp_config_screen.dart:175-280` — no Add/Delete
  server flow; registry `ListTile`s have no `onTap`.

### P0-5. Shared-socket `event.unsubscribe` kills sibling screens
- `apps/flutter/lib/features/stage/stage_overlay_state.dart:656-664,693-705` —
  `StageRenderStateBinding.dispose()` unsubscribes `emotion.tag` + `token.delta` on the
  shared `DaemonClient`, killing `ChatScreen`/`SpeechRuntime` streaming until reconnect.
- `apps/flutter/lib/features/chat/chat_screen.dart:581,627-637` — `ChatScreen.dispose()`
  unsubscribes `emotion.tag`, killing stage expression/motion cues.
- Root cause: no client-side reference counting for subscriptions on the shared socket.

### P0-6. `ChatScreen` drops 100% of `emotion.tag` cues with a card selected
- `crates/anima-daemon/src/events.rs:25,135` — publishes `actor_id: "default"` unless the
  ACT tag specifies `actor=`.
- `apps/flutter/lib/features/chat/chat_screen.dart:649-653` — discards every cue where
  `cue.actorId != _selectedCardId`. With any card selected, all cues are dropped.

### P0-7. Security: `mcp.config.get` bypasses the H4 `allowActions` gate
- `crates/anima-daemon/src/gateway.rs:4066` — `mcp.config.get` registered with ungated
  `handler()`, while `settings.get("mcp")` at `gateway.rs:1344-1346` enforces
  `require_actions`. Remote peers with `allowActions: false` can enumerate MCP server
  definitions (names, commands, env keys).

### P0-8. `local-llm` load loop breaks the whole Audio/LLM settings screen
- `apps/flutter/lib/features/settings/audio_llm_settings_screen.dart:73` — loads
  `['audio-device','local-llm','consciousness']` sequentially in one `try`.
- Daemon has no `local-llm` section (`crates/anima-daemon/src/core.rs:516-520`;
  `LocalLlmSettings` feature-gated off, `crates/anima-core/src/settings.rs:1206`;
  `crates/anima-daemon/src/core.rs:3774`). The throw fires mid-loop: `consciousness`
  never loads; Save `local-llm` fails closed. Per-section `try/catch` (pattern at
  `settings_screen.dart:251`) or drop `'local-llm'` from the loop.

---

## P1 — Broken secondary workflows, silent failures, races

### P1-1. Speech queue: unabortable synthesis strands all later speech
- `apps/flutter/lib/main.dart:233-239` awaits `engine.synthesizeToSource(text)` before
  the first abort check; no abort param in the seam
  (`apps/flutter/lib/speech/pcm_source.dart:79-84`,
  `apps/flutter/lib/speech/piper_tts_engine.dart:173`); `_run` never races sink-vs-abort
  (`apps/flutter/lib/speech/speech_intent_queue.dart:208-225`). A slow/hung synth blocks
  every later intent including `stopAll` + fresh turn. Dart futures cannot be cancelled —
  race against the abort handle.
- `apps/flutter/lib/speech/speech_intent_queue.dart:120` — `openIntent` overwrites
  `_intents[id]` without touching the previous intent; `cancelIntent` (`:140-143`) and
  `stopAll` (`:151-160`) only see map values → superseded sink's `AbortHandle` never
  fires; stale audio can reach `player.play` after Stop.

### P1-2. No production barge-in; chat Stop does not stop speech
- `apps/flutter/lib/speech/speech_intent_queue.dart:146-149` (`interrupt()`), `:140-143`
  (`cancelIntent()`), `IntentBehavior.replace/interrupt` (`:123-127`): zero production
  callers. Production opens queue-default only (`apps/flutter/lib/main.dart:288-292`,
  `apps/flutter/lib/features/chat/chat_screen.dart:1204-1222`).
- `apps/flutter/lib/features/chat/chat_screen.dart:1247-1255` — `_stop` calls
  `_composer.stopGeneration()` + `_ownPacing?.cancelTurn()`; no `speechQueue.stopAll()`,
  no `player.stop()`. Cancel-during-TTS relies on the daemon's `reason: cancelled`
  (`apps/flutter/lib/main.dart:282-283` is the only speech-stopping Stop path).

### P1-3. Concurrent `chat.send` clobbers the cancel token
- `crates/anima-daemon/src/gateway.rs:1849` — `register_cancel(session_id)` before
  spawning into the per-session semaphore.
- `crates/anima-core/src/chat.rs:2125-2130` — turn #1 finish removes `session_id` from
  `cancels`, erasing turn #2's active token.

### P1-4. Image-only send rejected + ghost bubble; stream errors swallowed
- `apps/flutter/lib/features/chat/chat_composer_controller.dart:759-762,797` allows empty
  text with attachments and appends an empty user bubble before `chat.send`.
- `crates/anima-daemon/src/gateway.rs:1814-1816` rejects empty `content` unless
  `trigger_only == true` → ghost bubble on failure.
- `crates/anima-daemon/src/gateway.rs:2051-2065` discards `Err(_err)`, emits empty
  terminal delta `reason: "error"`.
- `apps/flutter/lib/features/chat/chat_screen.dart:799-807` removes the pending bubble
  with no error banner/snackbar. Silent failure at both layers.

### P1-5. `kind=motion|vfx` cues never branch natively — motion can paint the face
- Dart accepts all three (`apps/flutter/lib/ui/model_expression.dart:40-64`), badge
  labels them (`apps/flutter/lib/features/stage/stage_overlays.dart:322-324`), runtime
  forwards verbatim; native ignores `kind`.
- VRM `set_emotion` stores `kind` but drives `set_expression_weight(tag)` regardless
  (`crates/anima-render/src/vrm_native/mod.rs:357-360`); MMD same
  (`crates/anima-render/src/mmd_native/mod.rs:1644`); Live2D
  `bundle_set_emotion(tag,intensity)` has no `kind` param at all
  (`crates/anima-render/src/live2d_native/mod.rs:355-369`, null tag → neutral `:358`);
  Spine plays `tag` as track-1 animation name regardless of kind
  (`cpp/render_contract.cpp:654-655`). A `motion` cue carrying an expression name mutates
  the face; a null `kind` defaults to `"motion"` at the FFI (`vrm_native/mod.rs:897`).

### P1-6. Unknown-tag asymmetry + MMD lip-sync hard-fail dropped unobserved
- MMD bails on unknown morph (`mmd_native/mod.rs:1626-1628`); VRM silently sets
  unregistered names (test `crates/anima-render/src/vrm/engine.rs:1306`); Spine ignores
  `set_animation` result (`cpp/render_contract.cpp:655`); Live2D records any string
  (`crates/anima-render/src/live2d_native/motion.rs:349`). Same cue = loud error /
  silent zero / silent miss / silent record by kind.
- `crates/anima-render/src/mmd_native/mod.rs:1604-1607` bails without vowel morphs every
  frame; Dart `_onFrame` is fire-and-forget (`native_model_surface.dart:255`, unawaited)
  → `setLipSync-failed` (`packages/flutter_anima_render/plugin_controller.cc:235`) becomes
  an unhandled async error per frame. Mouth never moves; stage looks healthy.

### P1-7. Six non-chat provider RPCs ignore `enabled=false` + composite id; raw error leak
- `crates/anima-daemon/src/gateway.rs`: `llm.complete` (`:5416`), `vision.describe`
  (`:5540`), `dating_sim.generate_narrative` (`:3080`), `stmm.rebuild` (`:2357`),
  `stmm.rebuild_today` (`:2834`), `stmm.ensure_yesterday` (`:2914`) — ignore
  `enabled == false` and composite `providerId:instanceId`.
- `crates/anima-daemon/src/gateway.rs:2852` — `stmm.rebuild_today` returns raw
  `e.to_string()` instead of `sanitize_provider_error` (URL/header/key leakage risk).

### P1-8. `retrieval.status` lies; `retrieval.search` is a hardcoded stub
- `crates/anima-daemon/src/gateway.rs:3261` — `retrieval.status` reports
  `available: core.available()` (`true`).
- `crates/anima-daemon/src/gateway.rs:3269-3281` — `retrieval.search` always returns
  `{available:false, entries:[], results:[]}` despite working `EmbeddingClient` +
  `MemoryRetrieval` in chat (`crates/anima-core/src/chat.rs:1405,1632`).

### P1-9. Memory scope leaks + 1000× timestamp unit bug
- `apps/flutter/lib/features/memory/memory_screen.dart:389` — sends
  `microsecondsSinceEpoch` as `createdAt`; daemon stores milliseconds → 1000× future dates.
- `apps/flutter/lib/features/memory/memory_screen.dart:158` (`stmmList()`) and `:354`
  (`stmmRebuild()`) omit `characterId`/`universeId`; `:166` (`echoList`) and `:335`
  (`echoUpsert`) omit `universeId`.

### P1-10. Dating screen dead-end; `DatingSimSettings` never read
- `apps/flutter/lib/features/dating_sim/dating_screen.dart:67,113` — calls
  `datingSimGet('')` when `_characterId` is null; `gateway.rs:2977` rejects `""` with
  `"missing character_id"`. Prompt says "Start a scene from chat" — nothing in chat does.
- `dating_sim.evaluate` has zero Flutter callers. `DatingSimSettings`
  (`crates/anima-core/src/settings.rs:2127-2225`, registered `core.rs:532`) has zero
  readers; `dating_sim.generate_narrative` (`gateway.rs:3025`) resolves `chat-provider`
  and ignores it.
- `apps/flutter/lib/features/settings/settings_catalog.dart:405-412` promises gameplay
  settings; `settings_screen.dart:529` opens the play screen.

### P1-11. Local GGUF tool calling silently dead
- `crates/anima-local-llm/src/lib.rs:365-415` never injects `req.tools`; `:509-565` emits
  only `finish_reason` `"stop"`/`"length"`, while `crates/anima-core/src/chat.rs:2061-2069`
  invokes `drain_tool_calls` only on `"tool_calls"`.

### P1-12. MCP `headers`/`cwd` dropped on both chat and gateway paths
- `crates/anima-core/src/settings.rs:1615-1630` defines `McpServerSettings.cwd`/`headers`.
- `crates/anima-core/src/chat.rs:565-605` (`open_tool_client`) and
  `crates/anima-daemon/src/gateway.rs:5798-5845` (`build_mcp_client`) never forward
  `headers` to `McpHttpClient` (only `token`) nor apply `cwd` to `McpStdioClient::spawn`.

### P1-13. `VisionSettings` 100% dead; `vision.describe` unwired in UI
- `crates/anima-daemon/src/gateway.rs:5516` resolves `chat-provider`, never
  `settings/vision`. `crates/anima-core/src/chat.rs:2652-2700` (`describe_attachments`)
  uses chat provider/model + hardcoded prompt, ignoring all 10 `VisionSettings` fields.
- `apps/flutter/lib/daemon_client/daemon_client.dart:2186` — `visionDescribe` has zero
  UI callers. AT-SPI awareness (`crates/anima-a11y`) runs but never feeds chat grounding
  (`GroundingBlock::Environmental` has 0 constructors, `crates/anima-core/src/chat.rs`).

### P1-14. Outfit + VFX + capability metadata written, never read by any renderer
- `apps/flutter/lib/features/models/model_customizer_screen.dart:216-219,369,395,432-460`
  persists `expressionCapabilities`/`motionCapabilities`/`outfits`/`vfxMappings` +
  `usable` + labels into the `stage-model` catalog row; card picker flips
  `defaultEnabled` (`apps/flutter/lib/features/cards/cards_screen.dart:243-270`, daemon
  splice `crates/anima-daemon/src/core.rs:3187`). Zero readers under
  `apps/flutter/lib/features/stage/` or `crates/anima-render/`; no channel verb, FFI
  symbol, or options key carries them (7 channel verbs fixed:
  `load/setOptions/isAvailable/setLipSync/setEmotion/setAmbientPhase/dispose`,
  `packages/flutter_anima_render/plugin_controller.cc:285-322`). `meshes`/`expressions`/
  `type`/`defaultEnabled` (`crates/anima-core/src/cards.rs:1426-1448`) carried in JSON,
  never applied. Fix: plumb an `applyOutfit` verb channel→ABI→drivers, or label both UIs
  "metadata only".

### P1-15. `control-strip` editor writes; reader is dead code → defaults always
- `apps/flutter/lib/features/settings/settings_screen.dart:1191-1360` edits the section;
  `StageControlStripSettings.fromSettings`
  (`apps/flutter/lib/features/stage/stage_control_strip_state.dart:110`) has zero
  production callers. Stage always constructs defaults (`stage_screen.dart:168,251`);
  the shell never passes `stripState` (`navigation_shell.dart:733`). Every persisted
  field (`dockedEdge`, `collapsed`, `captionOpen`, `backgroundTint`, `buttons`) is
  write-only. The `caption` strip button also ignores saved `captionOpen`, writes
  `captions.docking` instead (`stage_screen.dart:328-339`).
- Strip buttons `chat`/`actor`/`mic`/`atmosphere` are advertised dead-ends
  (`stage_control_strip_state.dart:23`, icons `stage_control_strip.dart:41-46` →
  `stage_screen.dart:347-360` default case → daemon rejects all but `stage`).

### P1-16. Pacing: dead classifier, wrong-category fallback, settle-once, hang-on-play
- `TurnPacing.observeReasoning`/`resetEvidence` (`pacing_decisions.dart:821-825`) zero
  callers → `CategoryClassifier` (`pacing_decisions.dart:548-660`) always sees empty
  buffer → selection always `generic`. `armOpportunity` commits before text resolution
  (`pacing_decisions.dart:862-876`); `_resolveText`
  (`turn_pacing_controller.dart:333-355`) falls back to first enabled filler of *any*
  category → spoken filler can disagree with the recorded selection.
- `_settleAfterFailedPrepare` (`turn_pacing_controller.dart:397-404`) closes pacing on
  null/timeout with no retry (documented). Release fires only post-playback
  (`:311-328`) or armed-not-playing `onAnswer` (`:406-420`): if `_play` hangs (lost
  `completed` in `playToEnd`), the deferred answer never releases — completed reply, no
  speech, no error. `_synthesizeBudgeted` (`:355-395`) leaks the orphaned RPC.

### P1-17. Player generation gaps; LipSync holds last level after interrupt
- `apps/flutter/lib/speech/pcm_player.dart:74-161` — `play`/`playToEnd`/`enqueue` share
  one `_player`; only the queued path has a generation guard (`stopQueue :163-171`).
  Bare `play()`/`playToEnd()` (`:99`) stops the device without clearing `_queuePlaying`
  → queued chunks strand waiting on a `completed` event the stop may never produce.
- `apps/flutter/lib/speech/amplitude_tap.dart:46-88` suppresses `AmplitudeDone` when
  aborted; `lip_sync_generator.dart:44-47` skips `Done` too → renderer holds last level
  after interrupt. `lip_sync_controller.dart:58-75` breaks `_drain` on supersede without
  advancing `_nextSeq` → next utterance re-seeds at a seq downstream may discard.
  Tap measures pre-play wall-clock (`main.dart:240-250`), no played-audio tap/receipt.
- STT VAD-pass `sendChunk`s unawaited (`stt_session_controller.dart:208-230`); `stop()`
  (`:171-195`) doesn't await in-flight sends → chunks cross close.

---

## P2 — Dead settings, unwired RPCs, latent channel mismatches, minor seams

### P2-1. Dead-settings inventory (saved in UI/daemon, never read at runtime)
| Section | Dead fields | Evidence |
|---|---|---|
| `user-profile` (`UserProfileSettings`) | all 4: `name`, `description`, `prompt`, `voiceProfileId` | `settings_screen.dart:62,1077-1108`; zero reads in `chat.rs`/`prompt.rs`/`ust_transform.dart` |
| `vision` (`VisionSettings`) | all 10 fields | `gateway.rs:5516`, `chat.rs:2652-2700` (see P1-13) |
| `dating-sim` (`DatingSimSettings`) | all 11 fields | `settings.rs:2155` (see P1-10) |
| `audio-device` | `selectedInputDevice`, `selectedOutputDevice`, `inputEnabled` | no mic/playback consumer |
| `chat` (`ChatSettings`) | `streamIdleTimeoutMs` | loaded `chat_composer_controller.dart:388`, only `sendMode`/`suggestMode` read (`:212,233`) |
| `general` | `disableTransitions`, `usePageSpecificTransitions`, `websocketSecureEnabled`, `autostart`, `remoteSyncEnabled` | zero consumers; gateway TLS reads `server-channel/config.json` |
| `general.language` | the field itself | editor `settings_screen.dart:710-728`; `app.dart:146` hardcodes `supportedLocales:[Locale('en')]` |
| `consciousness` | `activeCustomModel` | `core.rs:2356` mirrors only `activeProvider`/`activeModel` |
| `hearing` | `activeCustomModel`, `autoSendEnabled`, `autoSendDelay`, `tapToTalk`, `voiceInputMode`, `speechProviderSettings`, `transcriptionProviderSettings` | only `vadThreshold`/`detectionMode` read by `vad_gate.dart` |
| `speech` | `outputVolume`, `pitch`, `rate`, `ssmlEnabled`, `activeSpeechVoiceId` | only `activeProvider`/`activeModel`/`voice`/`voiceProfiles.ust`/`pacing*` read (`main.dart:140`, `ust_transform.dart:83`, `chat_screen.dart:1091`) |
| `discord` | `ownerUsername`, `ownerUserId`, `visionEnabled`, `dmsEnabled`, `executionMode`, `chatMode`, `voiceMode`, `voiceCall` | intentional stub, `gateway.rs:4125` `stub: true` |
| `twitter`/`factorio` | all runtime fields | no Twitter client; `gaming.ping` unused in UI |
| `captions` | `followStageVisibility`, `followStagePosition`, `layoutMode`, `resetTrigger` | `StageCaptionStyle.fromSettings` (`stage_overlay_state.dart:320-343`) reads only `enabled/docking/fontSize/opacity/head*` |
| `control-strip` | `orientation`, `stageMode`, `advancedPositioningOpen`, `stageEnabled`, `chatOpen`, `selfieIncludeBg`, `buttonsVersion`, `enabledButtons`, `favorites` (+ P1-15) | legacy fields, no reader |
| `theme` | `hueDynamic` | parsed/saved (`app_theme.dart:88`), ignored by `seedColor()` (`app_theme.dart:38`); hue slider disabled when on (`settings_screen.dart:864`) |

### P2-2. Unwired RPCs (daemon + `DaemonClient` wrapper, zero feature-screen callers)
`vision.describe` (`daemon_client.dart:2186`), `gaming.ping`, `dating_sim.evaluate`
(`gateway.rs:3010`), `sessions.create`, `sessions.character.set`, `sessions.auto_title`,
`event_log.append`. Four verbs have no Flutter wrapper at all: `runtime.ping`,
`gateway.config`, `gateway.auth`, `i18n.translate` (retired-error stub).

### P2-3. Push-event gaps
- `lip_sync.rms` — declared in Rust `EventTopic` and Dart `protocol.dart:51-60`, never
  emitted by the daemon, never subscribed by Flutter (client-local PCM measurement).
- `acp.event` `kind=="update"` — daemon publishes streamed ACP updates;
  `DaemonClient._onMessage` (`daemon_client.dart:807`) dispatches only
  `kind=='permission'` to `_acpPermissionListeners`; `AcpStatusScreen` never renders updates.
- `GroundingBlock::{Environmental,DirectorScratchpad,SalienceTelemetry}` — 0 constructors.
- `stage_artistry_intrusion` (`crates/anima-core/src/chat.rs:838`) — 0 callers.
- `EventLogService` (`crates/anima-core/src/memory/event_log.rs`) — in-memory only, never
  auto-populated by daemon events, never injected into chat prompts.

### P2-4. Native/FFI/channel latent mismatches
- Rust `f32::clamp` propagates NaN (`vrm_native/mod.rs:340,359,370`; `mmd_native/mod.rs:1608,1631,1672`);
  C++ `clamp01` maps NaN→0 (`cpp/render_contract.cpp:131-132`); Dart guards. Only fps is NaN-safe (`plugin_controller.cc:70`).
- Null tag/kind at the ABI: Spine coerces null→`""` and skips (`render_contract.cpp:649-650,654`);
  VRM/MMD shims pass pointers to Rust `CStr` reads (`vrm_native/mod.rs:897`) where null
  violates the non-null contract; only Live2D defines null = neutral (`live2d_native/mod.rs:353-354`).
- Dispose idempotency differs per layer: Dart contract demands idempotent
  (`model_backend.dart:89`); controller second-dispose → `invalid-handle`
  (`plugin_controller.cc:279-280`); C++ Spine unknown handle → rc 0
  (`render_contract.cpp:695`); VRM/MMD via `model_mut?` error (`vrm_native/mod.rs:431`).
  `ModelStageRuntime.clear()` bumps generation then disposes (`model_stage_runtime.dart:183-195`);
  a racing `load` disposes the stale handle itself (`:80-82`) → double-dispose reachable.
- `load` reply `textureId=0` accepted as success (`method_channel_backend.dart:94-105`
  rejects only missing/`UINT32_MAX`; plugin defaults `0`, `plugin_controller.cc:148ff`) —
  paints a nonexistent texture.
- VRM `setOptions` is validate-then-noop (`cpp/render_contract.cpp:553`); Spine ambient
  stored, never consumed (`:678`); MMD `mmdRenderScale` load-frozen
  (`mmd_native/mod.rs:1652-1655`). Dart swallows missing-plugin on `setOptions`
  (`method_channel_backend.dart:148-153`) so settings refreshes can silently no-op,
  while `dispose`/`setLipSync`/`setEmotion` throw typed via `_call` (`:136-195`) —
  opposite policies in one backend.
- Frozen wire JSON lists 5 methods (`crates/anima-render/src/contract/wire.rs:14-57`),
  live channel has 7 (+`setOptions`/`isAvailable`) — drift locked by exact-list test (`wire.rs:135-141`).
- Fire-and-forget sinks drop cues during `resolving/loading` with no replay
  (`native_model_surface.dart:253-273` unawaited; runtime early-returns unless `ready`,
  `model_stage_runtime.dart:107,134`).
- `maxFps` extraction kind-blind (`method_channel_backend.dart:165-172`): Spine/MMD
  `maxFps` keys get a plugin pacing cap the native `set_options` never sees — works by accident.
- Live2D double truth: `supportedModelKinds` lists `live2d` on Linux (`model_runtime.dart:120-125`)
  while `isAvailable=false` without Cubism Core (`Cubism Core not present`,
  `cpp/live2d_backend.h:29`); failure surfaces only at `load`.
- Non-Linux: `supportedModelKinds` empty (`model_runtime.dart:116-131`) → every card
  fails `runtime-unavailable` (`:185-188`) with no kind hint.
- Asset resolver has no ZIP handling (`model_asset_resolver.dart:175`); native
  `loadSpine` handles `PK` magic (`cpp/render_contract.cpp:91ff`) but resolver downloads
  raw `.bin` cache entries (`:161`); extraction rests on native loaders, untested from Dart.

### P2-5. Settings routes & scene/sticker/caption seams
- Dead `/settings/scene` (`settings_catalog.dart:152-166`, hidden); `StageScenesScreen`
  reachable only via stage toolbar (`navigation_shell.dart:707`). Same for hidden
  `/settings/docs` (`:272`), `/settings/about` (`:287`), `/settings/modules/artistry` (`:374`).
- Leaf pages are search-only: hub renders root children only (`settings_screen.dart:661-672`);
  `mem-dream-signals:302`, `card-stickers:316`, `mdl-*:330-359`, `mod-*:390`, `sys-*:420,435`
  reachable only via search index. No router exists; targets parsed from route text (`settings_screen.dart:575-585`).
- Scene dual-write divergence: `stage_scene_manager.dart:352` persists local `scenes.json`
  *before* shell mirrors `activeBackgroundId` into the card (`navigation_shell.dart:482`) →
  card-write failure leaves local vs card diverged. `activateForCard(:188)` dead (tests only).
- Sticker duration-dialog dismiss returns `null` = "Until removed"
  (`sticker_overlay.dart:408`-ish): cancel and forever indistinguishable. `spawn_sticker`
  tool exists only in comments (`sticker_overlay.dart:31,68`).
- Caption two-switch trap: visibility = `enabled && docking != none`
  (`stage_overlay_state.dart:295`); head plank has independent switch (`:310`); unknown
  docking silently falls back to `bottom` (`:306-311`).
- `stage-model.modelId` vs card `displayModelId` split-brain (`display_models_screen.dart:132,177-179`
  vs `ui/model_stage.dart:112-131`): settings editor writes a pointer the stage never reads.
- Shell state: `settings.changed` re-reads only `cards`/`captions`
  (`navigation_shell.dart`); `theme`/`control-strip` changes need reconnect (`app.dart:96`).

### P2-6. Onboarding draft fields dropped at commit
- `themeMode`, `pacingPreset`, module toggles, `ttsProvider`/`sttModel`, language persist
  every advance (`draft_store.dart:293`, `onboarding_flow.dart:178,184`); commit consumes
  only `llmProvider`/`llmModel`/names/card (`use_starter_card_commit.dart:53`). Fallback
  `?? 'openai'` bypasses `initialLlmProvider` rules (`onboarding_rules.dart:163`).

### P2-7. i18n stub + hardcoded copy
- ARB is 15 keys, 8 dead (`statusGatewayHost`/`statusAttempt`/`connectionHost`/`Port`/`Token`/
  `Connect`/`Disconnect`/`chatInputHint`/`sendDeferred`, `app_en.arb:3-18`); ~25 catalog
  `titleKey`/`descriptionKey` (`settings_catalog.dart:115+`) absent from ARB and never
  resolved; hub renders hardcoded labels (`settings_screen.dart:665-672`).
  `i18n.translate` is a registered error stub ("anima-i18n retired", `gateway.rs:1430`-ish).
- Onboarding copy duplicated: `OnboardingStepDef.label/subtitle` hardcoded EN
  (`step_defs.dart:57-123`, write-only) vs switch-resolved copy (`:163,190`) in a second
  non-ARB generated file (`onboarding_strings.g.dart:12`).

### P2-8. Card export is a consume dead-end
- `apps/flutter/lib/features/cards/cards_screen.dart:792-801` fetches `cardsExport` then
  sets status `'…bytes'`; no file written. PNG write retired (w7409); upstream APNG/MD
  exports are 32–34 B stubs. Two extra `cardsUpdate` writers outside CardsScreen share the
  fresh-read→spread pattern (emotion calibration `:243,277`, memory signals `:130,158`) —
  consistent, not divergent.

---

## Complete feature parity matrix vs upstream `moeru-ai/airi`

Legend — **FULL**: end-to-end equivalent · **PARTIAL**: works, narrower · **STUB**:
present but non-functional / loud-fail · **RETIRED-INTENTIONAL**: deliberately not
ported · **MISSING**: no local counterpart.

### Backend / core / providers / memory / integrations

| Feature | Upstream | Anima | Status | Gap / defect |
|---|---|---|---|---|
| WS gateway / server channel | `packages/server-runtime`, `server-sdk`, `server-shared` | `crates/anima-channel/src/{server,dispatch,wire,tls,config}.rs`, `crates/anima-daemon/src/gateway.rs`; `apps/flutter/lib/daemon_client/` | PARTIAL | Transport/TLS/auth/heartbeat/deferred ACP/H4 gate work; P0-7, P0-5, dead `websocketSecureEnabled` |
| LLM provider registry + multi-instance accounts | `packages/provider-inference`, `stage-ui` provider stores | `crates/anima-llm/src/{registry,common,openai,anthropic,google,ollama,bedrock,azure,cohere,mistral}.rs`, `crates/anima-store/src/lib.rs`, `crates/anima-daemon/src/core.rs:1465-1600` | PARTIAL | 25+ providers; P0-3, P1-7 |
| Local LLM (GGUF/llama.cpp) | Electron local / Ollama / LM Studio / WebGPU | `crates/anima-local-llm/src/lib.rs` | PARTIAL | Chat streams; P1-11 (tools dead) |
| Chat pipeline, streaming, cancel | `packages/core-agent`, `stream-kit`, `stage-ui` chat | `crates/anima-core/src/chat.rs`, `gateway.rs:1798-2075`; `chat_screen.dart`, `chat_composer_controller.dart` | PARTIAL | Text turns work; P0-1, P1-3, P1-4 |
| Prompt builder, persona, ACT cues | `packages/core-character`, `core-agent` | `crates/anima-core/src/prompt.rs`, `chat.rs:838,1250-1650`; `crates/anima-daemon/src/events.rs` | PARTIAL | Assembly + `emotion.tag` work; P0-6; `UserProfileSettings` never injected; `stage_artistry_intrusion` 0 callers |
| Built-in tools + MCP | `packages/plugin-sdk*`, `services/computer-use-mcp`, stage-ui MCP UI | `crates/anima-mcp/src/{stdio,http}.rs`, `gateway.rs:3955-4090,5798-5848`; `mcp_config_screen.dart` | PARTIAL (broken in chat) | P0-1, P0-4, P1-12 |
| ACP integration | `packages/agents`, `core-agent` | `crates/anima-acp/`, `gateway.rs` (`acp.*`), `dispatch.rs:385`; `acp_status_screen.dart` | PARTIAL | Registry/sessions/deferred run/prompt/permission work; `kind=="update"` frames never rendered (`daemon_client.dart:807`) |
| STMM daily summaries | `packages/memory-pgvector`, stage-ui memory | `crates/anima-core/src/memory/short_term.rs`, `gateway.rs:2260-2960` | PARTIAL | Scoped DB + prompt injection work; P1-7, P1-9 |
| LTMM text journal | `packages/memory-pgvector`, `drizzle-duckdb-wasm` | `crates/anima-core/src/memory/journal.rs`, `gateway.rs:3140-3255` | PARTIAL | Scoped append/search work; P1-9 |
| Hybrid semantic retrieval | `packages/memory-pgvector` | `crates/anima-core/src/memory/retrieval.rs`, `chat.rs:1405,1632` | PARTIAL (chat) / STUB (RPC) | P1-8 |
| Echo chips + event log | `packages/core-character`, `trace-kit` | `crates/anima-core/src/memory/event_log.rs`, `echo_chips` store, `gateway.rs` (`echo.*`,`event_log.*`) | PARTIAL | P1-9; event log never auto-populated or prompt-injected |
| Sessions + importers | `packages/chat-importers` (ChatGPT/Claude/Character.AI/SillyTavern) | `crates/anima-store` sessions/messages, `gateway.rs` JSONL import/export | PARTIAL | Local JSONL fork/activate/delete work; third-party formats not ported; `sessionsCreate`/`sessionsCharacterSet`/`sessionsAutoTitle` zero UI callers |
| Vision + screen awareness / AT-SPI | `services/computer-use-mcp`, stage-ui vision | `crates/anima-a11y`, `crates/anima-daemon/src/{main,screen,control,observe}.rs`, `gateway.rs:5516` | PARTIAL / DISCONNECTED | P1-13; awareness never feeds grounding |
| Dating sim | stage-ui dating module (no direct upstream equiv.) | `crates/anima-core/src/dating_sim.rs`, `gateway.rs:2970-3135`; `dating_screen.dart` | PARTIAL | Engine + KV store live; P1-10 |
| Vault backup + media scrub | local export/import | `crates/anima-core/src/vault.rs`, `gateway.rs:1673-1790`; `data_screen.dart` | PARTIAL (broken) | P0-2 |
| Voice/speech settings + pacing | `packages/pipelines-audio`, stage-ui speech/hearing stores | `crates/anima-core/src/settings.rs` (`SpeechSettings`/`HearingSettings`/`AudioDeviceSettings`) | PARTIAL | Active TTS/STT/UST/pacing work; P2-1 dead fields; P1-16 |
| Discord | `services/discord-bot` | `gateway.rs:4100-4145` stub flag | STUB / RETIRED-INTENTIONAL | Former `anima-discord` retired; returns `stub: true` |
| Twitter / gaming / bot services | `services/{twitter-services,minecraft,telegram-bot}` | `TwitterSettings`/`FactorioSettings`, `gaming.ping` | STUB / MISSING | No Twitter client; `gaming.ping` zero UI callers |
| Plugin SDK + extension protocol | `packages/plugin-{protocol,sdk,sdk-shared}`, `extension-protocol`, `plugins/` | none (MCP + ACP + built-in tools only) | MISSING | No Rust/Flutter counterpart |
| Cloud auth / sync / server / web | `packages/cloud-client`, `server/`, `apps/ui-server-auth`, `drizzle-duckdb-wasm` | local-only SQLite + ZIP vault | RETIRED-INTENTIONAL | Web/DuckDB-WASM/BYOS/OAuth retired local-first; `remoteSyncEnabled` dead toggle remains |
| Telemetry / tracing | `packages/trace-kit`, `stream-kit` | `crates/anima-daemon/src/{audit,ring,logging}.rs`, `EventLogService` | PARTIAL / DIFFERENT | D-Bus ring + audit JSONL + in-memory log; no unified span projection |

### Stage / rendering / speech / cards / desktop

| Feature | Upstream | Anima | Status | Gap / defect |
|---|---|---|---|---|
| VRM rendering | `packages/stage-ui-three/src/composables/vrm/*` | `crates/anima-render/src/vrm_native/mod.rs:632` (15 `anima_vrm_*`), `src/vrm/*.rs` | PARTIAL | No `.vrma`, orbit, outline, IBL, skybox; CPU MToon raster only |
| Spine rendering | `packages/stage-ui-spine` scenes/Model | `cpp/spine_shell.{h,cpp}` (spine-cpp 4.2), `src/spine_native/raster.rs:472` | PARTIAL | No animation-manager/tools, preview/validator/version gate; emotion→track-1 name only (`render_contract.cpp:610`) |
| MMD rendering | `packages/stage-ui-mmd` scenes/MMD | `cpp/mmd_backend.*`, `src/mmd_native/mod.rs:1822`, `crates/anima-mmd` PMX/VMD parse | PARTIAL | No named VMD control, gaze/blink surface, or Ammo physics (explicit non-goal, `anima-mmd/src/lib.rs:6-10`) |
| Live2D rendering | `packages/stage-ui-live2d` | `cpp/live2d_backend.*`, `src/live2d_native/{mod,motion,raster,model3}.rs` | STUB (by license) | Without user Core: `Cubism Core not present` (`cpp/live2d_backend.h:29`), `load` fails loud; bundling RETIRED-INTENTIONAL |
| Tachie 2D sprite | `packages/stage-ui-tachie` (13 files) | — | MISSING | No `ModelKind` entry (`ui/model_stage.dart:25`), no ABI slot (`render_contract.h:35-38`: 0=vrm,1=spine,2=mmd,3=live2d) |
| Viseme lip-sync | `packages/model-driver-lipsync` vowel-driver + `profile.json` | single `aa`/`あ` sinks; MMD MorphMixer resolves slots, drives only `あ` | PARTIAL | One RMS weight → `aa`/`あ`; winner/runner caps, exp smoothing absent (P1-6) |
| Named motion + crossfade | Live2D `motion-manager.ts`, MMD/Spine `animation-manager.ts`, `motion-driver-magic` | file/curve loops only | MISSING | No `playMotion` verb at any layer; no crossfade primitive (P1-5) |
| VRM `.vrma` clips | `idle_loop.vrma`, `animation.ts` | — | MISSING | No parse/playback |
| Eye-tracking / gaze / saccades | Live2D `eye-tracking.ts`, MMD `gaze.ts`, Three `useIdleEyeSaccades` | blink/gaze internal to Rust drivers | MISSING | No pointer/lookAt input; no Dart blink/gaze control |
| Touch / hit-test | Live2D `touch.ts`, Three `hit-test.ts` | — | MISSING | Stage is display-only |
| Camera / orbit / view control | `OrbitControls.vue`, `view-control.ts` ×4 pkgs | Dart `ModelPlacement` only (`model_render_options.dart:13`) | MISSING | No orbit/pan/zoom |
| Beat-sync | Live2D `beat-sync.ts` | — | MISSING | — |
| Screen ambient-light filter | `screen-ambient-light.ts` (27 KB) | decorative atmosphere presets (`stage_atmosphere.dart:19`) | MISSING | — |
| Outline / IBL / skybox / render-target | Three `outline.ts`, `ibl.ts`, `SkyBox.vue` | CPU raster pages only | MISSING | — |
| Head anchor / fit-model / idle pose | Live2D `head-anchor.ts`, `fit-model.ts` | `ModelHeadAnchor` caption-only (`head_tethered_caption.dart:28`) | PARTIAL | No fit/pose fitting |
| Controls manifest/policy + parameter store | Live2D `controls/{manifest,policy}.ts` | customizer metadata write-only (P1-14) | MISSING | No live parameter/motion surface |
| Texture lifecycle + dispose | n/a | `platform_register/release_texture`, staged load, 16 ms pump, `teardown_kind_entry` | FULL | Per-layer dispose idempotency differs (P2-4) |
| Frozen channel/ABI contract | n/a (browser WebGL) | `render_contract.h:98-180` (17 verbs), `contract/wire.rs:14-57` | FULL (local-only) | Wire lists 5, live channel 7 — drift locked by test (P2-4) |
| Stage shell (overlays/captions/strip/scenes) | `packages/stage-layouts` `[INFERENCE]` | `stage_screen.dart:44`, `stage_overlays.dart:347`, `stage_overlay_state.dart:390`, `stage_scene_manager.dart:124` | PARTIAL | Fixed full-stage `Stack`; no interactive-area drag/resize; 2 builtins vs upstream library |
| Streaming TTS chunker | `packages/pipelines-audio/.../tts-chunker.ts` | whole-turn buffering (`main.dart:216-292`) | MISSING | First audio waits for full reply |
| Concurrent TTS + seq-ordered schedule | `speech-pipeline.ts` (`ttsMaxConcurrent=4`) | one-sink-at-a-time (`speech_intent_queue.dart:178-225`) | MISSING | Head-of-line block (P1-1) |
| Clock-scheduled playback + receipts | `packages/audio/.../playback.ts` (`startAtMs`, `PlayedAudio`) | `pcm_player.dart:21` | PARTIAL | No `startAtMs`, fade, or rendered-interval receipts (P1-17) |
| Played-output tap | `BrowserPlayback.output` | source pre-play `AmplitudeTap` | MISSING | Mouth leads device output |
| Voice-manager policies | `managers/playback-manager.ts` (steal/reject) | `queue/interrupt/replace` only | PARTIAL | No barge-in path (P1-2) |
| ACT dispatch | `llm-streaming-control/{controller,parsers/act}.ts` | daemon emits `emotion.tag`; Dart strips, never dispatches | MISSING | `DELAY`/`call` semantics absent; narrative ACT bodies dead-lettered |
| Math/chem verbalizers | `packages/speech-transformer-{math,chem}` | UST protects `^`/`*` only | MISSING | Formulas reach TTS as raw TeX |
| TTS synthesis (bytes) | provider SDKs | `crates/anima-speech` (26 providers, Kokoro ONNX); Flutter Piper CLI | FULL | `speech_engine_status.dart:1-16` header stale (claims zero `speech.synthesize` callers; playground + pacing call it) |
| STT streaming | daemon transcription providers | `crates/anima-stt` (Deepgram/Aliyun/whisper-local); `stt_session_controller.dart:38`, `vad_gate.dart:30` | FULL | Unawaited sends (P1-17) |
| Gemini Live relay | provider Bidi | daemon `live_session.*`; `live_session_client.dart:78,185,244,348` | FULL | No VAD on Live mic path (`live_session_controller.dart:260-270`); client header stale |
| Thinking fillers / pacing | `llm-streaming-control` timeline specials | `pacing_decisions.dart:25`, `turn_pacing_controller.dart:58` | PARTIAL | P1-16 |
| Card codec + PNG export | `packages/ccc/src/{codec,export/{json,png,apng,md}}` | `parse_card_json` + PNG import; PNG write retired w7409 | PARTIAL | P2-8; APNG/MD upstream are stubs |
| Card CRUD + metadata | stage-web editors | `gateway.rs:3286-3508` → `core.rs:3127-3522` → `CardRepo`/`CardMetadataRepo` | FULL | `cards_screen.dart` list/open/create/save/import/delete/metadata all live |
| Outfits (wear) | stage-ui-* slots `[INFERENCE]` | splice into `extensions.airi.outfits` (`core.rs:3187`) | STUB | P1-14: zero renderer readers |
| VFX mappings / capability flags | Three `vfx/auras/` (`DEFAULT_VFX_MAPPINGS` mirrored `model_customizer_screen.dart:40`) | round-trip on `display-model.resolve` | STUB | P1-14: saved rows die at resolve |
| Scenes / backgrounds | `stage-layouts` background store `[INFERENCE]` | no scene verb (client-local `scenes.json`, 2 JPG builtins) | PARTIAL | P2-5 |
| Stickers | stage-web overlays | `gateway.rs:1530-1570` → `core.rs:2756-2835` → `StickerRepo` | FULL | Ephemeral overlay works; `spawn_sticker` comments-only (P2-5) |
| Onboarding V3 | `apps/stage-tamagotchi` onboarding windows | atomic `onboarding.commit_starter` (`core.rs:3398`); `onboarding_flow.dart`, `draft_store.dart`, `starter_cards.dart:108` | FULL | P2-6 draft fields dropped |
| i18n | `packages/i18n` — 10 locales, EN 140 KB+21 KB YAML | `i18n.translate` error stub; `app_en.arb` 15 keys EN-only | STUB | P2-7 |
| Theme | stage-web theme tokens | `ThemeSettings` (`settings.rs:305`); `app_theme.dart:18` OKLCH→seed approx | PARTIAL | `hueDynamic` ignored (P2-1); direct painters bypass settings |
| Desktop shell | `apps/stage-tamagotchi*` multi-window, `electron-*` | single-window `NavigationShell` (7 dests, `IndexedStack :584`) | RETIRED-INTENTIONAL | Multi-window/caption-window/powerMonitor have no consumer |
| Mobile (Capacitor pocket) | `apps/stage-pocket/{android,ios}` | Flutter native mobile (sole UI) | RETIRED-INTENTIONAL | — |
| Loading screens | `packages/ui-loading-screens` | `loading_placeholder.dart:10` + spinners | PARTIAL | No branded startup/error screens |
| Dating-sim (UI surface) | — | `dating_screen.dart` (load/persist/choose/generate, 8 KiB cap `:11`) | FULL (engine) | P1-10 settings surface |
| Settings hub | stage-web settings pages | 29-section table (`core.rs:501-537`); `settings_screen.dart` | FULL | P0-8 loop, P2-5 routes, P2-1 dead fields |

---

## Prioritized fix & port roadmap

Two tracks. **Track A** is Red→Green runtime bugfixes on seams that already exist —
no new features, each independently shippable. **Track B** is upstream ports, ordered
by value-per-effort. Do not start B2+ before A1–A3 land: ports built on a gated-off
chat path inherit the gate.

## Track-A Resolution Status (2026-12-16)

- **Resolved (19 / 20 — A1–A19)** via Red→Green TDD across three commits:
  - **Wave 1 (`f94e8cf89`):** A1, A2, A4, A5, A6, A7, A10, A13, A16; plus Wave-1 foundations for A3 (SQLite card export + scoped journal/summaries), A8 (daemon-side MCP secret resolution), A9 (attachments-only send), A17 (abort-raced synth, duplicate-ID cancel, chat Stop `stopAll()`), and A19 (Rust NaN sanitization).
  - **Wave 2 (`196b32829`):** A3 (full restore of `memory_embeddings`, `echo_chips`, `settings`, `characters`), A8 (MCP Add/Delete UI + masked-secret guard), A9 (chat stream error banner), A11 (`enabled` + composite `provider:instance` enforcement across all 6 non-chat RPCs + sanitized `stmm.rebuild_today` errors), A12 (live `retrieval.search` wired to `MemoryRetrieval`), A14 (`DatingScreen` character resolution/guard), A17 (`PcmPlayer` generation guard on `play`/`playToEnd`), A18 (pacing filler resolution before commit + play-timeout release), A19 (VRM/MMD `kind` branching, vowelless MMD lip-sync, `textureId == 0` rejection), and A20 partial (`StageScreen` wired to `StageControlStripSettings.fromSettings`).
  - **Wave 3:** A15 (local GGUF `req.tools` prompt injection, tool-call parsing, and streamed `finish_reason: "tool_calls"` emission).
- **A20 integration (2026-12-16):** `theme.hueDynamic`, `general.language` (with the existing English-only localization fallback), `general.disableTransitions`, saved `VisionSettings` provider/model/strategy prompt, `DatingSimSettings` evaluation/narrative hints, saved `UserProfileSettings` prompt injection, and `ConsciousnessSettings.activeCustomModel` now have runtime readers. `StageScreen` hydrates saved outfit/capability/VFX metadata, offers an outfit switcher, and renders bounded saved-keyword VFX auras.
- **Open (1 / 20): A20 remains partial, not 20/20 certified.** The stage computes outfit mesh/expression state and exposes capability/outfit callbacks, but those callbacks have no production consumers; saved capability labels/usable policy do not yet reach native expression/motion dispatch. No native mesh-visibility/outfit-expression operation was added. The remaining historical dead-field inventory is not certified resolved by these narrower readers.

## Track B1–B5 Resolution Status (2026-12-16)

Reference research: [`dasilva333/airi` read-only scout](dasilva333-airi-scout-2026-12-16.md). The report is a pinned pre-port snapshot, not a statement of today's local implementation. Tachie was absent from that fork; B5 is a separate Flutter sprite-stage implementation, not a fork Tachie transplant. Cloudflare/BYOS and the retired web stack remain excluded.

| Track | Integrated behavior | Verification boundary |
|---|---|---|
| B1 | PCM vowel analysis, bounded five-vowel frames, channel/C ABI/native VRM and MMD sinks, scalar fallback | Deterministic Dart/native tests; no device audiovisual synchronization certification |
| B2 | Incremental sentence chunking, bounded preparation lookahead, ordered playback and abort ownership | Queue/production-binding/chat tests; no live external TTS provider claim |
| B3 | Named motion channel/API, VRMA parsing and body retargeting, crossfade/idle restoration, native MMD/Spine paths | Headless format/mixer/channel/native tests; no GPU/device visual smoke |
| B4 | Bounded ACT JSON/short forms, actor/delay/sticker parsing and ordered Flutter dispatch | Daemon and Dart tests; arbitrary tool calls/camera actions are not introduced |
| B5 | Cross-platform Flutter Tachie manifest/sprite composition and model routing | Widget/asset-error tests; `ModelKind.tachie` correctly has no native render-settings section |

### Scoped final integration verification

The authorized final gate was narrowed to affected surfaces; **no full-workspace/full-app pass or full-app coverage floor is claimed**. Observed gates: 232 wave/affected Flutter tests passed; 57 Rust integration tests passed (21 renderer + 36 daemon); changed-crate all-target Clippy (`anima-core`, `anima-daemon`, `anima-render`, `anima-channel`) passed with warnings denied; app and render-plugin `flutter analyze` reported no issues; render-plugin tests 27 passed; standalone C++ controller 250 checks / 0 failures; 51 golden fixtures current, 38 Rust golden tests and 31 Dart golden tests passed; fresh debug daemon build succeeded and live cross-stack tests 4 passed / 0 skipped. Scoped changed tracked Dart coverage against `HEAD`: **636/645 lines (98.60%), 242/248 branches (97.58%), PASS**. Untracked new files are not included by the checker's `git diff HEAD` input. The preserved LCOV is `~/.cache/7n1m4/trackb-w1/flutter-diff-lcov.info`; the earlier single-lane LCOV was not a valid full-app floor measurement.

## Wave-4 P2 Runtime Seam Resolutions (2026-12-16)

- **P2-3 (`acp.event`):** `DaemonClient.onAcpUpdate` dispatches `kind == "update"` frames (with `onAcpPermission` unchanged); `AcpStatusScreen` renders a bounded newest-first `Updates (N)` section (cap 20) and cleans up on dispose.
- **P2-4 (native stage lifecycle):** `ModelStageRuntime.clear()`/`load()` generation race fixed (`_resetSinks()` synchronous; generation guard after `await _clearHandle()` in both `load()` and `clear()`; dispose errors caught inside `_clearHandle()`); `MethodChannelModelBackend.dispose` absorbs `invalid-handle` so double-dispose is idempotent per `ModelBackend.dispose` contract.
- **P2-6 (onboarding):** draft preferences now write their selected daemon sections, starter-card provider selection follows the existing platform/catalog rules, and `acting.pacing` is compiled into the card. Card + completion flag retain their daemon transaction. Preference writes occur afterward, independently and best-effort; they are **not** part of that atomic transaction, and failures do not prevent entering the stage.
- **P2-8 (card export):** JSON export now opens a native file-save dialog with exact UTF-8 bytes, reports the saved location, and distinguishes cancellation/failure. PNG export remains retired.
- **P2-5 (stage/theme/stickers):** `StickerSpawnButton` duration dialog now uses a private sentinel (`_StickerForever`) so barrier/back dismissal (`null`) cancels instead of spawning an eternal sticker, while "Until removed" maps to `duration = null`; `AnimaApp` subscribes to `settings.changed` for section `'theme'` with generation guard + dispose cleanup; `StageScenesScreen.onCommitSelection` writes the card mirror BEFORE local `StageSceneStore` commit and aborts on failure (Activate, Clear active, Remove active), and `NavigationShell._activateBackdrop` preserves list-row `id` fallback (`entry['id'] ?? entry['name']`).

### Track A — Immediate runtime bugfixes (Red→Green)

| # | Status | Fix | Where | ~Effort |
|---|---|---|---|---|
| A1 | Resolved (`f94e8cf89`) | Pass `toolsEnabled` (and `sceneHint`/`triggerOnly`) from Flutter chat; default-on when tools configured | `daemon_client.dart:998-1015`, `chat_composer_controller.dart:804-810`, `gateway.rs:1825` | <30 min |
| A2 | Resolved (`f94e8cf89`) | Drop `'local-llm'` from Audio/LLM load loop (or per-section try/catch) | `audio_llm_settings_screen.dart:73` | <2 min |
| A3 | Resolved (`f94e8cf89` + Wave 2) | Vault: read SQLite `cards` in `collect_archive`; carry `character_id`/`universe_id` both ways; restore `memory_embeddings`/`echo_chips`/`settings`/`characters` | `gateway.rs:1686,1778`, `vault.rs:630-648,692-715,985-1015` | ~1–2 h |
| A4 | Resolved (`f94e8cf89`) | Add `require_actions` to `mcp.config.get` | `gateway.rs:4066` (mirror `:1344-1346`) | <2 min |
| A5 | Resolved (`f94e8cf89`) | Subscription ref-counting on shared `DaemonClient` (unsubscribe only at zero) | `stage_overlay_state.dart:656-664,693-705`, `chat_screen.dart:581,627-637` | ~30 min |
| A6 | Resolved (`f94e8cf89`) | Fix `emotion.tag` actor filter (accept `"default"` when a card is selected, or publish the selected card id) | `chat_screen.dart:649-653`, `events.rs:25,135` | <15 min |
| A7 | Resolved (`f94e8cf89`) | Providers PK → composite `(id, instance_id)`; preserve `accountId`/`extra_json`; scope secret fetch by instance | `anima-store/src/lib.rs:88-94,315-343,871-873`, `core.rs:1480,1512-1525,1543` | ~1 h |
| A8 | Resolved (`f94e8cf89` + Wave 2) | MCP screen: resolve stored unmasked secrets daemon-side; add Add/Delete server UI; stop forwarding `"********"` | `mcp_config_screen.dart:175-280,382-480`, `gateway.rs:3965-4060,4150,5798-5845` | ~2 h |
| A9 | Resolved (`f94e8cf89` + Wave 2) | Image-only send: daemon accepts attachments-only (or Flutter sends `triggerOnly`); surface stream errors in UI | `gateway.rs:1814-1816,2051-2065`, `chat_composer_controller.dart:759-762,797`, `chat_screen.dart:799-807` | ~30 min |
| A10 | Resolved (`f94e8cf89`) | Per-turn cancel token (don't remove sibling turn's registration) | `gateway.rs:1849`, `chat.rs:2125-2130` | ~30 min |
| A11 | Resolved (Wave 2) | `enabled`/composite-id enforcement on 6 non-chat RPCs; sanitize `rebuild_today` errors | `gateway.rs:2357,2834,2852,2914,3080,5416,5540` | ~30 min |
| A12 | Resolved (Wave 2) | `retrieval.search`: wire real `MemoryRetrieval` (chat already does) or report honestly in both verbs | `gateway.rs:3261,3269-3281` | ~30 min |
| A13 | Resolved (`f94e8cf89`) | Memory scope + ms timestamps in `MemoryScreen` | `memory_screen.dart:158,166,335,354,389` | <15 min |
| A14 | Resolved (Wave 2) | Dating: resolve/guard `characterId` before `datingSimGet`; wire a chat entry point or remove the dead prompt; fix catalog misroute | `dating_screen.dart:67,113`, `gateway.rs:2977`, `settings_catalog.dart:405-412`, `settings_screen.dart:529` | ~30 min |
| A15 | Resolved (Wave 3) | Local GGUF: inject `req.tools`, emit `finish_reason: "tool_calls"` | `anima-local-llm/src/lib.rs:365-415,509-565` | ~1 h |
| A16 | Resolved (`f94e8cf89`) | Forward MCP `headers` + `cwd` on both client builders | `chat.rs:565-605`, `gateway.rs:5798-5845`, `settings.rs:1615-1630` | ~30 min |
| A17 | Resolved (`f94e8cf89` + Wave 2) | Speech: race synthesis against abort; fix duplicate-ID orphan; `speechQueue.stopAll()` + `player.stop()` on chat Stop; generation guard on `play`/`playToEnd` | `main.dart:233-239,282-292`, `speech_intent_queue.dart:120,140-160,208-225`, `chat_screen.dart:1247-1255`, `pcm_player.dart:74-171` | ~1–2 h |
| A18 | Resolved (Wave 2) | Pacing: feed `observeReasoning` (or delete the classifier); resolve filler text before committing category; don't settle silently on hang | `pacing_decisions.dart:548-660,821-825,862-876`, `turn_pacing_controller.dart:311-420` | ~1 h |
| A19 | Resolved (`f94e8cf89` + Wave 2) | Native cues: branch on `kind` (motion→animation, vfx→effect, emotion→expression) or drop `kind` from the Dart model; sanitize NaN in Rust sinks; reject `textureId=0` | `vrm_native/mod.rs:340,357-360,897`, `mmd_native/mod.rs:1608,1631,1644,1672`, `cpp/render_contract.cpp:131-132,654-655`, `live2d_native/mod.rs:355-369`, `method_channel_backend.dart:94-105` | ~1–2 h |
| A20 | Partial (settings readers, stage metadata switcher and VFX integrated; native outfit/capability consumption still open) | Wire-or-label every remaining write-only surface; do not count unconsumed renderer callbacks as execution | see resolution status above and P1-14/15/13, P2-1 | per surface |

### Track B — Upstream ports (longer-term, value-ordered)

| # | Port | Upstream source | Notes |
|---|---|---|---|
| B1 | Viseme lip-sync driver (5 weights through `setLipSync` or a new verb) | `model-driver-lipsync` vowel-driver + `profile.json` | Smallest high-impact AV win; MMD slots already resolve locally |
| B2 | Streaming TTS chunker (+ concurrent synth, seq-ordered playback with receipts) | `pipelines-audio/.../tts-chunker.ts`, `speech-pipeline.ts`, `packages/audio` playback | Largest perceived speech-latency gap; fixes P1-1/P1-17 structurally |
| B3 | Named motion playback + crossfade, `.vrma` support | `motion-manager.ts`, `animation-manager.ts`, `motion-driver-magic`, `idle_loop.vrma` | Needs a `playMotion` verb channel→ABI→drivers (A19 is the prerequisite) |
| B4 | ACT dispatch with ordered special interleaving (emotion/motion/VFX, `DELAY`, `ACTOR`, `STICKER`) | Fork `composables/queues.ts`, `llm-marker-parser.ts` | Integrated bounded grammar/dispatch; arbitrary `call` chains are not part of the inspected fork grammar |
| B5 | Tachie 2D sprite renderer | `packages/stage-ui-tachie` | Only capability with zero local substrate; declare out of scope if 2D cards don't matter |
| B6 | `ccc` PNG export to real files | `packages/ccc/src/export/png.ts` (`ccv3` via `meta-png`) | Only if card interchange matters; also fix P2-8 JSON-to-disk |
| B7 | Provider catalog dedup (runtime-neutral defs) | `packages/provider-inference` | Reference for fixing P0-3 class; separate defs from UI persistence |
| B8 | Chat importers (ChatGPT/Claude/SillyTavern/Character.AI) | `packages/chat-importers` | Anima imports only its own JSONL today |
| B9 | `computer-use-mcp` desktop server | `services/computer-use-mcp` | Compatible once A1/A8/A16 land |
| B10 | Branded loading/error screens | `packages/ui-loading-screens` | Cosmetic; lowest priority |
| B11 | Plugin SDK host | `packages/plugin-{protocol,sdk*}` | Strategic, not urgent; MCP+ACP cover today's needs |
| B12 | Eye-tracking/touch/orbit/beat-sync/ambient-filter/outline/IBL | various stage-ui pkgs | Port only on demand; no local substrate |

### Explicitly not porting (intentional retirements — do not re-add blindly)
Electron multi-window desktop (`stage-tamagotchi*`, `electron-*`), Capacitor pocket
(`stage-pocket`, `cap-vite`), web stack (`apps/stage-web`, deleted), DuckDB-WASM /
BYOS-cloud sync / OAuth server auth, Cubism Core bundling (user-fetched gate stays;
former Live2D DSL retired w7387), MMD Ammo physics (documented non-goal), Discord bot
(stub stays stub), full multi-locale i18n (only if EN lock is ever lifted).

---

*Sources: `upstream-audit-core` and `upstream-audit-stage` scout sweeps, 2026-12-16.
Companion: `front-back-interaction-matrix.md` (117 verbs · 9 topics · 8 D-Bus methods).
`[INFERENCE]` = upstream internals not opened within audit budget (motion-driver-magic,
stage-layouts, tachie compositing, ui-loading-screens/src, tamagotchi powerMonitor/window
handlers, pocket bridge files).*
