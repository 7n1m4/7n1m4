# Agent Operating Guidelines

## 0. The Pivot: one Rust application with Rune views

Anima's approved destination is **one local Rust application per device**. `apps/anima` owns the Rune host and views; `crates/anima-runtime` owns typed profile-scoped orchestration; existing domain crates own persistence and reusable behavior. Flutter and the daemon remain regression/reference implementations only while the migration is incomplete. They are not a second runtime, a permanent client-server architecture, or a fallback embedded in the Rune app.

- Treat [`ARCHITECTURE.md`](./ARCHITECTURE.md) as the current migration contract and [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md) as the behavior ledger. A Rune action is not complete because a Rust type, a Flutter action, or a test exists: require a real `apps/anima` view action backed by `anima-runtime` and an observed/automated scoped assertion.
- The dependency direction is `apps/anima` → `anima-runtime` → `anima-core`/`anima-store`/reusable engines. Use direct typed Rust calls, shared decoded values and typed invalidations. Do not add internal WebSocket, D-Bus, loopback, JSON command, method-name dispatch, browser or Flutter-plugin seams.
- Keep the legacy daemon/channel trust gates, authenticated transport, secret projections and Flutter conformance checks intact until their consumers retire. Legacy protocol code is a compatibility/reference surface, not an invitation to add new Rune verbs or transport adapters.
- Preserve profile ownership, migration backups, authorization, tool allowlists, opt-in sensing, cancellation, native rendering licenses and user data. Missing providers, models, permissions or devices are explicit unavailable states; never silently fall back to another writer or temporary profile.
- Canonical sources are [`ARCHITECTURE.md`](./ARCHITECTURE.md), [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md), [`docs/data-catalog.md`](./docs/data-catalog.md), [`docs/rosetta-stone.md`](./docs/rosetta-stone.md), and the code. Legacy gateway designs remain historical until their last consumer retires.
- For UI work, compare against the pinned AIRI Vue source and the desktop and narrow Rune views, identify additive Anima features, and record unverified differences as gaps rather than claiming parity.
- Use Red→Green for behavior changes. Workers edit only; the coordinator runs scoped red/green checks, formatting, lint and final acceptance after all edits settle. Do not claim a gate that was not run.
- Record migration state and durable decisions in the parity ledger/evidence pack, not by turning this file into a progress log.

## 0.5 User-Authorized Autonomy and Experimental Main

- **Repository autonomy policy (user-authorized):** `main` is an experimental line of development, not a stable release surface. The user grants broad advance approval for ordinary, in-scope changes, including work directly on `main`; do not treat publication of `main` as requiring fresh approval for every routine edit.
- **Efficiency policy:** prefer bounded, high-parallelism subagents for independent tasks with disjoint ownership. The parent agent remains responsible for preventing overlapping edits, reviewing results, running validation, and integrating the changes.
- **Experimental does not mean unverified:** run the scoped checks that match the change before handing off or publishing. Main being experimental is not permission to push known-broken work or bypass tests.
- **Still restricted:** force-pushes, history rewrites, deletion of user work, upstream writes, secret exposure, and other destructive or irreversible actions require explicit, current authorization.

## 1. Domain Skills and Project Context

