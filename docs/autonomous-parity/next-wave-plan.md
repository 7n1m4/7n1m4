# Next Wave Plan — 2027-01-01

## Context
- Previous wave: `8756b4004` / `b6ee4fa01` — 3 pending rows strengthened + flake fix
- Parity state: 5904 mapped / 10334 retained / **4430 pending** (177 actionable Rune-side)
- All test suites green (anima-runtime, anima-core, anima-llm, anima-speech, anima-app integrations 89/89)

## Priority Workstreams (by cluster size)

### 1. anima-speech Config/Synth/Error Cluster (22 rows)
Files: `crates/anima-speech/src/config.rs` (9), `synth.rs` (7), `error.rs` (6)
Target: Reconcile config/synthesis/error pending rows

### 2. anima-llm Lib/Int_070/Int_071 Cluster (~19 rows)
Files: `crates/anima-llm/src/lib.rs` (8), plus int_070/int_071 tests
Target: Reconcile LLM dispatch pending rows

### 3. anima-speech Nem Tests (28 rows)
Files: `int_075_wav_pcm_resample_pipeline.rs` (7), `nem_114_types.rs` (6), `nem_188_client_voicevox.rs` (6), `nem_185_kokoro_vocab.rs` (5), `nem_133_kokoro.rs` (5)
Target: Reconcile speech client/test pending rows

### 4. anima-core JR50/Chat/Memory/Providers (~15 rows)
Files: `jr50_compaction_edge.rs` (6), chat/dating_sim/memory/providers/tool_bridge/single_instance/util
Target: Reconcile core pending rows

### 5. anima-store (3 rows)
Files: `crates/anima-store` pending rows

## Execution Strategy
- Launch per-cluster reconciliation workers
- Each worker: read the pending rows for their file(s), map to existing tests or identify gaps, strengthen/merge as appropriate
- Target: reduce 4430 → ≤ 4200 pending (move ~200+ rows)

## Acceptance Criteria
- [ ] All test suites remain green
- [ ] No new flaky tests introduced
- [ ] Pending counts reduced by cluster
- [ ] Retrospective and parity loop log documented

## Resource Allocation
- 2 `fast` workers for cluster reconciliation
- 1 `good` worker for design/integration review
- Coordinator: verification, formatting, selective commits, retrospective

## Risks
- Flaky integrations test (documented, passes on rerun)
- Speech test cluster is large (~50 rows total) — may need multiple waves
