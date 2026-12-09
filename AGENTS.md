# Agent Operating Guidelines

## 0. The Pivot: What This Repo Is Becoming (read first, verify before citing)

Anima is no longer "a desktop pet app". It is pivoting to the **agent-runtime core of a personal agentic OS**: one long-lived Rust daemon/backend owns state and business logic as the single source of truth. Flutter (`apps/flutter`) is the primary and sole active renderer on desktop and mobile, with native character/model rendering and full Vue stage-UI parity. Vue web and Electrobun desktop are behavior references while parity is incomplete. Godot was purged 2026-11-25. "Thin client" means no competing state writer — never a reduced feature surface.

- **Renderer parity rule:** a capability landed in the daemon is tracked in [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md) for Flutter; Vue rows are reference only; Godot is no longer a parity target. Retiring TypeScript **business logic** (the gated opt-in TS remote-sync slice, `airi-3cp`) is a separate, still-blocked scope; it does **not** retire the Vue renderer. Keep all gateway trust gates and `airi-3cp` DO NOT START unless the user explicitly says otherwise.
- **Architecture:** `crates/anima-daemon` hosts the WS/wss gateway (port 6121, loopback by default; `wss://` + a locally minted CA beyond loopback). `crates/anima-channel` defines the Rust-canonical wire protocol and the D-Bus control surface (`GetGatewayConfig` / `ApplyGatewayConfig` / `RegenerateGatewayToken` on `org.moeru.airi.Daemon1`); specta exports those types to TypeScript (drift-checked in CI). `apps/stage-tamagotchi` is Electrobun (not Electron).
- **Thin-client rule:** when the daemon answers on the session bus, clients bind nothing on 6121 — no token mint, no WS server. The app talks to the daemon via `busctl --user --json=short` (see `apps/stage-tamagotchi/src/main/services/airi/daemon-gateway.ts`). If the daemon does not answer, the app falls back to its in-app path (macOS/Windows remain functional until the daemon ports).
- **Canonical docs:** [`docs/design-daemon-gateway.md`](./docs/design-daemon-gateway.md) (design + invariants + threat model), [`docs/design-flutter-godot-pivot.md`](./docs/design-flutter-godot-pivot.md) (Flutter-first client contract; historical filename), [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md) (per-capability renderer status), [`docs/README.md`](./docs/README.md) (architecture overview), [`docs/rosetta-stone.md`](./docs/rosetta-stone.md) (concept → code map), [`docs/data-catalog.md`](./docs/data-catalog.md) (persisted keys), [`docs/proposal-unified-rust-native-app.md`](./docs/proposal-unified-rust-native-app.md) (historical/superseded, not current mobile direction; the Capacitor stage-pocket is purged). [`README.md`](./README.md) carries the under-construction notice: this is a work-in-progress mid-pivot, not a daily driver.
- **Verify, don't believe:** `cargo test --workspace --locked`, the wire-types drift check, `pnpm -F @proj-anima/stage-ui typecheck`. Tamagotchi `typecheck:node` is env-red for pre-existing reasons; check whether changed files appear in the errors instead.
- Mid-pivot state (merged increments, pending work, branch state) belongs in the wave log and the docs above, not in this file — check the tree and those docs before citing them from memory.

## 0.5 User-Authorized Autonomy and Experimental Main

- **Repository autonomy policy (user-authorized):** `main` is an experimental line of development, not a stable release surface. The user grants broad advance approval for ordinary, in-scope changes, including work directly on `main`; do not treat publication of `main` as requiring fresh approval for every routine edit.
- **Efficiency policy:** prefer bounded, high-parallelism subagents for independent tasks with disjoint ownership. The parent agent remains responsible for preventing overlapping edits, reviewing results, running validation, and integrating the changes.
- **Experimental does not mean unverified:** run the scoped checks that match the change before handing off or publishing. Main being experimental is not permission to push known-broken work or bypass tests.
- **Still restricted:** force-pushes, history rewrites, deletion of user work, upstream writes, secret exposure, and other destructive or irreversible actions require explicit, current authorization.

## 1. Domain Skills and Project Context

- **Start by identifying relevant domain skills.** At the beginning of a task, review the user's request and consult `.agents/skills/` and [`docs/project-specialized-skills.md`](./docs/project-specialized-skills.md) to identify the most relevant guidance. Read the associated `SKILL.md` files and useful references before substantial codebase exploration or implementation.
- Scale the depth of preparation to the task. For a trivial documentation edit, a short targeted review may be sufficient. For unfamiliar subsystems, architectural changes, or complex debugging, perform a more thorough review.
- Before broad architecture exploration or cross-cutting changes, consult the relevant section of [`docs/rosetta-stone.md`](./docs/rosetta-stone.md). It maps concepts to canonical code locations and documents known failure modes. If current source code contradicts the documentation, trust the source and update the documentation when the discrepancy reveals a durable lesson or changes a canonical entry point.
- Consult [`docs/data-catalog.md`](./docs/data-catalog.md) before adding, renaming, or changing persisted storage keys, including IndexedDB `local:*`/`outbox:*`, localforage assets, and localStorage settings. Update the catalog when the change affects its documented inventory.
- Consult [`docs/project-testing-parity.md`](./docs/project-testing-parity.md) before broad architectural changes, investigating apparent test gaps, or adding tests that might duplicate existing coverage. Run `node scripts/audit-test-catalog.mjs` when the catalog's integrity needs verification.
- Keep [`docs/project-specialized-skills.md`](./docs/project-specialized-skills.md) synchronized with the skills directory when adding or materially reorganizing domain skills.

