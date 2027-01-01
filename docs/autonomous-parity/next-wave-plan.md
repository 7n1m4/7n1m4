# Next Wave Plan — 2027-01-01

## Context
- Previous wave: `500f262fd` — 6 vertical slices + review fixes complete
- Parity state: 5904 mapped / 10334 retained / 4430 pending (214 Integrations)
- All test suites green (anima-runtime all passing; anima-app 1482/72)

## Priority Workstreams

### 1. Integrations Parity Reconciliation (214 pending — 3 actionable)
**Finding (Wave 7):** 214 pending integrations, but almost none are reachable Rune work:
- **103 ACP/daemon rows** — retired/thin-client out-of-scope (daemon-gateway, ACP lifecycle/prompt/status, `crates/anima-daemon`, `crates/anima-acp`, `apps/flutter/test/*acp*`, `*mcp_config_screen*`).
- **~50 Flutter-only rows** — no Rune consumer exists (screen/widget TDD tests with no Rust counterpart).
- **58 other** — MCP config/registry tests tied to the retired daemon transport.
- **Actionable Rune-side pending: 3**
  - `crates/anima-core/src/tool_bridge.rs` (2): merge-with ledger row #8458 / #8455 (whitespace, empty containers, malformed braces, unterminated single-quote nickname assertion).
  - `crates/anima-llm/tests/int_071_tool_call_stream_assembly.rs` (1): manual JSON extraction bypasses production mapping — verify production yields the tool call.

**Approach:** Batches only touch these 3. Everything else is either retired out-of-scope or Flutter-only with no Rune consumer — do not count it as a gap.
- Do NOT batch-reconcile the ACP/MCP/Discord surface (out-of-scope retired architecture).
- Run `python3 -B scripts/check-rune-parity.py --audit` only to confirm the 3 remainder.

### 2. Settings Families Gap Closure — covered (Wave 7)
Both previously specified gaps are already covered in the ledger:
- `asleep_and_malformed_draft_values_never_render_into_the_setup_form` — exists as onboarding-legacy-b test #9 (status `changed`).
- `control_strip_defaults` — exists in `crates/anima-core/src/settings.rs` (status `existing`).

**Remaining absent counts** (261/198/85) are coverage-gap negatives, not missing tests named in the ledger. **Approach:** do not spend a wave re-closing them; treat as tracked-but-not-actionable unless a concrete assertion weakness is found.

### 3. Memory & Chat Parity
**Scope:** Short-term memory, event log, retrieval, journal, echo chips
**Target:** Close gaps in TC85-TC93 memory/chat rows
**Key items:**
- Memory event log serde round-trip (TC90 row 8159)
- Grounding budgets (TC85 row 8177)
- Short-term session scope matching (TC93 row 8357)
- Retrieval admission guards (TC89 row 12027, TC90 row 12031)
- Event log pruning (TC94 row 8371)

### 4. Stage & Rendering Parity
**Scope:** VRM, Live2D, MMD, Spine, captions, scenes
**Target:** Close TC88-TC94 rendering gaps
**Key items:**
- VRM material params (TC91 row 10549, TC93 row 10557)
- MMD companion priority (TC90 row 10183, TC92 row 10043)
- Live2D directory traversal rejection (TC90 row 9864, TC93 row 9858)
- Spine malformed options (TC91 row 10597, TC92 row 10596)
- Caption docking round-trip (settings-legacy-c row 17-18)

### 5. Provider & LLM Dispatch
**Scope:** Provider selection, streaming, tool calling, retired adapters
**Target:** Close TC85-TC92 provider gaps
**Key items:**
- Ollama keyless loopback (TC94 row 9068)
- Retired provider rejection (TC89 row 12040, TC90 row 12031)
- SSE stream chunking (TC85 row 8994, TC87 row 8995, TC90 row 8997)
- Provider error handling (TC88 row 8996)

## Execution Strategy

### Phase 1: Parallel Parity Batches (Weeks 1-2)
- Launch 10-case `anima-parallel-ledger-batch` for Integrations
- Launch 10-case batch for Settings families
- Use `anima-single-case-parity-reconciliation` end-to-end per case
- Coordinator-only verification and selective commits

### Phase 2: Vertical Feature Slices (Weeks 2-3)
- Memory retrieval engine hardening (lexical + embedding fallback)
- Story engine: mood/intimacy evaluation + per-character progress
- Stage VFX aura lifecycle (replacement, expiry, built-in seeding)
- Voice: dictation WAV transcription + Kokoro/Piper local synthesis

### Phase 3: Platform Hardening (Week 3)
- Wayland screen awareness opt-in flow (onboarding + runtime)
- Desktop launch-at-login registration
- Mobile viewport/insect handling at 2× text scale
- Live E2E smoke on disposable profile (manual verification)

## Acceptance Criteria (revised after Wave 7)
- [ ] **Wave 6 outcome**: zero ledger rows moved; int_115 fixture fix only (`5b674281b`).
- [ ] **Wave 7 outcome**: actionable integrations = 3 (tool_bridge ×2, int_071 ×1); settings gaps both covered. Pending counts unchanged: 5904 mapped / 10334 retained / 4430 pending.
- [ ] **Next wave target**: only the 3 actionable Rune-side integration rows (tool_bridge #8458/#8455, int_071). Every other pending integration is retired out-of-scope or Flutter-only with no Rune consumer.
- [ ] Test runs green this wave: anima-runtime tests pass; anima-app integrations `ui-test` 89 passed / 0 failed.
- [ ] No new flaky tests introduced
- [ ] Retrospective and parity loop log documented (done)

## Resource Allocation
- 2 `fast` workers: parity batch reconciliation (disjoint case sets)
- 1 `good` worker: vertical slice design + integration review
- Coordinator: verification, formatting, selective commits, retrospective

## Risks
- Flaky ACP integration tests (documented ×14 for session reap) — out-of-scope, ignore
- Stage phone background test flaky (×3)
- Flutter-only pending rows with no Rune consumer will keep the raw pending count high forever — track actionable count separately
- Disk space: monitor `/mnt/scratch` — current cleanup recovered 8GB but incremental rebuilds will grow `target/`
