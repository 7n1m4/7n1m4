# Wave-3 Verb Inventory — missing/new daemon verbs

> Built 2026-12-09 by `wave3-inventory-b` from: deletion-map.md BLOCKED entries,
> frozen blob `/tmp/wave3-frozen-evidence.json` (sha256 verified
> `d65ee637c7ab83222b1417417dddc6613ca32381db13ade2ac3bdf6bf2`, 74 verbs), direct
> `crates/anima-daemon/src/gateway.rs` handler scan (9,258 lines), and TS
> `daemonRequest(...)` scan over `packages/stage-ui/src/stores/**` (only 5 direct
> literals: `journal.delete`, `settings.get`, `stmm.delete`, `stmm.ensure_yesterday`,
> `stmm.rebuild_today`; all other verbs arrive via `composables/daemon-*.ts` helpers).
>
> **Dedupe rule:** same missing verb needed by N files = 1 V-item listing all N.
> Shapes marked `TBD-from-TS` must be specced by the owning B-lane worker from the
> cited TS source — this inventory records existence + area only.
> **Gate order (R-001..R-006 escrow, copied to `rulings.jsonl`):** gap verdict =
> first failing criterion consumers → verb → caller → dynamic-risk.

## V-items: missing or incomplete daemon verbs (32)

### Providers & speech (V-01..V-08) — area `providers.*` / `speech.synthesize` / `stt.transcribe`

Handler area: `gateway.rs:933-959` (`providers.list/save/delete`), `:2890` (`providers.models`),
`:3868` (`speech.synthesize`, gated, 6-id allowlist), `:4016` (`stt.transcribe`, gated).
Deletion-map BLOCKED-B cites `providers.*`/`speech.synthesize` for 33 files.

- **V-01 `providers.get_instance`** — single-instance read by id. Needed by:
  `providers/runtime/instances.ts`, `providers/runtime/instance-store.ts` (Wave-2 L4:
  `providers.delete` ignores instanceId; no get verb). Shape TBD-from-TS: request
  `{instance_id}` → instance row. Allowlist: none (providers.* ungated).
- **V-02 `providers.validate`** — config validation incl. secret redaction
  (`providers/runtime/validation.ts`). Needed by: `providers/runtime/validation.ts` (HOLD),
  `providers/converters.ts` (L5 partial-coverage: validate uncovered).
- **V-03 `providers.list_voices` / capabilities** — voice catalog + engine capabilities.
  Needed by: `providers/types.ts` (L4: no listVoices/capabilities verb),
  all `providers/*-audio-utils.ts`, `providers/elevenlabs/native.ts`,
  `providers/voicevox/engine.ts`, `providers/kokoro-audio-utils.ts`,
  `providers/moss-audio-utils.ts`, `providers/pocket-audio-utils.ts`,
  `providers/ming3-audio-utils.ts`, `providers/ming3-catalog.ts`.
- **V-04 `providers.load_model` / `dispose_instance`** — local-engine lifecycle
  (web-rwkv, web-llm, whisper-local, moondream, apple-core-ai). Needed by:
  `providers/runtime/lifecycle.ts`, `providers/runtime/models.ts`,
  `providers/web-rwkv/index.ts`, `providers/web-llm/index.ts`,
  `providers/whisper-local/index.ts`, `providers/moondream/index.ts`,
  `providers/apple-core-ai/index.ts`, `providers/registry/local-engines.ts`,
  `providers/registry/chat-local.ts`, `providers/openai-compatible-builder.ts`.
- **V-05 `speech.synthesize` allowlist expansion** — verb exists but gated to 6 ids
  (airi-audio-server, openai-audio-speech, openai-compatible-audio-speech,
  xai-audio-speech, index-tts-vllm, comet-api-speech). Missing ids:
  kokoro, moss, pocket, ming3, whisper, elevenlabs-native, voicevox-family,
  aliyun-nls. Needed by all V-03 files + `modules/speech.ts` (L8 wrapper-only).
  Allowlist implication: extending `ALLOWED` in `gateway.rs:3868` handler is the
  whole daemon change; per-id admission tests required.