- **Start by identifying relevant domain skills.** At the beginning of a task, review the user's request and consult `.agents/skills/` and [`docs/project-specialized-skills.md`](./docs/project-specialized-skills.md) to identify the most relevant guidance. Read the associated `SKILL.md` files and useful references before substantial codebase exploration or implementation.
- **Every single-case parity reconciliation or slice from `docs/rune-test-parity.jsonl` must follow [anima-wave-parity](./.agents/skills/anima-wave-parity/SKILL.md) end to end**, alongside its domain skill, including coordinator-only verification, metadata, independent combined reviews and separate local-commit authorization gates.
- Scale the depth of preparation to the task. For a trivial documentation edit, a short targeted review may be sufficient. For unfamiliar subsystems, architectural changes, or complex debugging, perform a more thorough review.
- Before broad architecture exploration or cross-cutting changes, consult the relevant section of [`docs/rosetta-stone.md`](./docs/rosetta-stone.md). It maps concepts to canonical code locations and documents known failure modes. If current source code contradicts the documentation, trust the source and update the documentation when the discrepancy reveals a durable lesson or changes a canonical entry point.
- Consult [`docs/data-catalog.md`](./docs/data-catalog.md) before adding, renaming, or changing persisted storage keys. Update the catalog when the change affects its documented inventory.
- Consult [`.agents/skills/anima-codebase-verification/SKILL.md`](./.agents/skills/anima-codebase-verification/SKILL.md) before broad architectural changes, investigating apparent test gaps, or adding tests that might duplicate existing coverage.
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
- Keep the runtime in `crates/`, Rust views and hosts in `apps/anima/`. Treat Flutter and the daemon as reference sources, not destinations for new product work. No remote sync/BYOS replacement without explicit authorization.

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

## 7. Implementation conventions

- Follow the closest live Rust pattern. Reuse Rune controls and domain types. Use view state for unsaved edits, layout and focus, not a second persistent store. Keep I/O and inference off the frame thread. Preserve scope, ordering, cancellation and stale-result checks across awaits.
- Use one owner per profile. Never modify real profiles, startup services, system settings, SDKs or credentials in development. Respect attribution and license gates; a user-provided dependency such as Cubism Core is not permission to redistribute it.
- Explain non-obvious invariants in comments. No compatibility shims, fake success or fallback to the old app. A disabled capability needs an honest, actionable state.
- For a behavior change, identify the failure and meaningful assertion first. Reuse an observed failure where available. Audit old cases for usefulness; write Rust tests for retained outcomes, not copies of Dart widget structure, transport mechanics, or coverage-only assertions. Never suppress a failure to obtain green.

## 8. Proportional validation

The coordinator alone formats, builds, runs tests and accepts changes. Use the smallest relevant checks of changed behavior and its consumers once writers have stopped. Record the actual red evidence and green results, without inventing an unobserved run. For example, from the repository root:

- Runtime: `cargo test --locked -p anima-runtime --test chat --test composer`.
- Rune views: `cargo test --locked -p anima-app --features ui-test --test chat`. Select the real targets for the change; batch multiple targets. Confirm nonzero matching tests, not just a successful command. Build the affected artifact for changes to hosts or packaging.
- For UI review, inspect a Rune scene PNG and its tree using the [wave execution skill](.agents/skills/anima-wave-parity/SKILL.md). These are in-process renders. **Live E2E is manual only**, on the user's existing Wayland compositor, with a disposable profile. No scripted live driver, input injection, global desktop captures or replacement compositor. Report unverified device, timing and visual claims explicitly.
- Check the [test ledger](docs/rune-test-parity.jsonl) with `python3 -B scripts/check-rune-parity.py --audit`. An audit does not run named witnesses or prove parity. Compare against the pinned pre-change ledger for mapping changes and execute the exact target names. Keep unproven cases pending.
- On this Linux workstation use `CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"`, `AWS_LC_SYS_USE_SYSTEM=0`, `TMPDIR=/tmp`. Format only owned Rust files. For docs/skill edits validate links, frontmatter, paths and catalog coverage, not application behavior.
- Legacy-only changes still require their existing checks. For wire changes run `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`, `cargo test -p anima-channel --locked --test golden_fixtures`, then `flutter test test/golden_fixtures_test.dart` from `apps/flutter`. Preserve the Dart coverage ratchet, analysis and plugin checks for their own surfaces, not as proof of native behavior.
- Consult [the test-environment skill](.agents/skills/anima-wave-parity/SKILL.md) for known environment failures before re-debugging. Separate blockers, pre-existing failures and missed tests from passes.

