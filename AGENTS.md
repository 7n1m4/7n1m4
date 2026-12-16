# Agent Operating Guidelines

## 0. The Pivot: What This Repo Is Becoming (read first, verify before citing)

Anima is becoming the **agent-runtime core of a personal agentic OS**. The active stack is Rust and Flutter only. One long-lived Rust daemon owns state and business logic as the single source of truth. Flutter (`apps/flutter`) is the sole renderer on desktop and mobile, with native character/model rendering. A thin client offers the full feature surface without becoming a competing state writer.

- Track every daemon capability for Flutter in [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md). Use git history for retired renderer behaviour.
- **Keep all gateway trust gates. Do not reintroduce opt-in remote sync/BYOS (retired 2026-11-25) or start a replacement without explicit user authorization.**
- `crates/anima-daemon` hosts the WebSocket gateway on port 6121, using loopback by default and `wss://` with a locally minted CA beyond loopback. `crates/anima-channel` defines the canonical Rust wire protocol and the D-Bus control surface (`GetGatewayConfig` / `ApplyGatewayConfig` / `RegenerateGatewayToken` on `org.moeru.airi.Daemon1`). Rust and Flutter check the wire contract against shared serde JSON golden fixtures.
- **Thin-client rule:** when the daemon answers on the session bus, clients bind nothing on 6121 — no token mint, no WS server. The app talks to the daemon via `busctl --user --json=short`. If the daemon does not answer, the app falls back to its in-app path (macOS/Windows remain functional until the daemon ports).
- **Canonical docs:** [`docs/design-daemon-gateway.md`](./docs/design-daemon-gateway.md) (design + invariants + threat model), [`docs/design-flutter-godot-pivot.md`](./docs/design-flutter-godot-pivot.md) (Flutter-first client contract; historical filename), [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md) (per-capability renderer status), [`docs/README.md`](./docs/README.md) (architecture overview), [`docs/rosetta-stone.md`](./docs/rosetta-stone.md) (concept → code map), [`docs/data-catalog.md`](./docs/data-catalog.md) (persisted keys), [`docs/proposal-unified-rust-native-app.md`](./docs/proposal-unified-rust-native-app.md) (historical/superseded, not current mobile direction; the Capacitor stage-pocket is purged). [`README.md`](./README.md) carries the under-construction notice: this is a work-in-progress mid-pivot, not a daily driver.
- Default to **Red→Green TDD** for bug fixes and behavior changes (§7, §8). Verify with `cargo test --workspace --locked`, standalone C++ unit tests where touched, and in `apps/flutter`, `flutter analyze`, `flutter test --coverage --branch-coverage`, and the diff-coverage ratchet. For wire changes, run all three golden fixture checks in §8.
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
- Consult [`docs/data-catalog.md`](./docs/data-catalog.md) before adding, renaming, or changing persisted storage keys. Update the catalog when the change affects its documented inventory.
- Consult [`.agents/skills/airi-codebase-verification/SKILL.md`](./.agents/skills/airi-codebase-verification/SKILL.md) before broad architectural changes, investigating apparent test gaps, or adding tests that might duplicate existing coverage. ([`docs/project-testing-parity.md`](./docs/project-testing-parity.md) is RETIRED/historical since 2026-12-14.)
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
- Use targeted edits and preserve existing content. Before an intentional full-file replacement, review what would be removed and preserve unrelated changes.
- Upstream is `moeru-ai/airi` (read-only reference); this fork's origin is `7n1m4/7n1m4`; no upstream remote is configured — adding one requires explicit authorization. Once configured, upstream MAY be inspected, fetched, and compared against for mergeability and upstream alignment (read-only reference operations: `git fetch upstream`, `git show upstream/<branch>:<path>`, `gh` API reads, `git diff upstream/main...HEAD` for review). Never push to, rebase onto, or merge from `upstream` without explicit current user authorization — those remain write/history operations, not reference reads.
- Keep runtime work in `crates/` and desktop and mobile renderer work in `apps/flutter`.

## 6. Git, Commits, and Releases

- Treat the `main` branch and published remote as release surfaces, since community users may consume published commits.
- Before a requested commit or push, inspect the full `git status` and review the complete intended diff. Separate pre-existing changes from task-related changes and preserve unrelated work.
- Validate the complete intended change before publishing. Never push known-untested changes or bypass required checks after a failure. For meaningful Rust, Flutter/Dart, or build-automation changes, run the relevant scoped checks in §8 first, including all golden fixture checks for wire changes.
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

