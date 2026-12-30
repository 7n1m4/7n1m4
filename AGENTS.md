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
- **Every single-case parity reconciliation or slice from `docs/rune-test-parity.jsonl` must follow [anima-single-case-parity-reconciliation](./.agents/skills/anima-single-case-parity-reconciliation/SKILL.md) end to end**, alongside its domain skill, including coordinator-only verification, metadata, independent combined reviews and separate local-commit authorization gates.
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
- For UI review, inspect a Rune scene PNG and its tree using the [runbook](docs/agents/hillclimb-runbook.md). These are in-process renders. **Live E2E is manual only**, on the user's existing Wayland compositor, with a disposable profile. No scripted live driver, input injection, global desktop captures or replacement compositor. Report unverified device, timing and visual claims explicitly.
- Check the [test ledger](docs/rune-test-parity.jsonl) with `python3 -B scripts/check-rune-parity.py --audit`. An audit does not run named witnesses or prove parity. Compare against the pinned pre-change ledger for mapping changes and execute the exact target names. Keep unproven cases pending.
- On this Linux workstation use `CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"`, `AWS_LC_SYS_USE_SYSTEM=0`, `TMPDIR=/tmp`. Format only owned Rust files. For docs/skill edits validate links, frontmatter, paths and catalog coverage, not application behavior.
- Legacy-only changes still require their existing checks. For wire changes run `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`, `cargo test -p anima-channel --locked --test golden_fixtures`, then `flutter test test/golden_fixtures_test.dart` from `apps/flutter`. Preserve the Dart coverage ratchet, analysis and plugin checks for their own surfaces, not as proof of native behavior.
- Consult `docs/autonomous-parity/test-env-issues.md` for known environment failures before re-debugging. Separate blockers, pre-existing failures and missed tests from passes.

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

## 11. Peer-led execution

One coordinator organizes the work. Use **up to 10 `task` lane leads by default**, with an override of **up to 50 leads** for genuinely independent work. Leads are equal engineering peers. Each lead may delegate to **up to 20 `smol` workers only**, with **200 workers total** across all lanes. These are ceilings, not quotas. Before scaling, check capacity, publish the extra disjoint assignments and keep existing ownership intact. Respect lower host/provider limits. No recursive delegation below workers. Where the host restricts dispatch, the coordinator launches the lead's requested workers on their behalf and counts them against that lane, not a second pool.

### Roles and ownership

- The coordinator owns architecture, shared acceptance criteria, the ownership matrix and decisions record. Limit direct edits to docs and skills by default. Delegate application, test, script and configuration edits to the appropriate lead, including fixes found during integration. Assign shared implementation files to one named owner, not to every affected lead. The coordinator alone formats, verifies, reconciles evidence and handles authorized local commits. This operational responsibility gives no extra vote.
- Leads design and implement complete vertical slices, including relevant tests. They choose local details without waiting for central approval. Use `smol` only for bounded supporting research or explicitly assigned, exclusive mechanical edits, not architecture verdicts. No delegated agent runs checks, formatters, builds, Git operations or live E2E.
- Assign one writer per file, including helpers and tests. Named dependencies are read-only unless owned; targeted project reads need no permission. No lead edits a file while a worker owns it. Transfer only after the old writer stops, with an explicit matrix revision. Preserve unrelated and pre-existing changes.
- Batch independent work concurrently, including review. Resolve real prerequisites first; do not queue independent lanes behind each other. Avoid routine status chatter. Respond to blockers and continue unaffected work.
- **Vibe routing:** In Vibe mode, route design, implementation requiring judgment, diagnosis and independent review to `good` (GPT Astra); use `fast` (DeepSeek Flash) for bounded lookups, mechanical edits and evidence collection. Escalate judgment calls to `good`.
- Check dependency concentration before expanding. If one lead is both the shared-file writer and the integration point for several unrelated lifetimes, move complete responsibilities to peers at existing module boundaries. Keep one integration owner for each shared file. Prefer fewer well-defined contracts to more agents or message traffic.

### Consult the framework and interaction leads

- For a broad Rune sweep, name a Rune framework lead and an AIRI interaction lead in the shared roster. Give peers their actual `agent://` addresses, source revisions and evidence paths. These are working peers, not approval gates. A message to a parked peer can reopen the same session; do not start a second investigator just to repeat a completed lookup.
- **Ask the Rune lead early** about unfamiliar or version-sensitive behavior, especially focus and IME, layout, accessibility, async invalidation, cancellation, rendering, capture and window lifecycle. Send the intended user action, local path, observed symptom and smallest open question. Ask again when a failed assertion or PNG contradicts the first answer. The lead answers the requester directly with a pinned source path, applicable API, constraints and a way to observe the result. Prefer this over guessing from another toolkit or a newer Rune branch.
- **Ask the AIRI lead about interaction design**: entry point, visible controls, state transitions, Back/cancel and narrow layouts. Separate what the public UI showed from cloned-source findings and the approved comparison revision. Map the interaction to an actual Rune view and typed operation; do not adopt the web stack or treat the public deployment as a pinned build.
- Keep both specialists reachable through integration and visual acceptance. For a blocking question, request acknowledgement and track the answer or open risk on the card: a delivered or queued message is not an answer. Continue independent work. If unavailable, consult pinned source directly and record the remaining uncertainty; do not guess or stall unrelated lanes. Advice does not replace peer review, verification or an equal vote on a disputed design.