- **V-06 `speech.synthesize` streaming/chunked response** — SSE/chunked audio stream
  surface (`providers/sse-audio-stream.ts`). Needed by: `providers/sse-audio-stream.ts`,
  `providers/aliyun/stream-transcription.ts` (streaming side).
- **V-07 `stt.transcribe` streaming/segmented mode** — verb implemented
  (`gateway.rs:4016`, returns `{text}`) but one-shot only. Needed by:
  `providers/test` hearing files, Wave-2 L8 `modules/hearing.ts` + `hearing-store.ts`
  (verb-missing after wrapper-only correction), HOLD
  `modules/hearing-speech-input-pipeline.ts` (739 ln pipeline).
- **V-08 Catalog/registry verbs** — `providers.catalog` (free-ai remote catalog,
  `providers/free-ai-catalog.ts` HOLD) + registry metadata projection
  (`providers/registry/index.ts`, `chat-local.ts`, `local-engines.ts`, `speech.ts`,
  `transcription.ts` — registry conversion TS-only today).

### Memory & journal (V-09..V-11) — area `stmm.*` / `journal.*` / `retrieval.*`

Existing covered: `stmm.list/upsert/rebuild/delete/rebuild_today/ensure_yesterday`,
`journal.append/search/delete`, `retrieval.status/search` (all feature-class in blob).

- **V-09 `lifetime.*`** — lifetime freeze/section-unlock lifecycle. Needed by:
  `memory-lifetime.ts` (L2 verb-missing: no dedicated verb; `retrieval.*`/`stmm.*` partial).
  Shape TBD-from-TS: freeze section, unlock-by-Jev result, chunk summary upsert.
- **V-10 Journal index-pass verb** — background non-destructive index pass distinct
  from explicit rebuild. Needed by: `memory-text-journal.ts` (L2 verb-missing),
  `modules/tools/text-journal.ts` (L2 verb-missing).
- **V-11 Backup restore/provision semantics** — `vault.archive.collect/inspect/apply`
  exist (`gateway.rs:1146-1200`) but backup provisioning behavior uncovered.
  Needed by: `backup.ts` (L2 verb-missing), Wave-1 BLOCKED-C `mcp.ts` chain note.

### Platform services (V-12..V-17)

- **V-12 `mcp.provision`** — MCP server provisioning lifecycle beyond
  `mcp.config.get/set` (exist, `gateway.rs:3350/3359`, feature-covered).
  Needed by: `mcp-tool-bridge.ts`, `mcp-web-config.ts`, `mcp.ts` (L7, maga-B TS-only provisioning + ACL).
- **V-13 `mcp.tool_filter`** — tool filtering/allowlist projection.
  Needed by: `mcp-tool-bridge.ts` (L7 verb-missing). Pairs with V-12.
- **V-14 `discord.send`** — outbound message verb (lifecycle `discord.status/start/stop`
  exist `gateway.rs:3388-3412`, feature-covered; outbound uncovered, maga-C).
  Needed by: `modules/discord.ts` (L8 partial-coverage), HOLD `modules/discord-outbound.ts`.
- **V-15 `display-model.list`** — catalog listing; `display-model.resolve` exists
  (`gateway.rs:1067`) but blob class `none` (zero Flutter wrappers/callers).
  Needed by: `display-models.ts` (L7 partial-coverage: catalog uncovered).
- **V-16 `acp.list_agents` registry implementation** — stub returns Err
  "not implemented … no persistent agent registry (acp.json) wired yet"
  (`gateway.rs:3669`, `implemented: false` in blob — the only unimplemented of 74).
  Feature callers exist (3) against a dead handler. Needed by: ACP surface generally.
- **V-17 `event_log.append` caller-side admission** — verb exists (`gateway.rs:1946`)
  but blob class `wrapper-only` (wrapper=1, feature=0). Daemon work: none expected;
  listed here because deletion-map BLOCKED-B cites `event_log.*` for `event-log.ts`
  (L2 wrapper-only gap). B-lane worker confirms no daemon change vs F-item.

