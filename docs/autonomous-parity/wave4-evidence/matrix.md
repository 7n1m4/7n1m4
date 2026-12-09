# Wave-4 Matrix — FLATTENED mode (4 lanes proposed)

> Built 2026-12-09 by `wave4-evidence` (Phase-0 single agent, coordinator-spawned,
> before any lane spawns). HEAD `e619d39b2ef8057ff48c1a672dac0f1afbef531c`
> (`git rev-parse HEAD`, matches the expected short sha `e619d39b` exactly).
> Tree state at build: no tracked modifications; untracked only
> (`.agents/skills/beads/`, `.beads/`, `.claude/`, `.codex/`, `.cursor/`,
> `.opencode/`, `docs/agents/issue-tracker.md`,
> `docs/autonomous-parity/wave3-retro.md`) — none touched by this builder.
>
> **Mode: FLATTENED** (per AGENTS.md §11.10 reading for this wave): the
> coordinator is the **sole spawner**; the two named leads
> (`wave4-validator` plus one aggregator lead) are **validators/aggregators
> only** — they spawn nobody, edit no lane-owned file, and only validate
> worker handoffs / aggregate verdicts. Workers report to the coordinator
> directly (single-channel final output, §11.7 handoff JSON gate still applies).
> No nested three-level supervision (§11.10 does not apply at this width:
> 4 lanes, ≤5 concurrent editing lanes cap respected).
>
> `rulings_head: R-026@a462e8618359`
> (first 12 hex of sha256 of `rulings.jsonl`; full sha256
> `a462e8618359ca025e54523ebb125a5d222bb59eb3103cc9a7ab17fc9090d61a`, byte-identical
> to `docs/autonomous-parity/wave3-evidence/rulings.jsonl` — copied, not re-decided;
> 27 lines: R-001..R-015 + R-010a + R-016..R-026, each exactly once.)
>
> Frozen blob (read-only evidence, pins HEAD above):
> `docs/autonomous-parity/wave4-evidence/frozen-evidence.json`
> sha256 `df3ca033814c686db925332e796fef8f935bdb35c40105926bb74db4c0b3c4ce`
> (+ `.sha256` sidecar, verified). Builder:
> `docs/autonomous-parity/wave4-evidence/wave4-build-evidence.py`
> (adapted from `docs/autonomous-parity/wave3-evidence/wave3-build-evidence.py`;
> verb/flutter/importer sections reused verbatim, scope narrowed — see its
> docstring). Gate record: `gate.json` in this dir.
> Escrow: `docs/autonomous-parity/wave4-evidence/rulings.jsonl` (copy of wave3).
>
> **V-16 current state (REPORT, gate-checked):** `acp.list_agents` is **still
> `implemented:false`** — the sole not-implemented verb of 74 at HEAD
> `e619d39b`. Handler `crates/anima-daemon/src/gateway.rs:3669`
> (`m.insert` line; verb string at `:3670`), body `:3671-3673` returns
> `Err("acp.list_agents is not implemented by the daemon: there is no persistent
> agent registry (acp.json) wired yet; use acp.run with an explicit command")`.
> Read-verified this build (gateway.rs:3669-3675); unit test at
> `gateway.rs:7336-7339` still asserts the not-implemented error. **No Wave-4
> daemon work has started.**

## Scope & census (narrow, not a full rebuild)

- **Verbs (8 entries):** V-16 `acp.list_agents` + V-01..V-08 surface
  (`providers.list/save/delete/models`, `speech.synthesize`, `stt.transcribe`)
  + `display-model.resolve` (F-03). All other wave3 verbs carried in the blob
  for context (74 total) but are **not** Wave-4 owned.
- **Flutter:** F-14 providers engines screens + F-03 display-model.
  Blob summaries at HEAD: `providers.list/save/delete/models` class `feature`
  (wrappers 1/1/1/1, feature callers 2/4/2/9 — `providers.models` method
  attribution heuristic note in `gate.json`, read-verified owner is
  `providersModels` `daemon_client.dart:961`); `speech.synthesize` and
  `stt.transcribe` **wrapper-only** (feature=0, R-005 applies);
  `acp.list_agents` feature=3 against the dead stub (V-16);
  `display-model.resolve` blob class `none` but read finds a real feature
  caller the regex misses: `apps/flutter/lib/ui/model_stage.dart:217`
  `client.call('display-model.resolve', …)` (manual top-up recorded in
  `gate.json` fixtures; wrapper still absent — F-03 = wrapper + catalog).
