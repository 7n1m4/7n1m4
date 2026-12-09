# Wave-3 Matrix v3 — 12 lanes, N/N reconciled

> Built 2026-12-09 by `wave3-inventory-b`. Census: 164 non-test `.ts` under
> `packages/stage-ui/src/stores/**` == frozen-blob targets 164/164, set-equal
> (verified vs `docs/autonomous-parity/wave3-evidence/wave3-frozen-evidence.json`, sha256
> `d65ee637c7ab83222b1417417dddc6118686613ca32381db13ade2ac3bdf6bf2`, HEAD `2d71bb44…`).
> Wave-2 mapped = 97 (L1 12 + L2 8 + L3 8 + L4 10 + L5 23 + L6 14 + L7 12 + L8 10,
> recovered from lead transcripts); −2 batch-1 deletions (`cadence-delivery.ts`,
> `startup-resources.ts`) = 95 live mapped + 69 HOLD = 164. HOLD set below is
> universe − mapped, every path verified on disk.
> Escrow: `docs/autonomous-parity/wave3-evidence/rulings.jsonl` (27 lines:
> R-001..R-015 + R-010a + R-016..R-026, copied from `docs/autonomous-parity/wave3-evidence/wave3-rulings.jsonl` after verify).
> Frozen blob (read-only evidence): `docs/autonomous-parity/wave3-evidence/wave3-frozen-evidence.json`
> (+ `.sha256` sidecar). All lanes read-only (`lane_type: read-only`).

## Scale sanity

Default granularity (A: 1 file/worker; B/C: ceil(items/2), ≤12/lane):
B1 ceil(8/2)=4, B2 ceil(9/2)=5, B3 ceil(15/2)=8, C1 ceil(5/2)=3,
C2 ceil(5/2)=3, C3 ceil(4/2)=2 → B=17, C=8. Total **69+17+8 = 94 workers
+ 12 leads = 106 agents** — below the 130–144 band (job 6: rebalance).
Rebalanced granularity (**1 item/worker**, ≤12/lane enforced): B1=8, B2=9,
B3=12 (15 items: pairs V-18+V-19 agentic, V-24+V-25 cloud-access,
V-31+V-32 host/stage surfaces share one worker each; 9 solo), C=5+5+4=14 →
**69+29+14 = 112 workers + 12 leads = 124 agents**. Still 6 short of the
130 floor; closing splits at dispatch (rows unchanged, all ≤12/lane):
V-03 → 3 workers (+2, B1=10), V-09 → 2 workers (+1, B2=10),
F-08 → 2 workers (+1, C2=6), F-13 → 3 workers (+2, C3=6) = **118 workers
+ 12 leads = 130 agents**, in band. Budget table below shows the
pre-split rebalance (112 workers / 124 agents).

## Lane rows

### A1 — agentic/proactivity/presence (lane_type: read-only, 12 files → 12 workers)
Owned: `packages/stage-ui/src/stores/agentic.ts`, `agentic-intentions.ts`,
`companion.ts`, `entity-ledger.ts`, `presence.ts`, `proactivity.ts`,
`proactivity-telemetry.ts`, `modules/nan0.ts`, `modules/system-one.ts`,
`embassy-inbox.ts`, `peers.ts`, `configurator.ts`.
Escrow: `docs/autonomous-parity/wave3-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave3-evidence/wave3-frozen-evidence.json`.

### A2 — chat context plane (lane_type: read-only, 12 files → 12 workers)
Owned: `packages/stage-ui/src/stores/chat/compaction.ts`,
`chat/context-providers/datetime.ts`, `chat/context-providers/eternal-record.ts`,
`chat/context-providers/expressions.ts`, `chat/context-providers/index.ts`,
`chat/context-providers/scenes.ts`, `chat/context-providers/stickers.ts`,
`chat/context-store.ts`, `chat/hooks.ts`, `chat/input-bridge.ts`,
`chat/intrusions.ts`, `chat/tool-bridge.ts`.
Escrow/blob as A1.

### A3 — perception/live/media engines (lane_type: read-only, 11 files → 11 workers)
Owned: `packages/stage-ui/src/stores/ai/models/vad.ts`,
`chat/salience.ts`, `modules/gemini-live-seams.ts`, `modules/live-session.ts`,
`modules/hearing-speech-input-pipeline.ts`, `modules/screen-watcher.ts`,
`modules/vision/orchestrator.ts`, `modules/text-to-motion.ts`,
`modules/tools/motion.ts`, `modules/tools/bash.ts`,
`modules/gaming-module-factory.ts`.
Escrow/blob as A1.

### A4 — cloud/sync/comms (lane_type: read-only, 11 files → 11 workers)
Owned: `packages/stage-ui/src/stores/modules/cloudflare.ts`,
`modules/cloudflare-auth.ts`, `modules/cors-proxy-worker-script.ts`,
`modules/discord-outbound.ts`, `modules/twitter.ts`, `sync-engine.ts`,
`sync-engine-merge.ts`, `sync-lease.ts`, `sync-tombstones.ts`,
`nap-chat.ts`, `nap-chat-coordinator.ts`.
Escrow/blob as A1.