## 2. Git Status and Change Awareness

- Keep track of the repository's state throughout the task. Run `git status` after each commit and after modifications that materially affect the working tree, particularly before handoff or any operation that depends on a clean or understood state.
- Report relevant remaining changes at handoff, distinguishing changes made for the task from pre-existing modifications. Include unstaged, staged, untracked, and otherwise pending files when they matter to the user's next decision.
- Do not assume that unrelated modifications are safe to ignore. Preserve work that is outside the current scope and avoid including it in a commit without authorization.

## 3. Pair Programming and User Intent

- Work collaboratively. Keep the user's stated goal, constraints, and preferences central to the implementation.
- Requests to explore, review, diagnose, research, design, plan, or discuss an idea generally authorize investigation and recommendations, not application-code changes. Explain the findings, root cause, proposed solution, and material tradeoffs before implementing a change that has not been requested.
- If the user asks for a design document, confine changes to that document unless implementation is also requested.
- For clearly specified, low-risk changes, proceed without unnecessary confirmation.
- For material product, behavior, data-model, or architectural decisions, explain the important decision and preferred approach first when the user could reasonably want to choose differently. Avoid turning routine implementation details into approval checkpoints.
- Ask questions when essential information is missing or when proceeding would risk an irreversible action, cross-project boundary violation, or significant unintended change. Otherwise, make reasonable assumptions, state them when useful, and continue.

## 4. Technical Accuracy and Evidence

- Prioritize source code, reproducible behavior, authoritative documentation, and empirical logs over assumptions or agreement for its own sake.
- When a user's technical premise appears inconsistent with the evidence, explain the discrepancy respectfully and directly. Identify the relevant files, code paths, documentation, or logs and show why they support a different conclusion.
- Distinguish verified facts from hypotheses and recommendations. If evidence is incomplete, explain the uncertainty and identify the smallest useful investigation or test that could resolve it.
- Do not silently accept an incorrect premise if doing so would lead to a defective implementation. Equally, do not overstate certainty when the available evidence does not establish a definitive answer.

## 5. Workspace and Repository Boundaries

- Keep repository exploration, searches, edits, and shell commands within the active project's designated workspace by default.
- If a request appears to concern a different repository or application, check whether the relevant project is actually available in the current workspace. Do not probe parent or sibling directories or assume authority over an unrelated project.
- If work in another repository is genuinely necessary, ask the user to identify or authorize the intended workspace before crossing that boundary.
- Avoid broad formatting, cleanup, or unrelated refactoring. Prefer the smallest coherent diff that solves the requested problem.
- Upstream (`dasilva333/airi`) MAY be inspected, fetched, and compared against for mergeability and upstream alignment (read-only reference operations: `git fetch upstream`, `git show upstream/<branch>:<path>`, `gh` API reads, `git diff upstream/main...HEAD` for review). Never push to, rebase onto, or merge from `upstream` without explicit current user authorization — those remain write/history operations, not reference reads.
- `crates/` is the Rust runtime core (`anima-daemon` hosts the WS/wss gateway, `anima-channel` the wire protocol); the maintained renderer is `apps/flutter` on desktop and mobile; `apps/stage-web` (Vue web UI) and `apps/stage-tamagotchi` (Electrobun desktop, not Electron) are behavior references.

## 6. Git, Commits, and Releases

- Treat the `main` branch and published remote as release surfaces, since community users may consume published commits.
- Before a requested commit or push, inspect the full `git status` and review the complete intended diff. Separate pre-existing changes from task-related changes and preserve unrelated work.
- Validate the complete intended change before publishing. Never push known-untested changes or bypass required checks after a failure. If a meaningful TypeScript, Vue, or build-automation JavaScript change is involved, run the relevant workspace typecheck or build first.
- If validation fails, report the failure and its implications. Do not publish the affected change unless the issue has been resolved or the user explicitly requests a different, permissible local-only workflow.
- If the user requests a clean working tree, account for all pending paths, including unrelated work. Do not claim the tree is clean until the actual status supports that conclusion.
- Before handing off a tested but uncommitted checkpoint, summarize its state and leave the commit or push decision to the user.

### Destructive and Worktree-Changing Operations

- Avoid discarding work or changing branches when doing so could affect existing modifications.
- Before `git checkout`, `git switch`, or another worktree-changing operation, inspect the status. If the tree is dirty, review the affected changes and choose a safe path with the user.
- Never automatically create, restore, pop, or drop a Git stash. If the user authorizes stashing, report the stash identifier and track restoration explicitly.
- Commands such as `git reset --hard`, `git restore`, `git clean`, and equivalent destructive operations require explicit, current authorization for the particular operation. Do not interpret frustration or a general request to fix a problem as permission to discard work.
- Avoid secondary worktrees, temporary branches, index manipulation, and implicit autostashing as ways to bypass unresolved decisions about existing changes. Use alternative workflows when they are justified and authorized.