- **Red→Green TDD by default:** For all bug fixes and non-trivial behavior changes across Rust (`crates/`), C++ (`crates/anima-render/cpp/`, `packages/flutter_anima_render/linux/`), and Flutter (`apps/flutter/`, `packages/flutter_anima_render/`), write and run the smallest failing test first (`red_cmd`), apply the minimal production fix, verify green (`green_cmd`), and run the Dart coverage ratchet (§8) when Dart executable code changes.
- Follow the nearest established project pattern before introducing new abstractions.
- Reuse existing Flutter widgets, icons and animations where they fit the task.
- Avoid unnecessary backward-compatibility guards and shims. Introduce them when the supported compatibility requirements justify the additional complexity.
- Prefer documented project tools over brute-force searches or manual edits. If a documented tool cannot answer the question or complete the task, use the smallest reasonable alternative.
- Write comments to explain non-obvious decisions, algorithms, workarounds, and platform-specific behavior rather than narrating the code. Use `// NOTICE:` for workarounds and include the cause and relevant reference where useful.

## 8. Proportional Validation & Red→Green TDD

- **Red→Green TDD is the default engineering paradigm** for all bug fixes and non-trivial behavior changes across Rust (`crates/`), C++ (`crates/anima-render/cpp/`, `packages/flutter_anima_render/linux/`), and Flutter (`apps/flutter/`, `packages/flutter_anima_render/`): write and run the smallest failing test first (`red_cmd`), apply the minimal production fix, verify green (`green_cmd`), and run the coverage ratchet for Dart changes.
- Choose wider validation based on the change's risk, scope, and failure modes. Testing should establish useful confidence, not serve as a ritual.
- For text, label, or comment-only changes, review the diff; a script is usually unnecessary.
- For Flutter styling or layout changes, inspect the affected surface and run additional checks if the change could affect compilation or behavior.
- For wire changes, check serde JSON golden fixtures on both sides of the gateway. Run the Cargo commands from the repository root and the Flutter command from `apps/flutter`.
  - `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`
  - `cargo test -p anima-channel --locked --test golden_fixtures`
  - `flutter test test/golden_fixtures_test.dart`
- **Dart floor + diff-coverage ratchet** (run for Dart executable changes):
  - In `apps/flutter`: `flutter test --coverage --branch-coverage`
  - From repo root: `python3 scripts/check-diff-coverage.py --lcov apps/flutter/coverage/lcov.info --add-prefix apps/flutter --floor .github/coverage-floor.json --diff-base origin/main`
  - Enforces `.github/coverage-floor.json` monotonic surface floor (currently `96.0%` line / `90.5%` branch on `apps/flutter/lib/**/*.dart`, excluding generated `app_localizations*.dart`) and PR diff gate (`≥90%` line / `≥80%` branch); docs/comment-only diffs with 0 measurable executable lines exit 0 cleanly.
- **C++ Linux plugin controller standalone unit test** (run when touching `packages/flutter_anima_render/linux/`):
  - `g++ -std=c++17 -Wall -Wextra -Werror -Ipackages/flutter_anima_render/linux packages/flutter_anima_render/linux/plugin_controller.cc packages/flutter_anima_render/linux/test/plugin_controller_test.cc -o /tmp/plugin_controller_test && /tmp/plugin_controller_test && rm -f /tmp/plugin_controller_test`
- For Rust logic, interfaces, or imports, run scoped cargo checks (e.g. `cargo test -p <crate> --locked`, widening to `cargo test --workspace --locked` for cross-crate or meaningful changes); for Flutter/Dart logic, run `flutter analyze` and `flutter test` in `apps/flutter`.
- **Low-write SSD-friendly build/test discipline** (local & swarm runs): export `CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"`, `AWS_LC_SYS_USE_SYSTEM=0`, and `TMPDIR=/tmp`; batch `cargo test` / `flutter test` invocations instead of looping per file.
- For build configuration, entry points, or packaging, run the affected workspace build.
- Prioritize meaningful assertions over brittle tests while maintaining the coverage floor and diff-coverage ratchet on changed executable lines and branches.
- If a relevant test is unavailable, prohibitively expensive, or unrelated to the actual change, explain the limitation and choose an appropriate alternative. Never claim validation that was not performed.

### Multi-expert reviews and audits