### Horizontal Kanban

The ownership matrix doubles as the shared board. **One card represents one observable outcome**, not one agent, file or test count. Use the existing wave pack for durable state, not a second tracker. Each card has a stable ID, desired outcome, owner and peers, editable paths, dependencies, acceptance cases, current state, next action and evidence links. Attach decisions and dissent to the affected cards.

**Contract readiness is local, not a wave-wide barrier.** Before writing interdependent pieces, affected peers agree directly on the typed interface, owner, consumer, identity and lifetime, cancellation/late-result behavior and observable failure case. Record the decision once on the card. Notify consumers when it changes. Independent work proceeds immediately.

**Pair each port with a Flutter reduction.** While one peer ports the next native behavior, another traces an already verified outcome through Flutter navigation, registrations, tests, assets and release consumers. Remove duplicate implementations and dead branches. If a reachable regression or shipping surface still needs the behavior, isolate the smallest retained code under `apps/flutter/lib/legacy/` without forwarders. Record the surviving consumer and its removal gate. A move alone is not a retirement; keep the original assertions and distribution obligations intact.

**Architecture reviews use the same board throughout.** Assign each shared boundary to a full `task` peer with no editable paths. Challenge contracts early with the adjacent peer. During implementation trace the action through production consumers, including new files absent from the Git diff. Before integration inspect the released paths, not just the proposed design. After a failure challenge the correction against the original trigger. Record the evidence, response or open question and whether it blocks the checkpoint or only cutover. Review leads have equal votes; a review is not a verified fix.

**Static self-review precedes release.** Each writer checks the actual changed surface for required API docs, obvious lint and borrowing errors, affected callers, stale operations, failure recovery and an assertion that would catch the user-visible defect. Identify what is not proved. This is a read-through, not permission to run checks.

**Review the proposed commit separately.** For a multi-slice checkpoint, dedicate a read-only lead to the combined changes, including new files, cross-slice behavior and the evidence claimed in the ledger. Return blockers to the responsible writers and review the corrections. The coordinator verifies the released selection, excludes unrelated work and commits only when authorized. A local commit does not authorize a push.

**Hand off directly.** On an authorized repair, a review lead may wake the assigned implementer at `agent://<name>` with the card ID, failing sequence, source anchors and expected outcome. The implementer answers on that card, consults affected peers and returns the repair for independent review. Do not wait for the coordinator to relay messages. A wake-up does not grant new write scope, permit edits during verification or override a review-only request. If ownership changes, record the current writer’s release (or confirmed termination under the stall rule) and the new assignment before editing.

| State | Who moves it and why |
| --- | --- |
| Ready | Any peer can propose a scoped, independently useful card. It becomes pullable when acceptance, dependencies and exclusive file ownership are clear. |
| In progress | A lead pulls the card, announces ownership to affected peers and works within its paths. One active implementation card per lead; finish or unblock before starting more. |
| Peer review | The owner hands off the change and evidence. An independent peer checks the outcome, failure paths and interactions, then returns concrete findings or recommends verification. |
| Blocked | Anyone can flag a specific dependency, conflict or unanswered choice. Name the unblock condition, responsible peer and return state. Release idle writes explicitly before another card takes them. |
| Verify | The coordinator batches the released work, formats and runs scoped checks. A failure reopens the same card with the exact failure and returns it to its owner, not to a second concurrent writer. |
| Done | The coordinator records matching evidence and reconciles the card against the ledger. A report, vote, timeout or planned test cannot substitute for a result. Missing required platform evidence stays blocked. |

Prefer helping an existing card over creating a duplicate. Leads negotiate sequencing and dependencies directly, share evidence asynchronously and may propose a split or mutual handoff. The coordinator records agreed moves and prevents overlap; routine work does not queue for central sign-off. Keep unblocked cards moving during discussion. Expand beyond the default only when capacity permits and independent **Ready** work cannot fit in current lanes. Never exceed the 50-lead ceiling.

**Continuous execution.** While wave N verifies, plan N+1. Launch each independent card as soon as its scope, owners and inputs are frozen; immediately plan the next wave. Start independent review on each handoff and return findings to its owner as they arrive. Block only the affected work. Never idle or poll while authorized implementation, planning, review, evidence or recovery work is ready. When none remains, record the unblock condition rather than inventing work. Respect capacity, single writers and coordinator-only checks on settled inputs. Isolate or serialize overlapping inputs and serialize selective commits.