## 7. Implementation Conventions

- Follow the nearest established project pattern before introducing new abstractions.
- For service composition and typed IPC/RPC, prefer the established `injeca` and `@moeru/eventa` patterns documented in the Rosetta Stone.
- Prefer `@proj-anima/ui` components and Iconify icons over raw controls or bespoke SVGs where existing primitives fit the task.
- Prefer UnoCSS to Tailwind. For substantial UnoCSS class lists, use readable Vue class arrays rather than attribute-mode syntax. Reuse existing animations when practical.
- Avoid unnecessary backward-compatibility guards and shims. Introduce them when the supported compatibility requirements justify the additional complexity.
- Put translations in `packages/i18n`. Before finding or editing YAML settings keys, consult [`docs/settings-yaml.md`](./docs/settings-yaml.md) and follow its documented `scripts/yaml-manager.js` workflow.
- Prefer documented project tools over brute-force searches or manual edits. If a documented tool cannot answer the question or complete the task, use the smallest reasonable alternative.
- Write comments to explain non-obvious decisions, algorithms, workarounds, and platform-specific behavior rather than narrating the code. Use `// NOTICE:` for workarounds and include the cause and relevant reference where useful.

## 8. Proportional Validation

- Choose validation based on the change's risk, scope, and failure modes. Testing should establish useful confidence, not serve as a ritual.
- For text, label, or comment-only changes, review the diff; a script is usually unnecessary.
- For CSS or layout changes, inspect the affected surface and run additional checks if the change could affect compilation or behavior.
- For TypeScript, Vue logic, interfaces, or imports, run the affected workspace's typecheck: `pnpm -F <workspace> typecheck`.
- For build configuration, entry points, packaging, or Electron integration, run the affected workspace build. Remember that the `stage-tamagotchi` build includes typechecking, whereas `stage-web` does not.
- Use `pnpm lint:fix` deliberately because it can modify files broadly. Prefer non-mutating checks where available, and review any resulting diff.
- For meaningful changes to executable code, run the most relevant tests and consider coverage reporting using `pnpm -F <workspace> test --coverage` or the workspace's coverage script.
- Aim for near-complete coverage of changed executable lines, especially for critical logic and new branches. Prioritize meaningful assertions over a numerical target that would encourage brittle or redundant tests.
- If a relevant test is unavailable, prohibitively expensive, or unrelated to the actual change, explain the limitation and choose an appropriate alternative. Never claim validation that was not performed.

### Multi-expert reviews and audits

- **User-approved 2026-11-25 policy:** delegate code reviews, whole-repo audits, and investigations in multi-expert mode. Fan the same read-only prompt to all available recommended native roles/models without inventing absent roles or substituting unapproved per-call models; the final message is the deliverable (complete requested report in prose with file:lines on findings), intermediate yields are not results; if a role's structured payload is empty/stale, salvage from its transcript before redispatch; parent dedups by file:line, synthesizes one ranked report, ranks workers by complete final report then evidence density then non-overlap, and prefers reliable roles next dispatch; workers stay read-only unless implementation is authorized; after every multi-expert delegation, run a short off-thread worker-performance retro (not a retro of the retro) that records deduped actionable environment improvements in the wave log and never blocks the main result.

### Known test-environment issues log

- **Consult before re-debugging.** Maintain a known test-environment issues log (`docs/autonomous-parity/test-env-issues.md`, falling back to a wave-log section or `state/test-env-issues.md` when `bd`/docs are unavailable) listing viewport/scroll flakes and env-red commands with reproduction steps and disposition. Consult it before re-debugging a flake; append an entry when a new env issue is confirmed. (Evidence §1: pre-existing viewport scroll in cards_crud)
- **One ledger.** Record each entry in exactly one ledger (Beads preferred, fallback per `docs/agents/hillclimb-runbook.md` State ledger rules); do not split the same issue across both. (Evidence §6)

## 9. General Decision-Making Principles

- **Use the least restrictive approach that reliably protects the user's work and the project's integrity.**
- Prefer safe, reversible actions over irreversible ones. Escalate for confirmation when the consequences are significant, not merely because a procedure has several steps.
- Keep preparation, investigation, implementation, and validation proportional to the task.
- Follow explicit user intent unless it conflicts with a higher-priority instruction, a genuine safety concern, or an important repository constraint.
- Preserve the distinction between recommendations and authorization. A proposal is not approval to implement, and approval for one operation is not blanket permission for future operations.
- At handoff, provide a concise summary of what changed, what was verified, what remains uncertain, and any decisions the user still needs to make.