- Delegate reviews, audits and investigations under §11.10. Give eligible native experts the same read-only review criteria with disjoint file assignments. Only the coordinator may dispatch expert helpers. Never invent roles or substitute models.
- Use complete final reports with file and line references. Recover missing or stale payloads from transcripts before redispatch. Deduplicate findings by location and deliver one ranked report. Prefer reviewers by report completeness, evidence density and unique findings, in that order.
- After each multi-expert delegation, run a short off-thread worker-performance review and record distinct actionable environment improvements in the wave log. Keep this separate from the main result and skip recursive reviews.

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
- **Phase-0 evidence gate (nested waves, §11.11).** No lane lead or worker spawns before the shared evidence (verb registry, caller maps and target-file evidence) is built once, frozen and its hash published in the coordinator matrix. Workers consume per-file evidence slices and never rebuild shared inventories.
- **Supervise through lane leads (nested waves, §11.10).** The coordinator's direct reports are lane leads; lane leads supervise workers. Consume one JSONL-validated lane handoff per lane, not worker chat. (Evidence §6: 22% handoff-JSON compliance at 50 direct reports; ~15 coordinator turns spent hand-recording verdicts)

## 11.5 Execution Record

Use native harness plans, todos, memory, and subagents for execution. Durable outcomes, acceptance criteria, high-level plans, and recovery checkpoints live in the wave log (`docs/autonomous-parity/parity-loop-log.md`) and the parity checklist, not in a separate task tracker. Small bounded work needs no new entry. One coordinator owns the record and closure unless ownership transfers explicitly. For assigned work, verify acceptance, record final evidence, and close the outcome within your authority before reporting it complete. Completed todos alone do not prove acceptance. In nested waves (§11.10) each accepted lane handoff is a checkpoint: the wave record cites lane-handoff and roster `transcript_ref` chains (§11.8), and the lane-close rule (§11.13) defines when a checkpoint becomes durable.

## 11.6 File ownership and test integrity

- **One file per worker.** Before dispatch the coordinator publishes exact paths per lane. Each lead assigns one worker per target file. The coordinator verifies that worker rows cover each lane exactly once and that disjoint lanes cover the wave target set exactly. A worker never takes a second file. Only the coordinator can transfer ownership, after the previous writer stops, through a versioned matrix ruling (§11.12).
- Keep related files in the same lane where possible. Declare any cross-lane dependencies as read-only. Everyone reads shared evidence through the frozen slices (§11.11). Route edits to shared tests, helpers, barrels, stores and generated bindings through the coordinator to the file's sole owner.
- Keep a screen, its tests and its helpers together in the owning lane. Record lane approval for any helper-only simplification. If scoped failures increase, stop, report the regression and undo only the responsible changes without disturbing unrelated edits. Never weaken assertions or coverage to get a pass.
- Design and audit lanes leave no diff. Documentation and script assignments stay within their explicitly authorized paths and never change application code. Check for stray artifacts before handoff (§11.9).

## 11.7 Verify-by-read and commit batch