- **TS targets (38 = importer keys 38/38):** non-test
  `packages/stage-ui/src/stores/providers/**/*.ts` (37 files on disk) +
  `packages/stage-ui/src/stores/display-models.ts` (named in brief; R-019
  merge scope). `free-ai-catalog.ts` and `registry/**` are inside the 37.
  Universe scanned for importers: 2,400 files (apps+packages .ts/.vue/.tsx),
  same resolver as wave3 (multiline-aware). Headline importer counts (prod):
  `display-models.ts` 62, `providers/types.ts` 19, `web-rwkv/format.ts` 6,
  `apple-core-ai/index.ts` 5, rest 1–4; zero dynamic-import risk hits on the
  target set. Full per-file edges in blob `importers`.

## Lane rows (proposed; coordinator confirms before spawn)

FLATTENED: coordinator spawns all workers directly; `wave4-validator` and the
aggregator lead validate/aggregate only (no spawns, no edits to lane files).
All lanes write-disjoint; shared surfaces (wire types, generated TS bindings)
route through the coordinator (§11.6/§11.12), never lane-to-lane.

### W4-D1 — V-16 daemon `acp.list_agents` (lane_type: implementation)

Owned (exact paths):
`crates/anima-daemon/src/gateway.rs` (handler `:3669-3675` + test `:7336-7339`),
`crates/anima-daemon/src/core.rs` (new registry impl),
`crates/anima-channel/src/wire.rs` (agent-registry wire types, if new),
`crates/anima-channel/src/client.rs` (typed client leg, if needed).
Escrow: `docs/autonomous-parity/wave4-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave4-evidence/frozen-evidence.json`.
Flutter consumer already feature=3 (`acpListAgents`
`daemon_client.dart:2176`, caller `features/modules/acp_status_screen.dart:68`)
— daemon-only change, no Flutter edit in this lane.

### W4-D2 — V-01..V-08 daemon `providers.*` / speech / stt (lane_type: implementation)

Owned (exact paths):
`crates/anima-daemon/src/gateway.rs` (`providers.list:933`, `providers.save:943`,
`providers.delete:959`, `providers.models:2890`, `speech.synthesize:3868`,
`stt.transcribe:4016` — handler regions only; coordinate with W4-D1, same file:
**one of D1/D2 owns gateway.rs per dispatch, the other queues or the
coordinator serializes** — see Reconciliation),
`crates/anima-daemon/src/core.rs` (`providers_list:704`, `providers_models:720`,
`providers_save:778`, `providers_delete:916`, `stt_transcribe:1097`),
`crates/anima-channel/src/wire.rs` (provider/speech wire types),
`crates/anima-channel/src/client.rs` (`providers_list:264` region).
Escrow/blob as W4-D1. Note V-05 allowlist is exactly 6 ids at HEAD
(`gateway.rs:3874-3881`, verified in `gate.json`); V-01/V-02/V-04/V-08 gaps are
spec-from-TS shapes per wave3 `verb-inventory.md` V-01..V-08.

### W4-F1 — F-14/F-03 Flutter (lane_type: implementation)

Owned (exact paths):
`apps/flutter/lib/daemon_client/daemon_client.dart` (add `display-model.resolve`
wrapper; audit `speechSynthesize:1562`/`sttTranscribe:1600` feature gaps),
`apps/flutter/lib/features/providers/providers_screen.dart` (F-14 host),
`apps/flutter/lib/features/speech/` (F-04/F-05-adjacent playback/capture leg
paired with V-05..V-07 — only if coordinator scopes it here),
`apps/flutter/lib/ui/model_stage.dart` (F-03 caller `:217`, catalog leg),
`apps/flutter/lib/features/settings/avatar_model_settings_editor.dart`
(only if F-03 catalog host lands there — coordinator confirms).
Escrow/blob as W4-D1. R-005: wrapper-only (`speech.synthesize`,
`stt.transcribe`) counts as no caller until a feature caller lands.