### Horizontal decisions and voting

1. For a shared dependency, discrepancy or competing design, contact affected peers directly (`agent://<name>`). Give the case, source anchors, impact, options and recommendation. Share relevant evidence, not the entire transcript. Prefer agreement; local details do not need a ballot.
2. When opinions differ, name the affected participants and options before voting. **Each affected lead, worker (including reviewers) and participating coordinator has one equal vote.** Record a reason with each choice. No proxy, weighted vote, coordinator veto, casting vote or extra voters recruited after the question opens. A read-only worker without a messaging channel can return its vote in its handoff.
3. Give every named participant an opportunity to vote. Record votes and explicit abstentions by ID. Silence is not consent. A majority of eligible participants decides a reversible, in-scope technical question. Record the result, minority concerns and evidence once and notify the affected lanes. Do not block unrelated work.
4. A tie, missing majority or unresolved tradeoff goes to the user with a concise recommendation. Votes cannot override user intent, safety, privacy, licensing, platform constraints or authorization. Material product changes, destructive actions and changes to externally relied-on contracts require the appropriate decision before implementation. The coordinator records agreed internal contracts and ownership transfers; do not present unilateral decisions as votes.

### Stalled-agent recovery

**Kill → analyze → redelegate.** A missed progress deadline, a loop, a hung tool or a dead session can confirm a stall. Elapsed time, a progressing job, a completed handoff or known backoff alone cannot.

**Treat provider errors, including turn limits, as transient infrastructure failures, not task verdicts.** For a failed or stalled session, including a reviewer, follow these steps instead of nudging or resuming it. Respect rate-limit backoff.

1. **Kill** only the stuck agent. Preserve its transcript. Confirm the agent and any outstanding writes have stopped before recording termination as release. If uncertain, block the transfer.
2. **Analyze** the last actions, errors, partial edits and evidence against the original acceptance criteria. Check late findings against the actual candidate. Record the likely cause (or unknown), verified progress and remaining gap on the card.
3. **Redelegate** only unfinished work. Revise the ownership matrix first. Give a different qualified agent **in a fresh session** the same card, exact paths, constraints, acceptance criteria, evidence, revised approach and deadline. A replacement reviewer must be independent, read-only and give a fresh verdict. Bound attempts. If backoff or capacity blocks reassignment, record the unblock condition, continue other work and redelegate in a fresh session when it clears. Never count attempts as completions.

### Evidence, recovery and acceptance

- For a sweep, freeze the relevant source revision plus dirty-file digests, behavior IDs, actual Rune actions, runtime owners, consumers and named witnesses before dispatch. Include old callers/handlers only where needed to recover behavior. Store the hash, slices, roster, versioned matrix, rulings, ballots and receipts under `~/.cache/7n1m4/<wave>/`, outside Git. Never store secrets. Keep `AGENTS.md`, `docs/agents/` and shared ledgers under one coordinator writer.
- Record agent ID, role, lead, paths, dispatch time, soft/hard deadlines and transcript reference. For stalls and provider errors, follow the recovery procedure above.
- A final handoff contains `{status, owned_files, dispatch, gate_check, tdd_proof}`. Report actual edited paths, specific observations, proposed test names, unresolved gaps and relevant votes. Use `[]` for read-only work and `null` for checks not run. The coordinator records observed test evidence separately. Unclear evidence goes back for a specific correction, not automatic approval.
- Reconcile ownership and handoffs against actual changes. Confirm each credited assertion addresses its source risk; names, stubs, a passing unrelated test, or a wrapper without a user action do not count. No deletion based solely on a zero-reference search: check dynamic use, exports, tests, resources and release consumers. No legacy retirement until the [cutover gates](ARCHITECTURE.md#cutover-and-release-gates) are met.
- Report actual completions separately from launches and failures. Concurrency claims require a single timestamped runtime snapshot, excluding idle agents, services and the coordinator. Never infer concurrency by adding snapshots or counting late receipts.
- **Closeout is a gate.** Reconcile every card with its owners, exact passing witnesses, visual evidence where applicable, limitations and pending cases. Preserve earlier handoffs when a repair arrives. Compare ledger edits to the frozen inventory, audit them and record the outcome in the existing wave pack. Move accepted cards to Done and identify the owner and unblock condition of every remaining Blocked card. Never call a wave complete with missing accounting, unresolved acceptance or cards left in Verify. Report first-pass defects separately from retries; do not rank peers by message or test volume.
- Use the [migration cycle](docs/agents/hillclimb-cycle.md) and [coordinator runbook](docs/agents/hillclimb-runbook.md). No outside advisor, recurring automation or publication is required for a wave. Carry work through validation and clearly distinguish a verified slice from full replacement.