### A5 — providers tail + stage content (lane_type: read-only, 11 files → 11 workers)
Owned: `packages/stage-ui/src/stores/animadex-wizard.ts`, `audio.ts`,
`background.ts`, `custom-characters.ts`, `providers/free-ai-catalog.ts`,
`providers/helpers.ts`, `providers/runtime/validation.ts`,
`providers/selectors/availability.ts`, `providers/selectors/config.ts`,
`modules/gaming-factorio.ts`, `speech-runtime.ts`.
Escrow/blob as A1.

### A6 — devtools/hack/stage surfaces (lane_type: read-only, 12 files → 12 workers)
Owned: `packages/stage-ui/src/stores/devtools/plugin-host-debug.ts`,
`devtools/websocket-inspector.ts`, `lhack.ts`, `vhack.ts`,
`markdown-stress.ts`, `modules/index.ts`, `perf-tracer-bridge.ts`,
`plugin-host-capabilities.ts`, `stage-widgets.ts`, `stickers.ts`,
`settings/controls-island.ts`, `modules/libp2p.ts`.
Escrow/blob as A1.

### B1 — provider/speech verbs (lane_type: read-only, V-01..V-08 → 8 workers @1 verb)
Owned items: V-01, V-02, V-03, V-04, V-05, V-06, V-07, V-08
(`verb-inventory.md`). Escrow/blob as A1.

### B2 — memory/platform verbs (lane_type: read-only, V-09..V-17 → 9 workers @1 verb)
Owned items: V-09, V-10, V-11, V-12, V-13, V-14, V-15, V-16, V-17.
Escrow/blob as A1.

### B3 — HOLD-cluster verbs (lane_type: read-only, V-18..V-32 → 12 workers)
Owned items: V-18..V-32 (15 items). Workers (≤12/lane): pair V-18+V-19
(agentic), pair V-24+V-25 (cloud-access), pair V-31+V-32 (host/stage
surfaces); solo V-20, V-21, V-22, V-23, V-26, V-27, V-28, V-29, V-30.
Escrow/blob as A1.

### C1 — dating/echo/display/speech callers (lane_type: read-only, F-01..F-05 → 5 workers @1)
Owned items: F-01, F-02, F-03, F-04, F-05 (`flutter-inventory.md`).
Escrow/blob as A1.

### C2 — acp/event/settings/chat/vision (lane_type: read-only, F-06..F-10 → 5 workers @1)
Owned items: F-06, F-07, F-08, F-09, F-10. Escrow/blob as A1.

### C3 — agentic/comms/stage/providers screens (lane_type: read-only, F-11..F-14 → 4 workers @1)
Owned items: F-11, F-12, F-13, F-14. Escrow/blob as A1.

## Budget table (rebalanced: 1 item/worker for B/C)

| lane | items | workers | notes |
|---|---|---|---|
| A1 | 12 files | 12 | 1 file/worker |
| A2 | 12 files | 12 | 1 file/worker |
| A3 | 11 files | 11 | 1 file/worker |
| A4 | 11 files | 11 | 1 file/worker |
| A5 | 11 files | 11 | 1 file/worker |
| A6 | 12 files | 12 | 1 file/worker |
| B1 | V-01..V-08 | 8 | 1 verb/worker |
| B2 | V-09..V-17 | 9 | 1 verb/worker |
| B3 | V-18..V-32 | 12 | 15 items, 3 thematic pairs + 9 solo |
| C1 | F-01..F-05 | 5 | 1 caller/worker |
| C2 | F-06..F-10 | 5 | 1 caller/worker |
| C3 | F-11..F-14 | 4 | 1 caller/worker |
| **total** | **69 files + 32 V + 14 F** | **112 workers** | **+12 leads = 124 agents (130 after dispatch splits, see Scale sanity)** |

Default granularity (B/C ceil(items/2)): 94 workers + 12 leads = 106 agents —
below the 130–144 band, hence the 1-item rebalance above (124 agents;
4 dispatch splits → 130, see Scale sanity).

## N/N reconciliation

- Census: 164/164, set-equal vs blob targets. ✓
- HOLD: union(A1..A6) = 69/69, pairwise disjoint, every path exists on disk. ✓
- V: union(B1..B3) = V-01..V-32, each exactly once (32/32). ✓
- F: union(C1..C3) = F-01..F-14, each exactly once (14/14). ✓
- Overlaps: none (A∥B∥C own disjoint universes: files / daemon verbs / Flutter callers). ✓
- Mapped (for the record): L1..L8 = 97 transcripts-recovered; 95 live + 69 HOLD = 164. ✓
