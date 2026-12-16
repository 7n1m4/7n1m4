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
- One coordinator directly supervises the senior-dev team and owns cross-slice integration, verification, and closure. Each worker owns engineering decisions and delivery within their assigned slice (§13); shared records and the git index remain coordinator-owned.
- **Hillclimb:** for a port/parity wave, including a `unified-port-hillclimb` firing, follow docs/agents/hillclimb-cycle.md and docs/agents/hillclimb-runbook.md; the loop runs continuously with dormant fast-path backoff when open slices hit zero. Direct coordinator control (§11.10) governs dispatch and supervision.
- Use wait only when blocked, and consume results as they arrive rather than holding everything for a single batch.
- Keep read-only research/audit assignments distinct from implementation assignments. Implementation workers investigate, design, implement and test their owned slices end-to-end; read-only workers leave no diff.
- Do not wait idly for workers, and do not serialize independent reads or checks. Fan out independent work and keep moving.
- **Phase-0 evidence gate (§11.11).** Before dispatching wave workers, the coordinator builds the shared evidence (verb registry, caller maps and target-file evidence) once, freezes it and publishes its hash in the coordinator matrix. Workers receive evidence slices directly and never rebuild shared inventories.

## 11.5 Execution Record

Use native harness plans, todos, memory, and subagents for execution. Durable outcomes, acceptance criteria, high-level plans, and recovery checkpoints live in the wave log (`docs/autonomous-parity/parity-loop-log.md`) and the parity checklist, not in a separate task tracker. Small bounded work needs no new entry. One coordinator owns the record and closure unless ownership transfers explicitly. For assigned work, verify acceptance, record final evidence, and close the outcome within your authority before reporting it complete. Completed todos alone do not prove acceptance. Each accepted worker handoff is a checkpoint: the wave record cites its handoff and roster `transcript_ref` (§11.8); acceptance requires coordinator validation and verify-by-read (§11.7), not merely receipt or deadline expiry (§11.13).

## 11.6 File ownership and test integrity

- **Explicit, disjoint file sets.** Before dispatch the coordinator publishes exact paths per worker in the ownership matrix: one file or one cohesive feature slice. Worker rows must cover the wave target set exactly once; active writers never overlap. Workers may not expand their file sets. Only the coordinator can transfer ownership, after the previous writer stops, through a versioned matrix ruling (§11.12).
- Keep related files in the same slice where possible. Declare dependencies outside the owned set as read-only. Everyone reads shared evidence through the frozen slices (§11.11). Route edits to shared tests, helpers, barrels, stores and generated bindings through the coordinator to the file's sole owner.
- Keep a screen, its tests and its helpers together in the owning slice. Workers may simplify owned helpers using senior-engineer judgment without routine approval. If scoped failures increase, diagnose and fix the regression within the owned set; preserve unrelated changes and report unresolved failures. Never weaken assertions or coverage to get a pass.
- Design and audit assignments leave no diff. Documentation and script assignments stay within their explicitly authorized paths and never change application code. Check for stray artifacts before handoff (§11.9).

## 11.7 Verify-by-read and commit batch

- **The coordinator alone stages and commits**, one verified slice at a time on the shared index. Inspect the actual diff hunks and cited gate output before relying on a worker claim. A summary alone cannot verify a change.
- **Handoff JSON gate.** Every handoff ends with a trailing JSON object `{status, owned_files, dispatch, gate_check, tdd_proof}`; the coordinator validates all five against the worker's matrix row before admitting the work. For behavior/bugfix assignments `tdd_proof` is required as `{red_cmd, red_failure, green_cmd, diff_cov_pct}`; for docs/comment/audit/pure-refactor assignments set `tdd_proof: null`. Missing or invalid JSON blocks acceptance. (hillclimb-cycle step 4)
- **Audit reporting contract.** Audit acceptance uses per-file JSONL: one line per owned file, closed fields/enums (`file, verdict, gap, confidence, prod_consumers, test_consumers, co_delete, verb, flutter_caller, anchors, evidence_ref`). The final output is the authoritative handoff; chat/IRC carries questions and rulings, not duplicate verdict submissions. Include `transcript_ref`, `rulings_head`, `frozen_evidence_sha` and `matrix_version` in the accompanying audit summary. The coordinator validates every line for schema, resolvable references, exact file-set equality and frozen-slice consistency, applies current escrow rulings and fills provisional straggler lines. The shared validator must exit zero before admission.
- **Coordinator verify-by-read.** Worker anchors must be lines it actually opened. The coordinator personally re-opens every DELETE-READY anchor before admission and machine-checks BLOCKED lines in bulk. No DELETE-READY is ever admitted from a provisional/straggler line (§11.13).
- **Mechanical confidence caps.** Dynamic-import risk or an unprobed zero-consumer claim caps confidence at `med` (and verdicts BLOCKED unless the escrow R-002 probe is done); DELETE-READY requires ≥2 anchors; `ambiguous` always verdicts BLOCKED. Caps are schema rules, not judgment calls.
- **Expected file set up front.** The commit's expected file set is declared from the matrix row before staging.
- **Pre-check.** Run `git status --short` and `git diff --stat` before staging; reconcile against the expected set.
- **Explicit staging.** Stage with `git add -- <paths>` taken from the matrix row only; no wildcards. `git diff --cached --name-only` must equal the matrix row exactly.
- **Scoped gates before commit.** Run the scoped gates for the touched paths; commit only when the gate exits 0 and the slice's Must count is 0.
- **Never push from a batch.** Push is user-only; commit batches stop at a local commit and hand off. (CLAUDE.md §6)
- **CI ownership scan.** Matrix row must explicitly exclude test paths unless the worker owns them; an ownership scan should fail the handoff on out-of-row test edits.