- **The coordinator alone stages and commits**, one verified lane at a time on the shared index. Inspect the actual diff hunks and cited gate output before relying on a worker claim. A summary alone cannot verify a change.
- **Handoff JSON gate.** Every handoff ends with a trailing JSON object `{status, owned_files, dispatch, gate_check, tdd_proof}`; the receiving level (lane lead per worker, coordinator per lane) validates all five against its matrix row before authorizing writers or admitting verdicts. For behavior/bugfix lanes `tdd_proof` is required as `{red_cmd, red_failure, green_cmd, diff_cov_pct}`; for docs/comment/audit/pure-refactor lanes set `tdd_proof: null`. Missing or invalid JSON blocks the lane. (hillclimb-cycle step 4)
- **Nested reporting contract (§11.10).** In nested waves the acceptance unit is per-file JSONL: one line per owned file, closed fields/enums (`file, verdict, gap, confidence, prod_consumers, test_consumers, co_delete, verb, flutter_caller, anchors, evidence_ref`), single channel (the agent's final output; chat/IRC verdict copies are off-channel and ignored). The lane lead schema-validates 100% of worker lines, consistency-checks them against the frozen slice, re-reads READY anchors (downgrade-only), applies escrow rulings retroactively, fills straggler lines, and emits ONE lane handoff whose trailing summary extends the five-field gate with `lane_id`, `transcript_ref`, per-worker status/`transcript_ref`s, `counts`, `rulings_head`, `frozen_evidence_sha`, `missing_workers`, `matrix_version` (§11.10 validator gate). (Evidence §6: 22% trailing-JSON compliance, dual-send 50/50, silent-shard transcript harvests)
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
- Each agent's dispatcher alone stops or replaces it. If a lead dies, the coordinator records succession under §11.12 before taking over its workers.
- **Report actual launches and completions separately** by role, using distinct agent IDs, transcripts and final outputs. Reconcile delivered artifacts against the roster. Track replacements and lead-completed work separately. Distinguish files with no launch (`never-dispatched`) from files whose worker produced no admissible result (`lost-after-dispatch`). Planned slots and provisional results cannot establish participation.
- **Report observed peak concurrency separately.** Cite one timestamped runtime snapshot showing the highest observed count of running agents. Break out leads, workers and other active helpers, identifying unrelated agents separately. Exclude the coordinator, idle sessions, finished jobs and services. This proves a lower bound at one instant. Never sum separate snapshots or infer concurrency from result collection times. Without a snapshot, report the peak as unverified.
- **Liveness = fixed checkpoints; workers silent until final output (nested waves, §11.10).** Each lane lead sends one-line JSON to the coordinator at dispatch+1m (sub-matrix ack), T+7m (delivered / stragglers-at-risk / ruling-queries counts), and lane close (the lane handoff itself — no separate prose status). A worker with no final output at its hard deadline is a straggler by definition (§11.13). The wave roster (`~/.cache/7n1m4/<wave>/roster.jsonl`, coordinator-written) carries a `transcript_ref` per agent; reconcile-before-replace applies per level before any re-dispatch. (Evidence §5: transcript harvest reads for silent shards `agent://shard-{02,07,17,22,32}`)

## 11.9 Evidence-pack convention

- **Per-wave sources of truth.** Durable evidence for a wave lives under `~/.cache/7n1m4/<wave>/` (audit reports, evidence packs — survives crashes/reboots, stays outside git; reserve `/tmp` strictly for ephemeral `TMPDIR=/tmp` scratch). The wave log cites these paths; they are never committed. (Evidence §3)
- **Nested-wave pack contents (§§11.10–11.13).** The pack additionally holds the frozen evidence blob (+ `.sha256` sidecar) and per-file slices dir, the ruling escrow file, the wave roster, and lane sub-matrices — all under `~/.cache/7n1m4/<wave>/`, never committed. (Evidence §3)
- **Stray-file check.** Run `git status --short` before handoff and remove any artifact not in the matrix; a stray file in the tree is a handoff failure, not cleanup. Audit artifacts must land in `~/.cache/7n1m4/<wave>/` or `docs/reports` only, never repo root (reserve `/tmp` for ephemeral `TMPDIR=/tmp` scratch only). (Evidence §3: audit-stageui.md rm'd)
- **Known test-env issues log.** The pre-existing viewport scroll flake (1 RED in cards_crud) belongs in the known test-env issues log, not re-debugged. (Evidence §1; §8 below)

## 11.10 Nested delegation (scaled waves)

- **Only the coordinator spawns `good` agents.** At most 10 may run concurrently across all work, excluding the coordinator. Every active `good` helper, including reviewers and evidence builders, uses one of those slots. Check the live roster before dispatching leads or replacements.
- **Size the wave to independent work.** Each `good` lane lead supervises up to 20 concurrent `fast` workers. At full scale all 10 leads run at capacity. That allows 200 workers plus 10 leads, or 210 agents excluding the coordinator. All 200 workers may write concurrently when each owns a different file (§11.6). Use fewer leads and workers for smaller workloads and queue excess files as slots fill.
- **Hard rule. Lane leads never spawn `good`.** Leads dispatch only their own workers. Explicitly select `fast` or use the native `task` agent `sonic` only after verifying that it resolves to `fast`. Never use the default model, a model override or a fallback to `good`, including for retries and replacements. If fast dispatch is unavailable or unverified, leave the affected files undispatched and report the blocker to the coordinator. Workers never delegate.
- If the harness prevents nested dispatch, only the coordinator may declare flattened mode in the matrix and launch the same explicitly selected fast workers directly. Leads then validate and aggregate only. Keep the same capacity and ownership limits. Calibrate flattened deadlines from observed turn latencies (§11.13).
- Each lane has one purpose, either read-only mapping or audit, implementation, or test-only work. For the JSONL handoff (§11.7), the lead runs the shared validator on the complete lane artifact for schema, resolvable references, file-set equality and slice consistency. The coordinator reruns it independently. Both runs must exit zero before admission.

## 11.11 Frozen evidence pipeline

- **Build once in Phase 0.** Before any lane spawns, the coordinator dispatches one evidence builder to run a deterministic script. Record verbs, handler lines, implementation status and per-verb allowlists from `crates/anima-daemon/src/gateway.rs`. Map Flutter callers in `apps/flutter/lib` and tests by verb, distinguishing `wrapper`, `feature` and `test` call sites. Mark wrappers with zero feature callers as `wrapper-only`. For deletion audits, include production and test consumers and re-exports for each target.
- **Freeze, hash, slice.** Write `~/.cache/7n1m4/<wave>/frozen-evidence.json` and its `.sha256` sidecar, pinned to the git SHA. Emit one evidence slice per target file. Lane leads concatenate slices into worker briefs mechanically without independent investigation. Publish the blob hash in the coordinator matrix before fan-out. If HEAD changes an evidence surface, the coordinator reruns Phase 0. Workers escalate contradictions under §11.13 and never patch or rebuild the blob.
- **Coordinator verification gate before fan-out.** Check the evidence against known fixtures for caller classifications, exact verb allowlists and zero-consumer cases where applicable. The slice keys must match the target file set exactly. Rerun Phase 0 on failure. No lane spawns until the gate passes.
- **Worker evidence discipline.** Never rebuild shared inventories or sweep `gateway.rs` or `apps/flutter/lib`. Limit searches to owned files, the R-002 probe for zero-consumer claims and confirmation of one named anchor. Use `grep`/`read` tools. Bash search probing is banned.

## 11.12 Ruling escrow

- **One file, one writer, append-only.** `~/.cache/7n1m4/<wave>/rulings.jsonl` (evidence pack, §11.9; never committed), written only by the coordinator. One ruling per line: `{id, class, scope, ruling, decided_at, supersedes, evidence}`. Overturns only by a later ruling naming `supersedes`. Every brief and every new-ruling notification carries `rulings_head: <last-ruling-id>@<first 12 hex chars of the rulings file's sha256>`, recomputed after each append; lane handoffs echo the `rulings_head` in force at handoff verbatim (superseding any bare `rulings_through` citation), and admission string-compares the echoed token against the current escrow head — any mismatch blocks the lane until corrected. (Evidence §2: test-co-delete decided mid-synthesis, shard-37 disagreed with the later ruling)
- **Set standing rulings once in Phase 0** before dispatching workers.
  - **R-001** Test-only consumers deleted with the file do not block. Limit deletion to the dead test block.
  - **R-002** A zero-consumer READY claim requires a fresh probe for dynamic loading, string-based references and package exports. Residual doubt caps confidence at `med` and requires a coordinator probe.
  - **R-003** A barrel re-export does not count as a consumer when direct imports exist. List known barrels in the frozen evidence and judge each on its own importers.
  - **R-004** Decide once per orphan. A zero-importer component proves neither consumption nor coverage.
  - **R-005** Use the frozen evidence classification. A Flutter wrapper with zero feature callers counts as no caller.
  - **R-006** Any uncovered named behavior or ambiguity means BLOCKED even when a verb exists.
- **Mid-wave flow.** A worker records unruled ambiguity as `gap:ambiguous` with anchors (evidence, not a stall — §13) or a one-line `RULE-QUERY` to its lane lead. The lane lead batches ambiguity classes per lane (deduplicated) to the coordinator at the lane mid-point checkpoint or lane close, whichever is first. The coordinator decides **once**, appends the ruling, notifies all lane leads in one batch. Lane leads apply rulings to running workers via brief amendment and to finished lines retroactively at aggregation. No worker or lane lead decides a new class locally (§11.13 escalation). Coordinator matrix amendments (cross-lane moves, shared-edit-surface assignments) are logged as escrow `class:matrix` lines. (Evidence §2)

## 11.13 Deadlines, stragglers, failure budget

- **Fixed deadlines (scale from observed median/p95; retries never extend them).** Relative to lane dispatch, all lanes dispatched in one batch: worker soft deadline T+9m (median×1.5 — one `STATUS?` line; silence is legal), worker hard deadline T+12m (≈p95), lane close T+14m (lane handoff emitted; running workers killed), wave close T+15m, amendment window T+20m. A retry consumes remaining lane time only. In flattened mode these clocks are superseded by mode-calibrated deadlines; see §11.10. (Evidence §1: median 6.0m, p95 11.5m, max 14m; §5: shards 17/32 landed after the map was written, forcing 2 post-write patches)
- **Early close is BLOCKED-only, preserving verify-by-read.** At the hard deadline the lane lead closes without waiting and derives provisional lines mechanically from the frozen slice — each stating its dispatch state explicitly (`never-dispatched` or `lost-after-dispatch`, §11.8): prod consumers >0 ⇒ BLOCKED `live-consumers`; no verb or `feature:0` caller ⇒ BLOCKED with that gap; potentially READY but undelivered ⇒ BLOCKED `unverified-straggler`, `confidence:low`. Deadline pressure can never manufacture a DELETE-READY — READY always requires a completed worker line + lane-lead anchor check + coordinator re-verification (§11.7). Late workers: late BLOCKED folds silently as a completeness tick (no map patch, no re-open); late DELETE-READY contradicting a provisional is forwarded inside the amendment window for coordinator verify-by-read and, if sustained, appended as a numbered addendum; late arrivals after T+20m are discarded (transcript ref logged only). The wave map is written once, at wave close; N/N completeness holds because every target file carries exactly one line regardless of worker survival. (Evidence §5)
- **Allow two replacements per lane without extending deadlines.** Each worker gets one reformat retry and one missing-evidence retry. After a second formatting failure, stop the worker, issue a provisional line and charge one replacement. After a second evidence miss, record `gap:ambiguous` for escrow and stop investigating. Workers stop and report available evidence after three search failures. If three lanes abort, the coordinator stops the phase, freezes fresh evidence and replans.
- **Lane lead decides alone (mechanical classes only).** Re-dispatch a worker slice within budget; downgrade any READY→BLOCKED; apply standing escrow rulings mechanically; fill provisional straggler lines; kill/replace own workers within budget; reject one malformed handoff for reformatting (§11.10). In flattened mode these sit with the coordinator; see §11.10.
- **Escalate to the coordinator** for new ruling classes, BLOCKED→DELETE-READY upgrades, cross-lane file moves, shared edits and lane aborts. If frozen evidence contradicts the tree, the coordinator halts affected lanes and versions the matrix with the rebuilt evidence hash. If more than one third of workers are missing or failed at the hard deadline, return provisional BLOCKED lines for all undelivered files with `status:"aborted"` and reasons. Close the wave without that lane and treat any redispatch as a fresh lane.

## 12. Active supervisor mode by default

The coordinator uses `active-supervisor-flow` and owns the plan, file assignments, monitoring, integration, verification and handoff. Batch independent lanes in one dispatch. Each lead batches its own independent workers under §11.10. Resolve ownership conflicts before edits begin, consume results as they arrive and decide shared rulings at checkpoints. Leave assigned work with its owner. Only the coordinator records follow-ups.

## 13. Orchestrator judgment and worker scope

- **All judgment lives with the orchestrator.** Design calls, scope calls, policy calls, and tradeoff calls belong to the orchestrator alone. Workers execute their briefs mechanically and report evidence; they do not make judgment calls or expand scope.
- **Worker briefs** name the single owned file, the requested change or investigation, constraints and acceptance criteria. Behavior and bugfix briefs MUST enforce Red→Green order (`red_cmd` → minimal fix → `green_cmd`), require `tdd_proof` in the handoff JSON (§11.7), and forbid weakening assertions, adding `#[ignore]`/`skip:`, or mutating unowned files. If instructions conflict or leave a decision open, stop and ask the lead or coordinator.
- **No advisory pipeline.** External advisor consults (formerly via browse MCP, discarded 2026-12-08 per user direction) are purged from the automation pipeline. No AGENTS.md or harness-doc edit requires an outside consult. The orchestrator may seek outside input ad hoc, but it is never a gate on worker execution.
- **Evidence, not verdicts.** Worker handoffs report what changed, which gates ran, and verbatim outputs. Assessment and merge decisions stay with the orchestrator after verify-by-read.
- **Nested waves: judgment stays at the top, exercised once (§§11.10–11.13).** Lane-lead authority is the enumerated mechanical list in §11.13 (re-dispatch within budget, downgrade-only, mechanical ruling application, provisional fills) — it is not a delegation of judgment. Ruling authority remains the coordinator's, exercised once per class via the escrow (§11.12) so every worker applies it identically. "Evidence, not verdicts" is unchanged and now schema-enforced: worker lines carry evidence and a mechanical verdict from the closed enum — a worker's DELETE-READY is a claim the lane lead re-reads and the coordinator re-verifies, never an admission.
