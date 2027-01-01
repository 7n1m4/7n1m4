# Next Wave Plan — 2027-01-01

## Context
- Previous wave: `500f262fd` — 6 vertical slices + review fixes complete
- Parity state: 5904 mapped / 10334 retained / 4430 pending (214 Integrations)
- All test suites green (anima-runtime all passing; anima-app 1482/72)

## Priority Workstreams

### 1. Integrations Parity Reconciliation (214 pending)
**Scope:** ACP, MCP, Discord integrations
**Target:** Close the 214 Integrations pending gap
**Approach:** 
- Run `python3 -B scripts/check-rune-parity.py --audit` to get exact pending list
- Batch reconcile using `anima-single-case-parity-reconciliation` with `airi-acp-integration`, `airi-mcp-integration`, `airi-discord-integration`
- Target: 10-case parallel batches per `anima-parallel-ledger-batch`

**Key gaps from ledger:**
- ACP: session lifecycle, permission cards, close receipts, mode/config changes, prompt completion, stale handling
- MCP: registry browsing, tool invocation, authenticated test, connection testing
- Discord: token-free status, preferences persistence

### 2. Settings Families Gap Closure
**Scope:** settings-legacy, settings-legacy-c, settings-legacy-d, onboarding-legacy-b
**Target:** Reduce `absent` counts (261, 198, 85 respectively)
**Approach:**
- Strengthen theme equality/hash assertions (independent construction verification)
- Add search tool-selection test to settings-legacy-d
- Cover `asleep_and_malformed_draft_values_never_render_into_the_setup_form` (onboarding-legacy-b test #9)
- Verify control_strip_defaults coverage mapped to stage-legacy-d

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

## Acceptance Criteria (revised after Wave 6 / TC110)
- [ ] **Wave 6 actual outcome**: zero ledger rows moved; all four strengthened assertions already existed and passed; int_115 test fixture fix only (commit `5b674281b` after revert `8f64be378` of fix `aa55d7fa19`).
- [ ] **Next wave target**: ledger movement defined as "rows whose assertions are weaker than the checklist text" (not raw pending count). Pending counts unchanged: 5904 mapped / 10334 retained / 4430 pending.
- [ ] **Integrations baseline recomputed**: exclude retired daemon-gateway rows (`crates/anima-daemon/src/{core,gateway}.rs` — 21 rows) and ACP out-of-scope rows before any pending target.
- [ ] All test suites remain green
- [ ] No new flaky tests introduced
- [ ] Retrospective and parity loop log documented (done)

## Resource Allocation
- 2 `fast` workers: parity batch reconciliation (disjoint case sets)
- 1 `good` worker: vertical slice design + integration review
- Coordinator: verification, formatting, selective commits, retrospective

## Risks
- Flaky ACP integration tests (documented ×14 for session reap)
- Stage phone background test flaky (×3)
- Disk space: monitor `/mnt/scratch` — current cleanup recovered 8GB but incremental rebuilds will grow `target/`