## 11.8 Roster hygiene

- **Live roster.** The coordinator maintains a live roster of spawned agents; kill done or stuck sessions promptly instead of letting them accumulate.
- **Reconcile on losing track.** If the roster drifts, enumerate active agents/transcripts and reconcile against the matrix before dispatching more; cite transcript refs in the handoff.
- **No idle waits.** Do not wait on an agent with nothing to wake it; consume results as they arrive. (§11)
- Only the coordinator stops or replaces workers. Reconcile existing sessions and partial work before replacement; record any ownership transfer under §11.12.
- **Report actual launches and completions separately** by role, using distinct agent IDs, transcripts and final outputs. Reconcile delivered artifacts against the roster. Track replacements and coordinator-completed work separately. Distinguish files with no launch (`never-dispatched`) from files whose worker produced no admissible result (`lost-after-dispatch`). Planned slots and provisional results cannot establish participation.
- **Report observed peak concurrency separately.** Cite one timestamped runtime snapshot showing the highest observed count of running agents. Break out workers and other active helpers, identifying unrelated agents separately. Exclude the coordinator, idle sessions, finished jobs and services. This proves a lower bound at one instant. Never sum separate snapshots or infer concurrency from result collection times. Without a snapshot, report the peak as unverified.
- **Direct liveness supervision.** The coordinator-written roster (`~/.cache/7n1m4/<wave>/roster.jsonl`) carries a `transcript_ref`, owned paths, dispatch time and deadlines per worker. Workers report final results or direct blocking questions; routine progress chatter is unnecessary. A worker with no final output at its hard deadline is a straggler (§11.13). Reconcile transcripts before any re-dispatch.

## 11.9 Evidence-pack convention

- **Per-wave sources of truth.** Durable evidence for a wave lives under `~/.cache/7n1m4/<wave>/` (audit reports, evidence packs — survives crashes/reboots, stays outside git; reserve `/tmp` strictly for ephemeral `TMPDIR=/tmp` scratch). The wave log cites these paths; they are never committed.
- **Wave pack contents (§§11.10–11.13).** Keep the frozen evidence blob (+ `.sha256` sidecar), per-file slices directory, ruling escrow file, wave roster, ownership matrix and validated worker handoffs under `~/.cache/7n1m4/<wave>/`, never committed.
- **Stray-file check.** Run `git status --short` before handoff and remove task-created artifacts not in the matrix without disturbing unrelated work; a stray task artifact in the tree is a handoff failure, not cleanup. Audit artifacts must land in `~/.cache/7n1m4/<wave>/` or `docs/reports` only, never repo root (reserve `/tmp` for ephemeral `TMPDIR=/tmp` scratch only).
- **Known test-env issues log.** The pre-existing viewport scroll flake (1 RED in cards_crud) belongs in the known test-env issues log, not re-debugged. (§8)

## 11.10 Direct delegation (senior-dev team)