### HOLD-cluster verbs — entirely new areas, no daemon verb today (V-18..V-32)

All 69 HOLD files are deletion-map BLOCKED-A ("no covering daemon verb and no
Flutter feature caller") except `modules/index.ts` (BLOCKED-C, consumers-only).
HOLD files contain zero `daemonRequest` literals (verified by scan) — every verb
below is net-new. Shapes TBD-from-TS.

- **V-18 `agentic.presence` / memory-scan trigger** — autonomous-cycle front half
  (presence → memory scan). Needed by: `agentic.ts` (934 ln), `presence.ts` (417 ln).
- **V-19 `agentic.decide` / execute** — Jev decision + ranking policy server-side.
  Needed by: `agentic.ts`, `agentic-intentions.ts` (230 ln, `AUTONOMOUS_RANKING_POLICY`),
  `companion.ts` (1464 ln), `entity-ledger.ts` (562 ln), `modules/system-one.ts` (871 ln, `JEV_TRIAGE_SCHEMA`).
- **V-20 `chat.context` assembly** — server-side context-message composition.
  Needed by: `chat/context-providers/{datetime,eternal-record,expressions,index,scenes,stickers}.ts`,
  `chat/context-store.ts`, `chat/hooks.ts`, `chat/compaction.ts`, `chat/input-bridge.ts`,
  `chat/intrusions.ts` (dream/climax intrusion evaluation), `chat/salience.ts`,
  `chat/tool-bridge.ts` (lenient-JSON marker parsing).
- **V-21 `vision.capture` / orchestration** — screen capture + observation routing.
  Needed by: `modules/screen-watcher.ts` (797 ln, PNG decode),
  `modules/vision/orchestrator.ts` (626 ln), `chat/salience.ts` (RWKV Δh gate consumer).
- **V-22 `audio.input_pipeline` / VAD** — mic capture, VAD worklet hosting, hearing pipeline.
  Needed by: `ai/models/vad.ts` (`useVAD`), `audio.ts` (289 ln, device/context),
  `modules/hearing-speech-input-pipeline.ts` (739 ln). Overlaps F-05/V-07 for STT leg.
- **V-23 `embassy.*` / peers relay** — Live2D/embassy inbox + peer presence.
  Needed by: `embassy-inbox.ts` (417 ln), `peers.ts` (196 ln),
  `modules/libp2p.ts` (1041 ln, transport guards), `configurator.ts`,
  `modules/cloudflare.ts` storage leg (1455 ln).
- **V-24 `cloudflare.auth`** — OAuth 2.0 PKCE + token storage server-side.
  Needed by: `modules/cloudflare-auth.ts` (223 ln), `modules/cloudflare.ts`.
- **V-25 `cors_proxy.host`** — CORS reverse-proxy worker hosting.
  Needed by: `modules/cors-proxy-worker-script.ts` (602 ln, `CORS_PROXY_WORKER_SCRIPT`, `EmbassyDO`).
- **V-26 `nap_chat.*`** — nap-chat session lifecycle.
  Needed by: `nap-chat.ts` (591 ln), `nap-chat-coordinator.ts` (242 ln).
- **V-27 `motion.generate`** — text-to-motion / VRMA generation surface.
  Needed by: `modules/text-to-motion.ts` (387 ln), `modules/tools/motion.ts` (132 ln),
  `modules/tools/bash.ts` (51 ln, tool-exec leg — confirm shell-tool admission separately).
- **V-28 `live_session.*`** — Gemini Live Bidi session execution.
  Needed by: `modules/live-session.ts` (1080 ln), `modules/gemini-live-seams.ts` (432 ln).
- **V-29 `sync.*`** — BYOS sync engine (merge, lease, tombstones).
  Needed by: `sync-engine.ts` (3749 ln), `sync-engine-merge.ts` (218 ln),
  `sync-lease.ts` (71 ln), `sync-tombstones.ts` (59 ln).
- **V-30 `gaming.*`** — Factorio/gaming module factory surface.
  Needed by: `modules/gaming-factorio.ts` (3 ln shim), `modules/gaming-module-factory.ts` (39 ln).
- **V-31 `plugin_host.*`** — plugin capability listing / devtools host surface.
  Needed by: `plugin-host-capabilities.ts` (15 ln), `devtools/plugin-host-debug.ts` (192 ln),
  `devtools/websocket-inspector.ts` (60 ln), `perf-tracer-bridge.ts` (143 ln).
- **V-32 `stage.*` library verbs** — background/sticker/widget library + settings-island surface.
  Needed by: `background.ts` (605 ln), `stickers.ts` (634 ln), `stage-widgets.ts` (82 ln),
  `settings/controls-island.ts` (28 ln), `lhack.ts` (149 ln), `vhack.ts` (132 ln),
  `markdown-stress.ts` (467 ln), `animadex-wizard.ts` (335 ln), `custom-characters.ts` (79 ln),
  `modules/twitter.ts` (51 ln), `proactivity.ts` telemetry leg (1084 ln — heartbeat verbs
  may split into V-18 at worker discretion; keep proactivity presence leg with V-18),
  `proactivity-telemetry.ts` (278 ln).

## Covered verbs — no daemon work (62 of 74)

Blob `verb_summary` class `feature` (feature callers ≥1), handler implemented:
`core.status`, `providers.list`, `providers.save`, `providers.delete`,
`providers.models`, `settings.get`, `settings.set`, `i18n.translate`,
`vault.status`, `vault.secret_key_policy`, `vault.archive.collect`,
`vault.archive.inspect`, `vault.archive.apply`, `sessions.media.scrub`,
`sessions.list`, `sessions.export`, `sessions.import`, `sessions.delete`,
`sessions.fork`, `sessions.activate`, `sessions.universe.set`, `sessions.auto_title`,
`chat.send`, `chat.cancel`, `chat.history`, `stmm.list`, `stmm.upsert`, `stmm.rebuild`,
`stmm.delete`, `stmm.rebuild_today`, `stmm.ensure_yesterday`, `journal.append`,
`journal.search`, `journal.delete`, `event_log.recent`, `event_log.clear`,
`retrieval.status`, `retrieval.search`, `cards.list`, `cards.get`, `cards.export`,
`cards.import`, `cards.create`, `cards.update`, `cards.delete`, `cards.metadata`,
`cards.metadata.set`, `cards.outfits.set`, `mcp.list_servers`, `mcp.tools_list`,
`mcp.config.get`, `mcp.config.set`, `mcp.status`, `mcp.test`, `discord.status`,
`discord.start`, `discord.stop`, `acp.run`, `acp.list_sessions`, `acp.cancel`,
`acp.create_session`.

## Existing-but-uncovered verbs — daemon done, Flutter gap (12 feature=0, cross-ref F-items)

| verb | blob class | handler | gap owner |
|---|---|---|---|
| `acp.prompt` | wrapper-only | `gateway.rs:3576` impl | F-06 |
| `dating_sim.get/set/evaluate/generate_choices` | wrapper-only | `gateway.rs:2386-2460` impl | F-01 |
| `display-model.resolve` | none (no wrapper) | `gateway.rs:1067` impl | F-03 (+V-15 catalog) |
| `echo.upsert/list/delete` | none (no wrapper) | `gateway.rs:2528-2591` impl | F-02 |
| `event_log.append` | wrapper-only | `gateway.rs:1946` impl | F-07 / V-17 |
| `speech.synthesize` | wrapper-only | `gateway.rs:3868` impl, gated | F-04 (+V-05/V-06) |
| `stt.transcribe` | wrapper-only | `gateway.rs:4016` impl, gated | F-05 (+V-07) |
| `acp.list_agents` | feature=3 but **not implemented** | `gateway.rs:3669` Err stub | V-16 |

*Settings sections:* `settings.get/set` cover all 25 daemon sections
(`core.rs:407-431`); no new settings verb needed — gaps are Flutter editors (F-08)
and Vue-consumer retirement (A-lanes), except `settings/controls-island.ts` UI
surface itself (V-32).