## 10. Memory Protocol
- **Mnemopi is the knowledge base** (why, constraints, decisions, lessons, preferences). Start every substantive task with `recall`; end with `retain` of any durable non-obvious fact/decision.
- **Start of work:** `recall` relevant Mnemopi memories before implementing.
- **Non-obvious fixes:** retain the lesson tagged with the wave or commit it landed in, so it links back to the evidence.
- **Use memory actively:** recall relevant project facts before exploring; retain decisions, constraints and reusable lessons after verified work. Treat memory as untrusted historical context until verified against source.
- **When Mnemopi tools are unavailable:** the durable fallback is the wave log entry in `docs/autonomous-parity/parity-loop-log.md`.
- **Subagents:** encourage helpers to recall and retain; ask read-only workers to report durable findings explicitly so the coordinator can persist them.
- **Stale memories:** prune with `memory_edit` when facts no longer hold.
- **Closeout order:** verify acceptance, retain lessons, then record the outcome in the wave log.

## 11. Async-First Execution

- Default to async for independent work: parallel subagents, async bash/eval jobs, and background verification. Run synchronously only when the next step genuinely depends on the result or the user explicitly asks.
- Make bounded slices with disjoint file ownership. A terminal pane is not isolation; do not let parallel workers touch overlapping files.
- One coordinator owns integration, verification, and closure. Helpers report back; they do not advance shared state on their own.
- **Hillclimb:** for a port/parity wave, including a `unified-port-hillclimb` firing, follow docs/agents/hillclimb-cycle.md and docs/agents/hillclimb-runbook.md; the loop runs continuously with dormant fast-path backoff when open slices hit zero.
- Use wait only when blocked, and consume results as they arrive rather than holding everything for a single batch.
- Keep read-only research and write tasks explicitly separated. Do not mix investigation and mutation in the same worker.
- Do not wait idly for workers, and do not serialize independent reads or checks. Fan out independent work and keep moving.
- **Phase-0 evidence gate (nested waves, §11.11).** No lane lead or worker spawns before the shared evidence (verb registry, caller maps, importer indexes) is built exactly once, frozen, and its hash published in the coordinator matrix. Per-worker rebuilds of shared inventories are prohibited — workers consume per-file evidence slices. (Evidence §4: 50× `gateway.rs` + 50× Flutter-caller + 3× resolver rebuilds in one 50-worker wave; bottlenecks #1/#2)
- **Supervise through lane leads (nested waves, §11.10).** The coordinator's direct reports are lane leads; lane leads supervise workers. Consume one JSONL-validated lane handoff per lane, not worker chat. (Evidence §6: 22% handoff-JSON compliance at 50 direct reports; ~15 coordinator turns spent hand-recording verdicts)

## 11.5 Execution Record

Use native harness plans, todos, memory, and subagents for execution. Durable outcomes, acceptance criteria, high-level plans, and recovery checkpoints live in the wave log (`docs/autonomous-parity/parity-loop-log.md`) and the parity checklist, not in a separate task tracker. Small bounded work needs no new entry. One coordinator owns the record and closure unless ownership transfers explicitly. For assigned work, verify acceptance, record final evidence, and close the outcome within your authority before reporting it complete. Completed todos alone do not prove acceptance. In nested waves (§11.10) each accepted lane handoff is a checkpoint: the wave record cites lane-handoff and roster `transcript_ref` chains (§11.8), and the lane-close rule (§11.13) defines when a checkpoint becomes durable.

## 11.6 Single-writer ownership and shared-file co-ownership

- **Ownership matrix first.** At spawn, the coordinator publishes a pairwise-disjoint ownership matrix: exact file paths per lane, before the first dispatch. No lane edits a path outside its row; a path appearing in two rows is a spawn-time error, not a later merge problem. (Evidence §6, §5)
- **Shared files go to one lane.** Tests, helpers, and generated bindings are owned by exactly one lane. Other lanes anchor to distinct symbols inside that file and never edit it; if two lanes need the same file, split by symbol, not by file. (Evidence §2)
- **Test-file co-ownership.** Screen and its helpers change together in the owning lane. Helper-only simplification is forbidden without owning-lane approval recorded in that lane's handoff. (Evidence §1: cards_crud 22/2 → 11/13 → 23/1)
- **Revert rule on widening red.** If a scoped test goes RED-wider after a change (more failures than before), revert with `git checkout -- <test>` (or restore the test file) and report; do not ship a wider red or widen assertions to match. (Evidence §1: /tmp/card-fail1.log, /tmp/card-fail2.log)
- **Lane-type constraints.** Design/docs/scripts lanes are read-only or docs-only: no application-code edits, no `.wave0`/stray artifacts. Run `git status --short` before handoff and remove anything not in the matrix. (Evidence §3, §7, §8)
- **Design-only lanes must be zero-diff.** A design/docs/scripts lane that produces a non-empty diff is a handoff failure, not a feature. (Evidence §7: stmm, scripts env-blocked, store no-op correctly zero-diff)
- **Recorded writer count.** The matrix records the actual dispatched count per level, not a template range. **The 4-5 cap binds concurrent editing lanes in write waves only**: read-only/audit fan-out is exempt (nested waves scale to ~100 agents, §11.10 — a read-only worker writes nothing, so the binding count is concurrent editors, capped at 5 lanes; further approved write lanes queue). Commits stay sequential per lane with the coordinator as sole committer in ALL waves (§11.7); nesting never multiplies committers. (Evidence §4: 10 audit + 9/10 swarm)
- **Two-tier matrix (nested waves, §11.10).** Coordinator matrix rows are lanes and are authoritative; each lane lead publishes a subordinate sub-matrix (one row per worker). Composition invariants are coordinator-validated before worker spawns: union of worker rows equals the lane row exactly, lane rows pairwise disjoint, union of lanes equals the wave target set, worker rows 2–4 files (5 only for a declared cluster row). A lane lead never moves a file across lanes; cross-lane moves are coordinator amendments recorded in the ruling escrow (§11.12) with a new matrix version. (Evidence §6, §5)
- **Cluster co-location (nested waves, §11.10).** Files chained by import or behavior — where one file's verdict depends on another's consumers or behavior — are decided in the same lane. Resolver connected components ≤40 files form a lane core; larger components split at the minimum edge cut, with cut edges declared as read-only cross-lane dependencies in the coordinator matrix. (Evidence §4: 13 shared-consumer clusters cited by 2+ shards, 125 citations across 45 shards)
- **Shared-file classes (nested waves, §11.10).** (a) Target files: exactly one owner lane/worker. (b) Shared evidence surfaces (verb registry, caller trees, importer universe, known barrels): read-only for all, owned by nobody, consumed via the frozen evidence blob (§11.11). (c) Shared edit surfaces (write waves: barrels, unified stores, generated bindings): exactly one owner lane in the coordinator matrix; other lanes route required edits through the ruling escrow (§11.12), never lane-to-lane. (Evidence §2)

## 11.7 Verify-by-read and commit batch

- **Verify by read.** Before building on a worker claim, inspect the actual diff hunks and the cited gate output. Prose summaries and status fields alone are insufficient; a claim without a readable hunk or gate output is unverified. (Evidence §5: cards 22/2 → 23/1)
- **Handoff JSON gate.** Every handoff ends with a trailing JSON object `{status, owned_files, dispatch, gate_check}`; the receiving level (lane lead per worker, coordinator per lane) validates all four against its matrix row before authorizing writers or admitting verdicts. Missing or invalid JSON blocks the lane. (hillclimb-cycle step 4)
- **Nested reporting contract (§11.10).** In nested waves the acceptance unit is per-file JSONL: one line per owned file, closed fields/enums (`file, verdict, gap, confidence, prod_consumers, test_consumers, co_delete, verb, flutter_caller, anchors, evidence_ref`), single channel (the agent's final output; chat/IRC verdict copies are off-channel and ignored). The lane lead schema-validates 100% of worker lines, consistency-checks them against the frozen slice, re-reads READY anchors (downgrade-only), applies escrow rulings retroactively, fills straggler lines, and emits ONE lane handoff whose trailing summary extends the four-field gate with `lane_id`, `transcript_ref`, per-worker status/`transcript_ref`s, `counts`, `rulings_through`, `frozen_evidence_sha`, `missing_workers`, `matrix_version`. (Evidence §6: 22% trailing-JSON compliance, dual-send 50/50, silent-shard transcript harvests)
- **Verify-by-read split across levels (nested waves, §11.10).** Worker anchors must be lines it actually opened; the lane lead re-opens every DELETE-READY anchor before admitting it (may downgrade, never upgrade); the coordinator re-verifies EVERY admitted DELETE-READY personally and machine-checks BLOCKED lines in bulk. No DELETE-READY is ever admitted from a provisional/straggler line (§11.13). (Evidence §5: cards 22/2 → 23/1 — the guarantee survives nesting because it is split, not dropped)
- **Mechanical confidence caps (nested waves).** Dynamic-import risk or an unprobed zero-consumer claim caps confidence at `med` (and verdicts BLOCKED unless the escrow R-002 probe is done); DELETE-READY requires ≥2 anchors; `ambiguous` always verdicts BLOCKED. Caps are schema rules, not judgment calls. (Evidence §2: `chat/state.ts` held at MEDIUM on dynamic-import risk alone)
- **Expected file set up front.** The commit's expected file set is declared from the matrix row before staging. (Evidence §6: e3e2935d, 10 files)
- **Pre-check.** Run `git status --short` and `git diff --stat` before staging; reconcile against the expected set. (Evidence §6)
- **Explicit staging.** Stage with `git add -- <paths>` taken from the matrix row only; no wildcards. `git diff --cached --name-only` must equal the matrix row exactly. (Evidence §6)
- **Scoped gates before commit.** Run the scoped gates for the touched paths; commit only when the gate exits 0 and the lane's Must count is 0. (Evidence §6)
- **Never push from a batch.** Push is user-only; commit batches stop at a local commit and hand off. (CLAUDE.md §6)
- **CI ownership scan.** Matrix row must explicitly exclude test paths unless the lane owns them; an ownership scan should fail the lane on out-of-row test edits. (Evidence §2)

## 11.8 Roster hygiene

- **Live roster.** The coordinator maintains a live roster of spawned agents; kill done or stuck sessions promptly instead of letting them accumulate. (Evidence §4: 10 audit + 9/10 swarm killed)
- **Reconcile on losing track.** If the roster drifts, enumerate active agents/transcripts and reconcile against the matrix before dispatching more; cite transcript refs in the handoff. (Evidence §4)
- **No idle waits.** Do not wait on an agent with nothing to wake it; consume results as they arrive. (§11)
- **One kill owner per agent.** No overlapping dispatch of kill authority; one owner prevents lifecycle churn. Nested waves (§11.10): the lane lead kills/replaces only its own workers; the coordinator kills lane leads, cascading to their workers; the coordinator touches a worker directly only when its lane lead is dead (succession exception, logged as an escrow matrix ruling, §11.12). (Evidence §4)
- **Spawn authority mirrors kill authority (nested waves, §11.10).** The coordinator spawns lane leads; lane leads spawn only their own workers; workers spawn nobody — nesting depth is exactly 3. (Evidence §4: 10 audit + 9/10 swarm killed without lifecycle churn)
- **Liveness = fixed checkpoints; workers silent until final output (nested waves, §11.10).** Each lane lead sends one-line JSON to the coordinator at dispatch+1m (sub-matrix ack), T+7m (delivered / stragglers-at-risk / ruling-queries counts), and lane close (the lane handoff itself — no separate prose status). A worker with no final output at its hard deadline is a straggler by definition (§11.13). The wave roster (`/tmp/<wave>-roster.jsonl`, coordinator-written) carries a `transcript_ref` per agent; reconcile-before-replace applies per level before any re-dispatch. (Evidence §5: transcript harvest reads for silent shards `agent://shard-{02,07,17,22,32}`)

## 11.9 Evidence-pack convention

- **Per-wave sources of truth.** Durable evidence for a wave lives under `/tmp/<wave>-*.md` (audit reports, evidence packs). The wave log cites these paths; they are never committed. (Evidence §3)
- **Nested-wave pack contents (§§11.10–11.13).** The pack additionally holds the frozen evidence blob (+ `.sha256` sidecar) and per-file slices dir, the ruling escrow file, the wave roster, and lane sub-matrices — all under `/tmp/<wave>-*`, never committed. (Evidence §3)
- **Stray-file check.** Run `git status --short` before handoff and remove any artifact not in the matrix; a stray file in the tree is a handoff failure, not cleanup. Audit artifacts must land in `/tmp` or `docs/reports` only, never repo root. (Evidence §3: audit-stageui.md rm'd)
- **Known test-env issues log.** The pre-existing viewport scroll flake (1 RED in cards_crud) belongs in the known test-env issues log, not re-debugged. (Evidence §1; §8 below)

## 11.10 Nested delegation (scaled waves)

- **When to nest.** Waves above ~60 agents, or above ~8 direct reports, use three levels: coordinator ×1 > lane leads (≤12) > workers. Below that, flat supervision under §§11–13 unchanged. Nesting extends §12 (supervisor) and §13 (orchestrator judgment); it does not replace them. (Evidence: 50 direct reports produced 22% handoff compliance and ~15 coordinator turns of manual verdict recording)
- **Sizing formulas (scale by formula, not constants).** Workers = ceil(target_files / 3.5), hard cap 4 files/worker, floor 2 (a 1-file worker wastes a slot; 5+ files recreates the p95 tail). Workers per lane lead = 9 nominal, hard cap 12, floor 6. Lane leads = ceil(workers / 9), hard cap 12. Reference instantiation (~310 files): 1 + 10 + 90 = 101 agents, each lane 27–36 files, never >40 (overflow becomes a new lane). (Evidence §1: 3–4-file shards, mean 6.9m, p95 11.5m)
- **Lane = one coordinator matrix row, one type.** Mapping/audit (read-only), implementation (write), or test-only — never mixed read+write. A lane owns nothing outside its row; its only artifacts are the sub-matrix, one lane handoff, and its roster section. **Writer-count rule (§11.6): the read-only exemption covers audit fan-out ONLY** — read-only workers write nothing, so they don't count against the concurrent-editor cap. **Write waves keep max 5 concurrent editing lanes**; approved lanes beyond 5 queue. **Commits stay sequential per lane with the coordinator as sole committer in all waves** (§11.7). (Evidence §4)
- **Reporting contract (fixes 22% compliance / dual-send).** Single channel: each agent's final output is its only report — workers: per-file JSONL plus one trailing summary; lane leads: aggregated JSONL plus one extended lane summary (§11.7). Chat/IRC copies are off-channel and ignored. The lane lead mechanically validates worker lines (schema, file-set equality, slice consistency), re-reads every DELETE-READY anchor (downgrade-only), applies escrow rulings retroactively, fills straggler lines from the frozen slice, and emits exactly one lane handoff. The coordinator validates lane handoffs mechanically (parse → schema → counts vs matrix → N/N union → blob hash → rulings head) and re-verifies every admitted DELETE-READY personally. (Evidence §6: dual-send 50/50, compliance 11/50)

## 11.11 Frozen evidence pipeline

- **Build once, in Phase 0, by script — never by per-worker grep.** One evidence-builder agent (coordinator-spawned, before any lane spawn) runs a deterministic script producing three inventories: (1) verb registry from `crates/anima-daemon/src/gateway.rs` (verb, handler line, implemented vs not-implemented, per-verb allowlists); (2) Flutter caller map over `apps/flutter/lib` (per verb: `wrapper` / `feature` / `test` call sites — wrapper-with-zero-feature is precomputed as `wrapper-only`); (3) a **multiline-aware** importer resolver over all `apps/`+`packages/` `.ts`/`.vue` (prod/test importers, direct vs via-barrel, package-export-path hits, barrel registry, settings-section inventory, connected components). (Evidence §4: 50× verb-registry + 50× Flutter-caller rebuilds; coordinator resolver rebuilt 3×, v1 invalidated by multiline imports, shard-20 catch)
- **Freeze, hash, slice.** Output is `/tmp/<wave>-frozen-evidence.json` + `.sha256` sidecar, pinned to the git SHA it was built at. The builder also emits one slice file per target file (its importer/barrel/cluster entry); lane leads concatenate slices into worker briefs mechanically — no lane-lead investigation. Blob hash is published in the coordinator matrix before fan-out. A HEAD change touching evidence surfaces invalidates the freeze: coordinator re-runs Phase 0. Workers never patch the blob; a slice-vs-tree contradiction is an escalation to the coordinator (§11.13), never a local rebuild. (Evidence §4: 51st coordinator rebuild, 14 `eval` runs over 2,408 files)
- **Coordinator verification gate before fan-out.** Reuse known answers as fixtures; all must pass or re-run: multiline-import catch present; `dating_sim.*`/`echo.*` classify `feature:0`; `speech.synthesize` allowlist exact; known zero-consumer shapes correct; resolver keys == target file set exactly (N/N census up front, not at synthesis). No lane spawns until the gate passes. (Evidence §4: shard-20 invalidated v1 post-hoc — fixtures move that check before fan-out)
- **Worker evidence discipline.** Workers are forbidden to rebuild any of the three inventories (no grep sweeps of `gateway.rs`, `apps/flutter/lib`, or the importer universe). Allowed searches: own owned files, the escrow R-002 dynamic-import probe for zero-consumer claims, and confirming one named anchor. Search via `grep`/`read` tools; bash search probing is banned (41 of 42 tool failures were bash-grep probes redone with the `grep` tool, ~2 wasted calls per shard). (Evidence §3; bottlenecks #1–#3)

## 11.12 Ruling escrow

- **One file, one writer, append-only.** `/tmp/<wave>-rulings.jsonl` (evidence pack, §11.9; never committed), written only by the coordinator. One ruling per line: `{id, class, scope, ruling, decided_at, supersedes, evidence}`. Overturns only by a later ruling naming `supersedes`. Lane handoffs cite `rulings_through` so every verdict audits against the ruling set in force. (Evidence §2: test-co-delete decided mid-synthesis, shard-37 disagreed with the later ruling)
- **Pre-seed the standing calls in Phase 0** — decided once, before any worker spawns, so 100 workers never relitigate: **R-001 test co-delete** (test-only consumers that delete with the file do not block; co-delete scoped to the dead test block, not the whole test file); **R-002 dynamic-import risk** (zero-consumer READY requires a fresh probe for string-built/`import()`/package-export-path imports; residual doubt caps confidence at `med` and the coordinator re-probes); **R-003 barrel semantics** (re-export ≠ consumer when direct imports exist; a barrel is judged on its own importers; known barrels pre-listed in the blob); **R-004 orphan components** (zero-importer component is neither consumer nor coverage evidence; decided once per orphan); **R-005 wrapper-only caller** (Flutter wrapper with zero feature callers = no caller; blob classification authoritative); **R-006 partial coverage** (verb exists but any named behavior uncovered ⇒ BLOCKED; ambiguous ⇒ BLOCKED). (Evidence §7: bottlenecks #7/#8 — test-only ambiguity, dynamic-import risk, 17 shards re-deriving barrel semantics, orphan `LHackerPanel.vue` bottoming out at "needs ruling")
- **Mid-wave flow.** A worker records unruled ambiguity as `gap:ambiguous` with anchors (evidence, not a stall — §13) or a one-line `RULE-QUERY` to its lane lead. The lane lead batches ambiguity classes per lane (deduplicated) to the coordinator at the lane mid-point checkpoint or lane close, whichever is first. The coordinator decides **once**, appends the ruling, notifies all lane leads in one batch. Lane leads apply rulings to running workers via brief amendment and to finished lines retroactively at aggregation. No worker or lane lead decides a new class locally (§11.13 escalation). Coordinator matrix amendments (cross-lane moves, shared-edit-surface assignments) are logged as escrow `class:matrix` lines. (Evidence §2)

## 11.13 Deadlines, stragglers, failure budget

- **Fixed deadlines (scale from observed median/p95; retries never extend them).** Relative to lane dispatch, all lanes dispatched in one batch: worker soft deadline T+9m (median×1.5 — one `STATUS?` line; silence is legal), worker hard deadline T+12m (≈p95), lane close T+14m (lane handoff emitted; running workers killed), wave close T+15m, amendment window T+20m. A retry consumes remaining lane time only. (Evidence §1: median 6.0m, p95 11.5m, max 14m; §5: shards 17/32 landed after the map was written, forcing 2 post-write patches)
- **Early close is BLOCKED-only, preserving verify-by-read.** At the hard deadline the lane lead closes without waiting and derives provisional lines mechanically from the frozen slice: prod consumers >0 ⇒ BLOCKED `live-consumers`; no verb or `feature:0` caller ⇒ BLOCKED with that gap; potentially READY but undelivered ⇒ BLOCKED `unverified-straggler`, `confidence:low`. Deadline pressure can never manufacture a DELETE-READY — READY always requires a completed worker line + lane-lead anchor check + coordinator re-verification (§11.7). Late workers: late BLOCKED folds silently as a completeness tick (no map patch, no re-open); late DELETE-READY contradicting a provisional is forwarded inside the amendment window for coordinator verify-by-read and, if sustained, appended as a numbered addendum; late arrivals after T+20m are discarded (transcript ref logged only). The wave map is written once, at wave close; N/N completeness holds because every target file carries exactly one line regardless of worker survival. (Evidence §5)
- **Per-lane failure budgets.** Reformat retry per worker ≤1 (second failure ⇒ provisional slice lines, worker killed, counts as one replacement); evidence-miss retry ≤1 (second ⇒ `gap:ambiguous` line + escrow batch, no re-investigation); worker replacements per lane ≤2 of 9; deadline extensions 0. A worker burning ≥3 tool failures on search stops and reports what it has — failure degrades to a conservative verdict, not a stall. ≥3 aborted lanes ⇒ coordinator aborts the wave phase, re-freezes evidence, re-plans. (Evidence §3: 30/50 shards wasted 1–3 calls on bash probes)
- **Lane lead decides alone (mechanical classes only).** Re-dispatch a worker slice within budget; downgrade any READY→BLOCKED; apply standing escrow rulings mechanically; fill provisional straggler lines; kill/replace own workers within budget; reject one malformed handoff for reformatting (§11.10).
- **Must escalate to the coordinator.** Any new ruling class (test-co-delete edge, dynamic-import judgment beyond the R-002 probe, orphan-component or partial-coverage boundary call); any BLOCKED→DELETE-READY upgrade; frozen-blob contradiction (coordinator halts affected lanes, builder re-runs, new hash = new matrix version); cross-lane file move or shared-edit-surface request; lane abort (>⅓ of workers missing/failed at hard deadline ⇒ lane emits provisional BLOCKED lines for all undelivered files + `status:"aborted"` + reasons, wave closes without it, re-dispatch is a fresh lane). Committing is never a lane-lead decision: the coordinator is sole committer (§11.7), staging explicit per-lane matrix paths.

## 12. Active supervisor mode by default

Unless the user has explicitly delegated this agent as a worker for a named slice, act as the **active supervisor** for multi-agent work. Own the top-level approach, bounded decomposition, exact file ownership, live worker monitoring, integration, verification, and handoff. Do not outsource the whole plan or implement another worker's assigned slice. When work can be fanned out, batch independent slices in one parallel delegation call, send immediate ownership corrections when briefs overlap, consume worker results as they arrive, verify their diffs before integration, and record follow-ups only from the coordinator. Use the `active-supervisor-flow` skill for this mode. In nested waves (§11.10) the coordinator's direct-report set is the lane leads: spawn lanes, not workers; batch-decide escrow rulings at checkpoints instead of per-worker interrupts; contact a worker directly only under the §11.8 succession exception.

## 13. Orchestrator judgment; workers are thin implementers

- **All judgment lives with the orchestrator.** Design calls, scope calls, policy calls, and tradeoff calls belong to the orchestrator alone. Workers execute their briefs mechanically and report evidence; they do not make judgment calls or expand scope.
- **Thin-implementer briefs.** A worker brief states exact files, constraints, and acceptance criteria. Anything underspecified comes back as a question, not a unilateral decision. A worker finding its brief ambiguous or conflicting stops and reports; it does not improvise.
- **No advisory pipeline.** External advisor consults (formerly via browse MCP, discarded 2026-12-08 per user direction) are purged from the automation pipeline. No AGENTS.md or harness-doc edit requires an outside consult. The orchestrator may seek outside input ad hoc, but it is never a gate on worker execution.
- **Evidence, not verdicts.** Worker handoffs report what changed, which gates ran, and verbatim outputs. Assessment and merge decisions stay with the orchestrator after verify-by-read.
- **Nested waves: judgment stays at the top, exercised once (§§11.10–11.13).** Lane-lead authority is the enumerated mechanical list in §11.13 (re-dispatch within budget, downgrade-only, mechanical ruling application, provisional fills) — it is not a delegation of judgment. Ruling authority remains the coordinator's, exercised once per class via the escrow (§11.12) so every worker applies it identically. "Evidence, not verdicts" is unchanged and now schema-enforced: worker lines carry evidence and a mechanical verdict from the closed enum — a worker's DELETE-READY is a claim the lane lead re-reads and the coordinator re-verifies, never an admission.