- **Flat team, direct control.** The coordinator spawns and supervises every senior-engineer (`good`) worker directly, with no intermediary supervisors. Workers never spawn subagents.
- **Up to ~50 concurrent senior workers.** Use a parallel team sized to independent, disjoint slices and live harness/provider capacity, not a mandatory headcount. Check the live roster before dispatch or replacement and account for reviewers and other active helpers. Respect provider concurrency/rate limits; on 409/429 responses, back off, reduce active turns or batch queued work gracefully rather than causing retry storms. The team target never overrides a live platform limit.
- **Publish ownership before dispatch.** Give each worker an explicit disjoint file set: one file or one cohesive feature slice (§11.6). Assign a clear purpose and acceptance criteria, not a script for routine engineering decisions. Do not overlap active writers or relay supervision through another worker.
- **Trust senior ownership.** Workers choose designs, implementation details, edge-case handling and scoped tests inside their owned slices. Escalate only ownership expansion/transfers, shared wire/public-contract changes affecting other slices, or genuine product/architectural tradeoffs (§13), directly through IRC or the handoff. The coordinator resolves shared questions promptly and records durable rulings (§11.12).
- **Direct acceptance.** The coordinator consumes each worker's handoff, validates its contract and evidence, and performs verify-by-read (§11.7). A worker's success claim is not acceptance.

## 11.11 Frozen evidence pipeline

- **Build once in Phase 0.** Before dispatching wave workers, the coordinator runs a deterministic evidence script. Record verbs, handler lines, implementation status and per-verb allowlists from `crates/anima-daemon/src/gateway.rs`. Map Flutter callers in `apps/flutter/lib` and tests by verb, distinguishing `wrapper`, `feature` and `test` call sites. Mark wrappers with zero feature callers as `wrapper-only`. For deletion audits, include production and test consumers and re-exports for each target.
- **Freeze, hash, slice.** Write `~/.cache/7n1m4/<wave>/frozen-evidence.json` and its `.sha256` sidecar, pinned to the git SHA. Emit one evidence slice per target file. The coordinator includes the relevant slices directly in each worker brief and publishes the blob hash in the ownership matrix before fan-out. If HEAD changes an evidence surface, the coordinator reruns Phase 0. Workers escalate contradictions directly and never patch or rebuild the blob.
- **Coordinator verification gate before fan-out.** Check the evidence against known fixtures for caller classifications, exact verb allowlists and zero-consumer cases where applicable. The slice keys must match the target file set exactly. Rerun Phase 0 on failure. No wave worker spawns until the gate passes.
- **Worker evidence discipline.** Use frozen slices instead of rebuilding shared inventories or sweeping `gateway.rs` or `apps/flutter/lib`. Investigate owned files and targeted read-only dependencies as needed for sound engineering and R-002 probes; never mutate unowned files or silently replace frozen evidence. Report evidence contradictions directly so the coordinator can refresh the shared contract. Use `grep`/`read` tools for audit probes; Bash search probing is banned.

## 11.12 Ruling escrow

- **One file, one writer, append-only.** `~/.cache/7n1m4/<wave>/rulings.jsonl` (evidence pack, §11.9; never committed), written only by the coordinator. One ruling per line: `{id, class, scope, ruling, decided_at, supersedes, evidence}`. Overturns only by a later ruling naming `supersedes`. Every brief and new-ruling notification carries `rulings_head: <last-ruling-id>@<first 12 hex chars of the rulings file's sha256>`, recomputed after each append. Audit handoffs echo the token verbatim; the coordinator string-compares it with the current escrow head before admission. A mismatch blocks acceptance until corrected.
- **Set standing rulings once in Phase 0** before dispatching workers.
  - **R-001** Test-only consumers deleted with the file do not block. Limit deletion to the dead test block.
  - **R-002** A zero-consumer READY claim requires a fresh probe for dynamic loading, string-based references and package exports. Residual doubt caps confidence at `med` and requires a coordinator probe.
  - **R-003** A barrel re-export does not count as a consumer when direct imports exist. List known barrels in the frozen evidence and judge each on its own importers.
  - **R-004** Decide once per orphan. A zero-importer component proves neither consumption nor coverage.
  - **R-005** Use the frozen evidence classification. A Flutter wrapper with zero feature callers counts as no caller.
  - **R-006** Any uncovered named behavior or ambiguity means BLOCKED even when a verb exists.
- **Immediate direct flow.** Workers resolve routine slice-local questions autonomously. For shared ownership/contract questions or genuine product/architectural tradeoffs, send a concise `RULE-QUERY` with evidence directly to the coordinator; audit ambiguity remains `gap:ambiguous` until resolved. The coordinator decides shared classes once, appends the ruling and immediately notifies affected workers. Apply rulings to running briefs and completed evidence before acceptance. Ownership transfers and shared-edit-surface assignments are logged as escrow `class:matrix` lines with a versioned matrix update.

## 11.13 Deadlines, stragglers, failure budget