## 9. General Decision-Making Principles

- **Use the least restrictive approach that reliably protects the user's work and the project's integrity.**
- Prefer safe, reversible actions over irreversible ones. Escalate for confirmation when the consequences are significant, not merely because a procedure has several steps.
- Keep preparation, investigation, implementation, and validation proportional to the task.
- Follow explicit user intent unless it conflicts with a higher-priority instruction, a genuine safety concern, or an important repository constraint.
- Preserve the distinction between recommendations and authorization. A proposal is not approval to implement, and approval for one operation is not blanket permission for future operations.
- At handoff, provide a concise summary of what changed, what was verified, what remains uncertain, and any decisions the user still needs to make.

## 10. Durable decisions
Durable decisions and constraints belong in `ARCHITECTURE.md`, the relevant `.agents/skills/*/SKILL.md`, `docs/feature-parity-checklist.md`, `docs/rune-test-parity.jsonl`, or the wave's evidence notes in the anima-wave-parity skill — no external memory service or recall/retain ceremony.

## 11. Direct delegation

One coordinator organizes the work and spawns workers directly. No intermediate lead tier, fixed worker ceilings or worker-count hierarchy beyond host limits.

- **Self-contained briefs.** Give each worker the goal, exact editable paths, read-only dependencies, acceptance cases and relevant source anchors. One persistent session per workstream; a worker never delegates further.
- **One writer per exact path.** Concurrent workers never share a file. Named dependencies are read-only unless owned; targeted project reads need no permission. Preserve unrelated and pre-existing changes. Conflicts go to the coordinator, not a vote.
- **Workers edit only.** No worker runs checks, formatters, builds, Git operations or live E2E. The coordinator alone formats, verifies, reconciles evidence, updates shared records and makes authorized local commits. A local commit does not authorize a push.
- **Verify claims by reading.** Inspect each touched file and its callers against the brief; a worker's report is a claim, not proof. Unclear evidence goes back for a specific correction. No deletion based solely on a zero-reference search: check dynamic use, exports, tests, resources and release consumers. No legacy retirement until the [cutover gates](ARCHITECTURE.md#cutover-and-release-gates) are met.
- **Async-first.** Fan out independent workstreams concurrently and consume results as they arrive. Never block on a worker while other work is ready. Resolve real prerequisites first; never queue independent workstreams behind each other. Block only the affected work.
- **Consult the framework before you guess.** Before assuming a Rune API or behavior, read the pinned Rune tree at commit 080b6271e3f0d3e15b2d7c0a718265217a6a8084 and say which path you checked; route questions directly to the coordinator or the named owner, with no lead tier or vote.
- **Consult upstream AIRI before parity or UI claims.** Check the approved upstream AIRI Vue revision e4874f8f8ac9860989603f1d9c50fb84931270bb and record unverified differences as gaps, not parity; record the answer in the existing wave pack, not a separate approval queue.
- **Stalled or failed worker.** Analyze its last actions, errors and partial edits first. Where it is still progressing or can resume, revive the same session to run concurrently. For provider errors, turn limits or a true stall, redelegate only the unfinished work in a fresh session with revised paths, constraints and evidence. A wake-up does not grant new write scope or override a read-only request.
- **Handoff.** A final report states `{status, owned_files, dispatch, gate_check, tdd_proof}`: actual edited paths, specific observations, proposed test names and unresolved gaps. Use `[]` for read-only work and `null` for checks not run.
- **Proportional validation and commits.** [§8](#8-proportional-validation) and [§6](#6-git-commits-and-releases) still apply. Format and run scoped checks on settled files only; a passing exit with zero matches, an ignored case or a missing target is not a pass.
- Use the [migration cycle and coordinator runbook](.agents/skills/anima-wave-parity/SKILL.md). No outside advisor, recurring automation or publication is required for a wave. Carry work through validation and distinguish a verified slice from full replacement.
