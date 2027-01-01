# Agent Operating Guidelines

## 0. The Pivot: one Rust application with Rune views

Anima's approved destination is **one local Rust application per device**. `apps/anima` owns the Rune host and views; `crates/anima-runtime` owns typed profile-scoped orchestration; existing domain crates own persistence and reusable behavior. Flutter and the daemon remain regression/reference implementations only while the migration is incomplete. They are not a second runtime, a permanent client-server architecture, or a fallback embedded in the Rune app.

- Treat [§12–§18](#12-repository-and-dependency-direction) as the current migration contract and [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md) as the behavior ledger. A Rune action is not complete because a Rust type, a Flutter action, or a test exists: require a real `apps/anima` view action backed by `anima-runtime` and an observed/automated scoped assertion.
- The dependency direction is `apps/anima` → `anima-runtime` → `anima-core`/`anima-store`/reusable engines. Use direct typed Rust calls, shared decoded values and typed invalidations. Do not add internal WebSocket, D-Bus, loopback, JSON command, method-name dispatch, browser or Flutter-plugin seams.
- Keep the legacy daemon/channel trust gates, authenticated transport, secret projections and Flutter conformance checks intact until their consumers retire. Legacy protocol code is a compatibility/reference surface, not an invitation to add new Rune verbs or transport adapters.
- Preserve profile ownership, migration backups, authorization, tool allowlists, opt-in sensing, cancellation, native rendering licenses and user data. Missing providers, models, permissions or devices are explicit unavailable states; never silently fall back to another writer or temporary profile.
- Canonical sources are this file ([§12–§18](#12-repository-and-dependency-direction)), [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md), [`docs/data-catalog.md`](./docs/data-catalog.md), [`docs/rosetta-stone.md`](./docs/rosetta-stone.md), and the code. Legacy gateway designs remain historical until their last consumer retires.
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
- Use `thiserror` for library crates (`anima-core`, `anima-channel`, etc.); reserve `anyhow` for binary entry points. `anima-core::lib.rs` currently uses `anyhow::Result` — legacy debt, not a pattern to copy into new modules.
- Target `#![deny(clippy::unwrap_used)]` in `anima-core`. Until the attribute can be enabled, production code must have no `unwrap`/`expect` on untrusted input; tests may use them. Panics in a worker must never take down the character brain.
- File new source with the correct SPDX header ([§13](#13-product-boundaries-security-and-licensing)). Match the nearest pattern in `apps/anima` for Rune views and hosts and `crates/` for runtime and domain work. Do not port the transport into the app.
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
Durable decisions and constraints belong in this file ([§12–§18](#12-repository-and-dependency-direction) for the migration contract), the relevant `.agents/skills/*/SKILL.md`, `docs/feature-parity-checklist.md`, `docs/rune-test-parity.jsonl`, or the wave's evidence notes in the anima-wave-parity skill — no external memory service or recall/retain ceremony.

## 11. Direct delegation

One coordinator organizes the work and spawns workers directly. No intermediate lead tier, fixed worker ceilings or worker-count hierarchy beyond host limits.

- **Self-contained briefs.** Give each worker the goal, exact editable paths, read-only dependencies, acceptance cases and relevant source anchors. One persistent session per workstream; a worker never delegates further.
- **One writer per exact path.** Concurrent workers never share a file. Named dependencies are read-only unless owned; targeted project reads need no permission. Preserve unrelated and pre-existing changes. Conflicts go to the coordinator, not a vote.
- **Workers edit only.** No worker runs checks, formatters, builds, Git operations or live E2E. The coordinator alone formats, verifies, reconciles evidence, updates shared records and makes authorized local commits. A local commit does not authorize a push.
- **Verify claims by reading.** Inspect each touched file and its callers against the brief; a worker's report is a claim, not proof. Unclear evidence goes back for a specific correction. No deletion based solely on a zero-reference search: check dynamic use, exports, tests, resources and release consumers. No legacy retirement until the [cutover gates](#16-cutover-and-release-gates) are met.
- **Async-first.** Fan out independent workstreams concurrently and consume results as they arrive. Never block on a worker while other work is ready. Resolve real prerequisites first; never queue independent workstreams behind each other. Block only the affected work.
- **Consult the framework before you guess.** Before assuming a Rune API or behavior, read the pinned Rune tree at commit 080b6271e3f0d3e15b2d7c0a718265217a6a8084 and say which path you checked; route questions directly to the coordinator or the named owner, with no lead tier or vote.
- **Consult upstream AIRI before parity or UI claims.** Check the approved upstream AIRI Vue revision e4874f8f8ac9860989603f1d9c50fb84931270bb and record unverified differences as gaps, not parity; record the answer in the existing wave pack, not a separate approval queue.
- **Stalled or failed worker.** Analyze its last actions, errors and partial edits first. Where it is still progressing or can resume, revive the same session to run concurrently. For provider errors, turn limits or a true stall, redelegate only the unfinished work in a fresh session with revised paths, constraints and evidence. A wake-up does not grant new write scope or override a read-only request.
- **Handoff.** A final report states `{status, owned_files, dispatch, gate_check, tdd_proof}`: actual edited paths, specific observations, proposed test names and unresolved gaps. Use `[]` for read-only work and `null` for checks not run.
- **Proportional validation and commits.** [§8](#8-proportional-validation) and [§6](#6-git-commits-and-releases) still apply. Format and run scoped checks on settled files only; a passing exit with zero matches, an ignored case or a missing target is not a pass.
- **Implementation guidelines.** Follow [§7](#7-implementation-conventions) for `thiserror`/`anyhow`, no production `unwrap`/`expect`, SPDX headers and matching the nearest view or crate pattern. Record substantiated behavior changes in the parity checklist; an audit alone cannot establish parity.
- Use the [migration cycle and coordinator runbook](.agents/skills/anima-wave-parity/SKILL.md). No outside advisor, recurring automation or publication is required for a wave. Carry work through validation and distinguish a verified slice from full replacement.

## 12. Repository and dependency direction

Binding migration contract for the local app. This is the intended direction, not a claim that every capability has moved.

```text
apps/anima/                    # anima-app: binary anima, shared library anima_app; Rune views/hosts
        │                      # also links anima-render directly as an rlib
        ▼
crates/anima-runtime/          # typed services; rune-audio for decoding, no Rune UI
        ▼
crates/anima-core/             # domain behavior and SettingsSection/CharacterCard
crates/anima-store/            # SQLite repositories and authoritative stored values
crates/anima-{llm,speech,stt,render,mcp,acp,...}/  # existing reusable libraries
crates/anima-types/            # shared values without another neutral owner
```

- Register new packages in the existing root workspace; no second repository or client package. Move portable orchestration from daemon services **and gateway closures** domain by domain, retaining validation, transactions, scope, ordering, cancellation, permissions and error semantics. Keep the legacy host consuming shared behavior during coexistence, not a fork. Break `anima-core → anima-channel` by moving shared values to neutral ownership; the new app/runtime must not depend on `anima-daemon`, `anima-channel`, the Flutter plugin or a browser stack. Leave transport adaptation and authorization in the legacy host until retirement.
- Use existing `StoredSession`, `StoredMessage`, memory rows, `CardMetadata`, `CharacterCard`, `SettingsSection`, `CoreEvent`, `ChatEvent` and `ChatProvider` directly for their existing meanings. No duplicate UI domain models, re-export shims, generic JSON command bus, method-name dispatch or internal base64 media. Shared decoded bytes can use `Arc<[u8]>`; JSON/encoding belongs at storage, import/export, extensible-document and third-party boundaries. Views receive sanitized projections for secret-bearing records and never DB handles. Focus, selection, layout, unsaved edits and revision-keyed caches are view state, not another domain reducer.
- **Existing stack retained during migration:** `apps/flutter`, `packages/flutter_anima_render`, `crates/anima-daemon` and `crates/anima-channel` remain the regression/default path until the [cutover gates](#16-cutover-and-release-gates) pass. [The gateway protocol skill](./.agents/skills/anima-gateway-websocket-protocol/SKILL.md) documents that baseline and its history, not a mandate to recreate its transport. Older `airi-protocol`/`airi-core`/`flutter-client` template aliases are not new crate names.

## 13. Product boundaries, security and licensing

**Approved migration contract, not a claim of shipped parity.** At baseline `dd22d8a3a5464ece82f954a0d4b7d5b56bfcb70c`, Flutter and the separate Rust daemon/gateway remain the default implementation and regression reference; no Rune renderer exists there. Existing gateway trust gates and Flutter checks remain mandatory until their implementations retire. Record actual capability owners, view actions, evidence and per-target status in [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md); preserve historical designs rather than presenting planned work as shipped.

- **One product process, one local profile owner per device.** The approved replacement is one Rust application using [anomalyco/Rune at `080b6271e3f0d3e15b2d7c0a718265217a6a8084`](https://github.com/anomalyco/rune/tree/080b6271e3f0d3e15b2d7c0a718265217a6a8084), not the unrelated scripting crate. Pin every Rune git dependency to that revision. Target native Wayland Linux, macOS, Windows, Android and iOS from the same runtime and views, with minimal native host glue.
- **AIRI compatibility by default.** Treat [upstream AIRI’s Vue layouts at `e4874f8f8ac9860989603f1d9c50fb84931270bb`](https://github.com/moeru-ai/airi/tree/e4874f8f8ac9860989603f1d9c50fb84931270bb) as the GUI specification. Match screen hierarchy, navigation, control grouping, responsive layouts and interaction flows in native Rust/Rune. Target full compatibility with AIRI’s user-visible behavior and supported data formats. Keep Anima features additive: use the nearest upstream pattern without replacing familiar actions or breaking round trips. Preserve retained Anima behavior explicitly; never silently discard existing features. Preserve native responsiveness and local privacy boundaries; Vue is a read-only reference, not a runtime dependency.
- **Provider compatibility exception.** Retain local engines and services, and remote inference through OpenAI-compatible APIs. Judge each operation by its protocol, not a vendor or model name: OpenRouter audio over Chat Completions qualifies. Gemini Live, proprietary remote adapters and their proxy routes (including MiMo TTS) are retired, not parity gaps. Preserve existing profile data and account identities. An unavailable selection requires an explicit new choice; never repurpose its credentials or silently route the request elsewhere.
- **No Anima-internal IPC.** No listener, socket, loopback RPC, D-Bus control service, pairing, child runtime, single-instance forwarding, inspector server, remote control or WebView — including between windows, rendering and speech. Use direct typed Rust calls, modules, threads and in-process native libraries. Do not invoke the daemon bootstrap or embed Flutter as a fallback. Rune is a separately selectable preview until cutover; Flutter remains the default and regression oracle in the meantime, not a permanent sole-renderer rule.
- **External boundaries remain explicit.** Outbound provider APIs, opt-in third-party MCP/ACP programs, Piper, optional eSpeak and OS facilities such as Wayland, portals and audio are permitted, but none is a required Anima component or startup dependency. Missing permission, bus, plugin, model or program disables the affected capability with an actionable state, not startup. Godot and the Capacitor runtime remain retired; pinned Vue sources are design references only.
- **Independent device data.** Preserve existing manual secret-free transfers only; no automatic discovery, upload, sync, desktop control or implicit migration from a previously paired device. First launch offers local setup or explicit import. Do not present an empty local transcript as a successful remote migration.
- **Security survives removal of the transport.** Explicit user actions replace remote action gates, never a global `allowActions` bypass. Preserve settings whitelists, redacted projections, write-only credentials, masked-field preservation, destructive-action confirmation, tool allowlists and permission prompts. No silent downloads, tool execution or default microphone/screen sensing. Cards, models, imports and generated widgets cannot grant authority. Secrets must not appear in view models, logs, events or manual transfers. Keep outbound TLS validation; preserve the old gateway's authentication, authorization, limits and secret projections unchanged for its remaining life ([§18](#18-legacy-clientserver-protocol-anima-channel)).

### Licensing (strict)

| Scope | License | Required action |
| --- | --- | --- |
| Anima code and documentation, including new Rust app/runtime code and surviving Flutter code | [MIT](./LICENSE) | Start new source files with `SPDX-License-Identifier: MIT` using the language's comment syntax. Set `license = "MIT"` in each crate manifest. |
| Upstream-derived and other third-party code, assets, fonts, icons and model runtimes | Their original licenses | Preserve headers, attribution and distribution obligations; verify redistribution rights before bundling. Never relicense upstream code or strip notices. See [`LICENSES/`](./LICENSES) and [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md). |
| Golden JSON fixtures | Same license as their source | Regenerate with source changes and commit together; never hand-edit. Keep legacy wire goldens until the last consumer retires and durable file-format samples afterward. |

Keep `packaging/LICENSE.txt` and `packages/flutter_anima_render/LICENSE` identical to the root license, and Flutter's bundled notices/license copies synchronized while that package survives. Native packages must carry required licenses and notices too. Preserve Spine obligations; Live2D remains explicitly unavailable without user-provided Cubism Core. Do not fetch or redistribute that SDK, accept licenses, install, publish or mutate real user profiles/services as development side effects.

## 14. Profile ownership and upgrade safety

Required before adoption.

- The host passes `ProfilePaths { data, support, cache }` to the runtime. Desktop preview requires `--profile <absolute-directory>` with all roots beneath it; reject production roots, symlink escapes and a missing argument. Mobile preview uses a distinct `.preview` identity/sandbox. Tests use temporary roots and injected external access, never ambient credentials, model caches or hardware. Preview and production must never write the same profile concurrently or silently merge data.
- Preserve existing production paths, formats, bundle IDs, signing identities and sandboxes at cutover, not paths derived from the new executable name. Desktop DB/config remain under `dirs::data_dir()/airi-slint`; mobile data remains `support/airi-slint`. Preserve Flutter support/cache mappings, drafts, scenes and model-cache identities; confirm exact old-host paths on disposable installations before adoption. Follow [`docs/data-catalog.md`](./docs/data-catalog.md) for persisted keys. Never scan for profiles, read old server-channel credentials/certificates, reseed on an error or fall back to temporary user data.
- Require the operator to close Flutter and stop/disable old Linux service and D-Bus activation before adoption; explain conflicts without manipulating installed services. Hold an OS-exclusive `std::fs::File::try_lock` on stable `data/anima.lock`, opened read/write without truncation and never unlinked; also hold the legacy Linux PID guard so older daemons respect ownership. Busy, unsupported or ambiguous ownership fails closed; contention offers “Profile already in use”, Retry and Quit, never forwarding or a second writer.
- Read and validate the existing schema version before WAL or migration; unreadable/future schemas are errors (baseline schema: 15), not empty profiles. Preserve existing transactional migrations and SQLite settings. Before first adoption and later upgrades, take a private, verified SQLite backup including WAL contents through the backup API, plus consistent ACP/draft/scene files and absence records. Publish completion atomically; retain the last complete backup and leave originals untouched on failure. These potentially secret-bearing rollback images are excluded from transfer/cloud backup. Rehearse restore on a disposable clone; never auto-restore over newer data or change schema solely for the UI port.

## 15. Startup objective

Process start to **both a first usable character presented and an actual runtime subscription must be <200 ms** on the reference Linux development host. For the planned Rune app, use process-age/launch marks, `App::on_frame_presented` for the first real displayed character, and a timestamp at subscription. Measure a release build in the user's native Wayland session with a provisioned disposable profile and fixed local VRM; report initial and repeat launches separately, including UI-first, subscription and model-ready times. Skeletons, onboarding pages, black captures, unpresented frames and CLI snapshot time do not count. No timing proof is claimed here: instrumentation/presentation timestamps and results remain unverified until observed; a miss or unavailable timestamp blocks cutover, not an invented pass.

Keep model loading, network, audio, inference, indexing and migrations off the interactive-frame path. Open the runtime on a worker; subscribe before reading initial state and reconcile newer invalidations. Heavy services initialize lazily with visible status. A storage failure is an error, never first-run success; an unavailable model is explicit, never a fabricated avatar. Profile actual marks and reuse buffers rather than weakening the launch objective.

## 16. Cutover and release gates

Keep each slice buildable, reversible and separately selectable. Before switching a feature require its retained behavior inventory to have zero pending cases, real runtime ownership and Rune actions, passing scoped tests and observed states; classify intentionally removed transport behavior separately from unsupported/unimplemented features. Preserve legacy checks, wire conformance and Flutter coverage gates during coexistence. Port assertions by behavior, not file/test counts, and measure the Rust coverage baseline independently.

Make Rune the default only after **all five targets** pass native builds/packages, behavior parity, real stage/audio, accessibility/visual review, profile upgrade and rollback rehearsals, and lifecycle/security checks; Linux also requires the launch measurement in [§15](#15-startup-objective). Toolchain, signing, hardware or dependency gaps remain blocked, not emulator or build-only passes. Automated checks stay inside the runtime/production views; live E2E is manual by the operator, on the user's compositor, with no cursor/focus injection, global captures or scripted live harness. Preserve original install identities and record the last working Flutter revision/artifacts. Do not install or publish as part of this migration step.

Retire Flutter, its plugin, the daemon/channel, service/activation packaging and transport-only CI only after zero pending behaviors overall, no legacy-only production capability, relocated durable assets/tests and a verified single-host artifact without internal listeners/services or Flutter/transport dependencies. No fallback feature or shim may bring the old stack back. Preserve historical records and user-owned data/services.

## 17. Runtime ownership, concurrency and service lifetimes

One runtime owns one profile: one `AppCore::new(Database)`, chat service, provider registry and core subscription. The host opens `Runtime::open(ProfilePaths)` on a worker, shares cloneable `RuntimeHandle`s with all windows, and owns async `Runtime::shutdown`. Feature operations are direct async Rust methods with typed errors, not a local server/router or generic request enum. Runtime subscriptions carry typed invalidations, status and cues around existing events, not a second generated model.

1. **One executor off the Rune thread.** The host owns Tokio and the native OS event loop; views perform neither SQLite nor network work. Use blocking workers for SQLite's existing mutex, CPU-heavy audio/model work and native loading. Never `block_on` in Tokio/rendering or hold a lock across `.await`. No new shared mutable character-state mutex or competing owner; use bounded operation queues only where ordering/backpressure needs them.
2. **Cancellation is not queued behind work.** Interrupts bypass inference and queued writes, invalidate the active generation and stop pending speech/capture promptly. Preserve session/message identity and stale-result fencing; old Stop/completion/media must not affect a newer turn. Audio/lip-sync follows real played samples, never elapsed-time fabrication. Lower-priority meters, idle/proactivity and module status must not starve interrupts, text or terminal outcomes.
3. **State is authoritative, events are not history.** Keep ordered text/terminal records lossless with revisioned authoritative snapshots; meters/frames may be latest-only. Subscribe before snapshot, discard duplicates/older revisions and refresh on lag/resume instead of replaying commands. Preserve bounded split-marker parsing and exactly one terminal outcome per accepted turn. Test cancellation, failed generations and every new turn-state transition; do not claim the baseline already implements an explicit state machine.
4. **Windows share services, not lifetimes.** Closing a secondary desktop window does not stop shared work. Last close or Quit rejects new commands, flushes drafts (retain the window for Retry/explicit discard on failure), cancels turns, stops capture, closes external sessions/owned children, denies pending permissions, drains accepted writes, releases renderer handles and stops workers; release profile locks last and exit. No tray/daemon remains. Register shutdown handling before permitting edits.
5. **Mobile durability cannot depend on exit.** Flush on edit/pause, suspend capture/textures, invalidate stale work and rehydrate authoritative state on resume. Rotation/surface loss must not duplicate the runtime, writes or audio owner. Respect OS background/termination limits; test process recreation and permission/interruption paths.

## 18. Legacy client–server protocol (`anima-channel`)

> **Scope: surviving daemon/Flutter only, until retirement.** The following trust gates and wire history remain intact for legacy consumers; none authorizes a listener, D-Bus control service or binary media relay in the new local app. Future-transport proposals below are legacy-scoped, not approved Rune work.

One authenticated WebSocket/wss connection on port **6121**, loopback by default; **wss is mandatory beyond loopback** regardless of the config flag. The gateway config, token regeneration and bind state are controlled over the session D-Bus interface `org.moeru.airi.Daemon1` — never over an untrusted RPC.

### A. Control frames — UTF-8 JSON text

`GatewayClientFrame` / `GatewayServerFrame` in `crates/anima-channel/src/wire.rs` are internally tagged on `type`: `auth`, `module:authenticate`, `ping`/`pong`, `transport:connection:heartbeat`, and `rpc` with `{ action, payload?, id? }`. Replies echo `id` verbatim and carry either `data` or `error`. Server-initiated events use `GatewayEventFrame { topic, rawTopic, data, id? }`; the topic is validated against `EventTopic` (`token.delta`, `emotion.tag`, `lip_sync.rms`, …) and payload shapes are chosen by topic. Control frames carry state transitions, subtitles, module status and interrupt commands (`chat.cancel`); never bulk binary media.

### B. Realtime media frames — binary, when introduced

Audio and viseme data are **client-local today** (`lip_sync.rms` is a JSON event carrying `{ actor_id, level, seq }`). Any future binary media transport must use this compact layout, 20 ms cadence, and no JSON serialization on the hot path:

| Offset | Width | Field | Rule |
| --- | --- | --- | --- |
| 0 | `u8` | packet type | `0x01` = audio + lip-sync frame; unknown types are ignored |
| 1..5 | `u32` BE | `utterance_id` | Clients drop frames where `frame.utterance_id != current_utterance_id` |
| 5 | `u8` | `viseme_id` | `0` closed, `1` A, `2` O, `3` U, `4` E, `5` I |
| 6 | `u8` | `mouth_open` | Normalized amplitude `0..=255` |
| 7..N | bytes | audio payload | Opus or raw PCM 16-bit 24 kHz mono; size bounded by the WS frame cap |

Utterance ids are monotonically increasing per character; an interrupt publishes a new id before any further media frame. Introducing a daemon-side PCM relay requires a new ADR — do not duplicate the client-local audio ownership.

### Protocol invariants

- Every **mutating** verb must be registered through the `gated()` wrapper (local `fn gated` inside `Gateway::renderer_handlers`, `crates/anima-daemon/src/gateway.rs` ~1022): `allowActions: true`, plus `allowRemoteActions: true` beyond loopback. Mutating verbs are denied by default and the denial is tested.
- Read-only verbs may be ungated only when their reply is a scrubbed projection. `settings.get("mcp")` masks `env`/`headers`/`token`; `settings.get("discord")` exposes `hasToken` instead of `token` via `core.discord_settings_get()` (discord branch of the `settings.get` handler in `crates/anima-daemon/src/gateway.rs` ~1361-1368, `crates/anima-core/src/settings.rs`, commit `1bbe6942`). Both are the mandatory precedents: a new credential-bearing section needs the same treatment, and a mask-echo PATCH must preserve the stored secret.
- `wire.rs` defines the protocol. Regenerate `crates/anima-channel/fixtures/golden/` with `cargo run -p anima-channel --example export-golden-fixtures --locked` and commit the fixtures with the wire changes. Conformance — that Rust round-trips the same JSON fixtures the Dart codec parses — is verified with the local scoped checks in [§8](#8-proportional-validation): `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`, `cargo test -p anima-channel --locked --test golden_fixtures`, and `flutter test test/golden_fixtures_test.dart` from `apps/flutter`; there is no conformance workflow file in this tree. Raw `serde_json::Value` verbs are allowed only when no client codegen is needed. Document the choice at the handler.
- Auth tokens, API keys and secret configuration never appear in logs, event payloads, backups or unmasked reads.