- **Fixed deadlines, enforced directly.** Before dispatch, the coordinator records worker soft/hard deadlines, wave close and amendment cutoff, calibrated from observed median/p95 turn latency and provider capacity. Defaults per worker dispatch are T+9m soft (one `STATUS?` line; silence is legal) and T+12m hard. Set wave close no later than three minutes after the last scheduled hard deadline and the amendment cutoff five minutes after wave close. Retries and replacements consume the original time budget; they never extend deadlines.
- **Stragglers are provisional BLOCKED-only.** At the hard deadline the coordinator stops the worker and derives provisional lines mechanically from the frozen slice, stating `never-dispatched` or `lost-after-dispatch` (§11.8): prod consumers >0 ⇒ BLOCKED `live-consumers`; no verb or `feature:0` caller ⇒ BLOCKED with that gap; potentially READY but undelivered ⇒ BLOCKED `unverified-straggler`, `confidence:low`. Deadline pressure never manufactures DELETE-READY: admission requires a completed worker line and coordinator verify-by-read (§11.7). Every target file carries exactly one line regardless of worker survival.
- **Bound late amendments.** Write the wave map once at wave close. Late BLOCKED evidence only completes the record; it does not reopen the map. A completed DELETE-READY claim contradicting a provisional line may become a numbered addendum only after coordinator verify-by-read within the amendment window. After the cutoff, retain the transcript reference only, without changing the verdict.
- **Bound retries and replacements.** Allow at most two replacements per slice without extending deadlines. Each worker gets one reformat retry and one missing-evidence retry. After a second formatting failure, stop the worker, issue a provisional line and charge one replacement. After a second evidence miss, record `gap:ambiguous` for escrow and stop investigating. Workers stop and report available evidence after three search failures.
- **Coordinator owns recovery.** Re-dispatch within budget, downgrade unsupported READY claims, apply standing rulings, fill provisional lines and stop/replace workers directly. Workers handle recoverable slice-local failures autonomously and report evidence or unresolved blockers in the handoff; shared decisions follow §13. If frozen evidence contradicts the tree, halt affected workers and version the matrix with the rebuilt evidence hash. If more than one third of workers are missing or failed at the hard deadline, or three slices abort, stop the phase, mark all undelivered files provisional BLOCKED with `status:"aborted"` and reasons, freeze fresh evidence and replan. Any later redispatch is a fresh assignment.

## 12. Active supervisor mode by default

The coordinator uses `active-supervisor-flow` and directly owns the system plan, worker dispatch, file assignments, monitoring, cross-slice integration, verification and handoff. Batch independent senior workers within the capacity limits in §11.10. Resolve ownership conflicts before edits begin, consume results as they arrive and rule on shared ambiguities promptly. Trust workers to own slice-local engineering without micromanagement. Only the coordinator records shared follow-ups.

## 13. Coordinator & senior-worker boundaries

- **Coordinator owns the system boundary.** System architecture, cross-slice contracts/APIs, disjoint file-ownership partitioning and transfers, shared rulings, final cross-slice integration/verification, and staging/committing on the shared git index belong to the coordinator.
- **Senior workers own their slices end-to-end.** Each worker uses pragmatic engineering judgment for design and implementation choices inside their owned files, edge-case handling, debugging and Red→Green TDD proofs. Choose maintainable solutions and resolve routine details without asking permission. Ownership is real autonomy within the assigned contract, not permission to edit another worker's files.
- **Escalate only shared-boundary decisions.** Ask the coordinator directly for file-ownership expansion/transfers, shared wire/public-contract changes affecting other slices, or genuine product/architectural tradeoffs. Keep working on unaffected owned work while a decision is pending. Routine local design, test choices and implementation details do not need approval.
- **Worker briefs** name the explicit owned file set, intended outcomes, constraints, shared contracts and acceptance criteria. Behavior and bugfix briefs MUST enforce Red→Green order (`red_cmd` → minimal fix → `green_cmd`), require the trailing five-field handoff JSON with `tdd_proof` (§11.7), and forbid weakening assertions, adding `#[ignore]`/`skip:`, or mutating unowned files.
- **No advisory pipeline.** External advisor consults (formerly via browse MCP, discarded 2026-12-08 per user direction) are purged from the automation pipeline. No AGENTS.md or harness-doc edit requires an outside consult. Outside input may be sought ad hoc, but it is never a gate on worker execution.
- **Evidence, not self-approval.** Worker handoffs report design decisions, what changed, which gates ran, and verbatim outputs. Final cross-slice acceptance and merge decisions stay with the coordinator after verify-by-read. Audit lines carry evidence and a verdict from the closed enum; a worker's DELETE-READY is a claim, never an admission. Shared rulings are recorded once in the coordinator escrow (§11.12); workers never delegate supervision or impose decisions on other slices.