### W4-T1 — TS providers repoint (lane_type: implementation)

Owned (exact paths): the 38 blob targets —
`packages/stage-ui/src/stores/display-models.ts`,
`packages/stage-ui/src/stores/providers/aliyun/{index,stream-transcription,token,utils}.ts`,
`providers/apple-core-ai/index.ts`, `providers/converters.ts`,
`providers/elevenlabs/{list-models,native}.ts`, `providers/free-ai-catalog.ts`,
`providers/helpers.ts`, `providers/kokoro-audio-utils.ts`,
`providers/ming3-audio-utils.ts`, `providers/ming3-catalog.ts`,
`providers/moondream/index.ts`, `providers/moss-audio-utils.ts`,
`providers/openai-compatible-builder.ts`, `providers/pocket-audio-utils.ts`,
`providers/registry/{chat-local,index,local-engines,speech,transcription}.ts`,
`providers/runtime/{instance-store,instances,lifecycle,models,validation}.ts`,
`providers/selectors/{availability,config}.ts`, `providers/sse-audio-stream.ts`,
`providers/types.ts`, `providers/voicevox/engine.ts`,
`providers/web-llm/index.ts`, `providers/web-rwkv/{format,index}.ts`,
`providers/web-speech-api/index.ts`, `providers/whisper-local/index.ts`
(all under `packages/stage-ui/src/stores/`). Test co-edits ride with their
source file in-lane (R-001). Consumers outside this set (e.g. the 62
`display-models.ts` prod importers) are **not** owned here — repoint verdicts
record them; coordinator sequences migration (§11.6 cluster rule).
Escrow/blob as W4-D1.

## Reconciliation / spawn notes

- W4-D1 ∥ W4-D2 both touch `gateway.rs` + `core.rs` + `wire.rs` (different
  regions). FLATTENED mode does not waive §11.6: coordinator must either
  serialize D1→D2 on those three files or split region ownership explicitly
  in the spawn brief. Proposed: D1 first (single stub verb, small), D2 after.
- W4-F1 ∥ W4-T1 disjoint (Dart vs TS). W4-D2 ∥ W4-F1 contract = wire verbs;
  wire-type changes are coordinator-routed shared surface.
- Counts: 4 lanes, 0 overlap on owned paths (modulo the D1/D2 serialization
  note), ≤5 concurrent editing lanes respected. Validators/aggregators are
  non-editing in all rows.
- **Coordinator decision (2026-12-09):** W4-D1 and W4-D2 are SERIALIZED D1→D2 on the shared files (`gateway.rs`, `core.rs`, `wire.rs`, `client.rs`) — D1 (single V-16 stub verb) dispatches and lands first; D2 spawns only after D1's commit. W4-F1 and W4-T1 may run concurrent with D1 (disjoint: Dart vs TS vs D1's regions, wire contract frozen from Phase-0 blob).

## Verification gate (all pass, this build)

1. V-16 stub confirmed by read: `gateway.rs:3669-3675` Err literal present,
   `implemented:false`, sole not-implemented of 74. ✓ (blob `fixtures.V16_*`)
2. `providers.*` handler lines read: `providers.list:933`, `providers.save:943`,
   `providers.delete:959`, `providers.models:2890` (all implemented; core impls
   `core.rs:704/720/778/916`); `speech.synthesize:3868` allowlist exactly 6
   (`gateway.rs:3874-3881`); `stt.transcribe:4016` (`core.rs:1097`);
   `display-model.resolve:1067` (`core.rs:1196`). ✓
3. Blob sha256 == sidecar: `df3ca033814c686db925332e796fef8f935bdb35c40105926bb74db4c0b3c4ce`. ✓
4. Rulings copy 27/27 valid JSON, ids R-001..R-026 exactly once (+R-010a),
   sha256 `a462e8618359…` byte-identical to wave3. ✓
5. Census: importer keys == targets 38/38; blob `git_sha` ==
   `e619d39b2ef8057ff48c1a672dac0f1afbef531c`. ✓
6. No repo edits outside `docs/autonomous-parity/wave4-evidence/` (`git status`:
   tracked clean; only that new untracked dir added by this builder). ✓
