---
name: anima-wave-parity
description: >-
  Run one local Rust wave: baseline, dispatch, consult framework and upstream AIRI, integrate, reconcile JSONL ledger rows, run scoped checks and inspect Rune PNGs. Reconcile one pending Flutter-to-Rune parity case from docs/rune-test-parity.jsonl: bounded regression or existing witness, PORTED/CHANGED classification, coordinator-only verification, metadata, independent combined review and authorized selective local commit. Consult known test-environment failures before re-debugging a flake: stage-tamagotchi typecheck:node env-red and the stage-tamagotchi vs stage-web build typecheck asymmetry; never fabricate receipts or call an env block a code regression.
---

# Wave execution: cycle and coordinator checks

The [delegation protocol](../../../AGENTS.md#11-direct-delegation) owns authority and
ownership; this skill owns the cycle and the coordinator commands. Run from the
repository root. Workers supply evidence and proposed targets; only the
coordinator executes the checks below, after writers release their files. A wave
improves retained behavior in one local Rust app; it does not certify a platform
or authorize a release.

## 1. Establish a behavior baseline

Read [the migration contract](../../../AGENTS.md#12-repository-and-dependency-direction), the relevant
[project skills](../../../docs/project-specialized-skills.md) and the
[feature checklist](../../../docs/feature-parity-checklist.md). Start with a user
action and observable result. Trace the old Flutter feature and the Rust code it
called; keep validation, privacy, persistence, failure handling and ordering.
Identify which parts are only transport or obsolete UI structure. Do not
reimplement those in Rune.

Map each retained behavior to its Rune action, typed runtime operation, domain
owner, expected outcome and existing witness. A setting without a consumer is
not a feature. Classify claims as evidenced, actionable gap, decision needed or
blocked. Keep conflicting evidence visible. Preserve original case identities;
do not turn a missing witness into a retirement.

## 2. Partition and dispatch

The coordinator freezes one evidence set for the wave: base revision,
working-file digests, risk IDs and named test targets. Publish its hash with an
ownership matrix. Assign each complete vertical slice to one worker where
possible. Explicitly list editable paths, read-only dependencies, required edge
cases and the other affected workers. Align the union of assignments with the
intended scope, including files already modified in the working tree. No
concurrent writers on the same file.

Spawn workers directly with self-contained briefs and fan out independent
workstreams concurrently. Workers edit only; the coordinator owns shared records
and the final join, and assigns each shared file to one writer. No delegated
checks or formatting.

Keep the ownership matrix, frozen evidence and hashes, worker transcript
references, decision records and command outputs under
`~/.cache/7n1m4/<wave>/`, outside the checkout. Preserve pre-existing edits; a
report is a claim, not proof. Stall recovery follows
[direct delegation](../../../AGENTS.md#11-direct-delegation): analyze last actions
and partial edits, then revive or redelegate unfinished work in a fresh session.
Before implementation dispatch, freeze the base revision, path digests and the
live matrix. Send a matrix revision to the remaining active owners and the new
owner before a transfer; a stalled owner's acknowledgement is not required.

## 3. Resolve differences directly

Two consultations are mandatory before guessing or deciding.

- **Consult the framework**: check the pinned Rune tree at commit
  `080b6271e3f0d3e15b2d7c0a718265217a6a8084` and the actual framework
  implementation for uncertain APIs, rendering, input, lifecycle and layout
  behavior, using the anchors in the
  [infra library references skill](../anima-infra-roadmap/SKILL.md).
- **Consult upstream AIRI**: check the approved upstream AIRI Vue revision
  `e4874f8f8ac9860989603f1d9c50fb84931270bb` for feature
  parity and UI layout or design fidelity, as described in the
  [upstream research skill](../anima-infra-roadmap/SKILL.md).

Route each question directly to the worker holding the relevant source anchors
with the smallest open question, and record the answer in the existing wave
pack, not a separate approval queue.

Send affected workers the exact case, anchors and failure mode. Distinguish a
missing native behavior from a deliberate constraint: for example, a preview
must not adopt a production profile, and an unavailable provider is not an empty
successful result. Resolve a shared design by agreement with the coordinator;
if workers disagree, the coordinator decides and records the options, resolution
and affected files. Never resolve away a safety boundary, the user's direction
or a required product decision.

For authorized repairs, send a confirmed failure directly to the file's named
writer, waking the existing session if necessary. Keep the trigger, proposed
outcome, replies and any objection in the same record. Do not spawn a duplicate
writer.

A shared contract or ownership change needs a versioned update. Stop the
previous writer first and notify all affected owners. Continue work elsewhere.

## 4. Integrate and demonstrate behavior

Use the handoff fields in
[AGENTS.md](../../../AGENTS.md#11-direct-delegation). Reconcile actual paths, the
specific failure being prevented, callers, assertions and open risks. Preserve
unverified and missing items. Correct rejected work with bounded assignments
instead of repeatedly dispatching the entire sweep.

Once all edits settle, the coordinator formats the changed Rust files, runs the
selected checks and inspects relevant Rune PNGs. Verify failure, cancellation and
stale-state paths as well as success. Reconcile exact test names and results
against the behavior claims. Keep visual evidence, automated assertions and
manual device evidence separate.

### Scoped Rust checks

Use the workspace's pinned Rune dependencies. On the Linux development host:

```sh
export CARGO_INCREMENTAL=0 AWS_LC_SYS_USE_SYSTEM=0 TMPDIR=/tmp
export RUSTFLAGS='-C debuginfo=0 -C link-arg=-fuse-ld=lld'
```

Select targets for the change and its callers. For example, for composer
behavior:

```sh
cargo test --locked -p anima-runtime --test composer --test chat
cargo test --locked -p anima-app --features ui-test --test chat --test chat-legacy-f
```

For formatting, use `rustfmt --edition 2024 --config skip_children=true --check`
followed by the owned edition-2024 files. Never format another writer's modules
incidentally. Confirm that the expected names actually ran. A passing exit with
zero matches, an ignored case or a missing target is not a pass. Keep only the
latest result per package, target and fully qualified name. Do not add retries
to totals.

### Inspect a Rune PNG without driving the desktop

Use Rune's own offscreen scene entry point, not a screenshot of the user's
desktop. The `ui-test` feature enables fixture profiles in
`apps/anima/src/lib.rs`. Start with `--list-scenes` or put `--scene` first; the
app rejects a scene without an output.

```sh
out=$(mktemp -d)
cargo run --locked -p anima-app --features ui-test --bin anima -- --list-scenes
RUNE_CPU_FIRST=only cargo run --locked -p anima-app --features ui-test --bin anima -- \
  --scene settings --size 900x700 --scale 1 --settle \
  --snap "$out/settings.png" --tree "$out/settings.json"
```

Inspect the PNG itself for clipping, contrast, overlays and readable controls.
Compare the corresponding tree for labels and state. Use a narrow size for
compact layouts. A tree is not pixels; a zero-time `--settle` pass does not
guarantee asynchronous model, audio or provider readiness. CPU rendering is for
eligible scenes only. A fixture cannot prove device presentation, input behavior
or startup latency. **Live E2E is manual only**, on the user's existing Wayland
compositor with a disposable profile, never through scripted input or a live
automation harness.

For a compact layout, use `--scene phone --size 390x844`; for tablet reflow use
`--scene tablet --size 1024x740`. Resizing the desktop scene alone does not
select the mobile fixture. To vary the system inputs, add `--theme dark` or
`--theme light`, `--text-scale 1.25`, or `--prefer reduce-motion,increase-contrast`
after the scene name. Check `dark_system`, `text_scale` and `reduced_motion` in
the tree. An explicit app theme can still produce the same pixels for both
system themes.

These fields report the requested system preferences. `--text-scale` alone does
not enlarge the app's Kit labels. Compare actual label sizes or pixels before
claiming a scaling result. Inspect the tree's `warnings` and check the outer
edges of the actions against the **padded** composer: a button can fit the
viewport but still clip inside a pane.

Request CPU rendering with the environment variable above, not a `--cpu` flag.
Check stderr for layout warnings, degraded effects and backend changes. Use
`RUNE_CPU_FIRST=off` for a separate GPU comparison; neither setting proves
hardware acceleration or display presentation. Keep the viewport, scale, fonts,
assets and revision fixed when comparing captures.

Choose the capture boundary deliberately:

- **Whole scene**: use `--snap` with `--tree` above. For async fixtures install a
  bounded `App::settle_ready` predicate. A file can be written on timeout:
  require `settle.ready` and reject `settle.timedOut` when using a predicate.
  Without a predicate, the `settle` object may be absent. Check the intended
  state separately: `model-ready` needs `stage-model-frame` and visible pixels,
  not a loading or error panel.
- **One keyed component**: in an isolated Rune fixture, complete layout with
  `rt.frame(0.0)` and call `rt.capture_subtree_pixels(key)`, then
  `pixels.to_png()`. Handle both results. This is a transparent CPU rendering of
  that subtree, not proof of sibling overlap, ancestor clipping or native GPU
  composition.
- **A rendered frame**: `Tx::capture_frame` and `Tx::capture_frame_rect` deliver
  a later rendered frame or a capture error; `FramePixels::to_png()` returns an
  `Option`. A semantic frame alone cannot complete the callback. For offline GPU
  readback, `App::headless_stepper` provides `step_and_read_rgba()` and frame
  timings. None of these proves presentation on a display.

### Ledger reconciliation

- For ledger edits, compare
  `python3 -B scripts/check-rune-parity.py --audit --compare "$baseline"` with
  the pinned pre-edit JSONL file in `baseline`. This checks the audit, not the
  replacement tests. Require an exact source-risk match, named test discovery
  and an observed passing assertion before credit.
- Match rows by `(original.file, original.name)` to the exact physical JSONL
  line. Never use source-file line numbers as the identity.
- If a credited witness covers the wrong outcome, preserve its original and
  audit. Replace it only with an observed match and a reason, or remove `target`
  and `coverage`, return the case to `pending` and append a reason to
  `corrections`. Keep that history on later re-credit. Record changed source
  under `current` with a reason; this is separate from the credit decision. Use
  both complete Flutter machine logs for `--check-baseline`.
- Do not double-count the same test as coverage for two rows; no duplicate test
  coverage.
- Classify **CHANGED** when the intent is adapted rather than ported, and record
  the open gap explicitly. An open gap stays open: ledger row 11624 (at-rest
  secret protection) is an OPEN GAP because the store keeps literal `api_key`
  JSON and no encryption exists. Do not mark it VERIFIED.

### Evidence, preflight and handoff

- For compatibility changes, preserve the relevant
  [legacy checks](../../../AGENTS.md#8-proportional-validation). New native code
  does not depend on the legacy transport. Also follow
  [§6](../../../AGENTS.md#6-git-commits-and-releases) for commits and
  [§8](../../../AGENTS.md#8-proportional-validation) for proportional validation.
- Keep each observation exact to its named target, frame and revision; do not
  extrapolate across other tests, frames or captures. At closeout, record every
  workstream as accepted or as a named blocked disposition.
- Before an authorized commit, run one preflight comparing the approved base,
  paths, hunks, hashes and commit count with the selected units, including the
  large-file ledger unit. Fail closed before committing on any mismatch. Verify
  the receipt after commit; stop and escalate on discrepancy, with no extra
  commit or amend.
- Store exit codes, failures, genuine blockers and observed outcomes. Record
  live-device checks separately. Do not commit or publish as part of
  verification. Keep visual evidence, automated assertions and manual device
  evidence separate in the wave pack.

## 5. Close the scope, not the migration

Record the evidence and unresolved decisions in the wave pack. Update the
product checklist only for substantiated changes. State what was tested, what
was blocked and which decisions remain. Do not schedule unattended work,
publish, remove the legacy implementation or alter installed profiles as a side
effect. The
[cutover gates](../../../AGENTS.md#16-cutover-and-release-gates) govern full
replacement.

## Evidence notes

Keep a short durable fallback entry here in the wave's evidence notes (tested behavior, blocked items, remaining decisions) rather than a separate loop log.

Environment flakes: consult the [test-environment skill](../anima-wave-parity/SKILL.md)
before re-debugging.

## Merged from anima-single-case-parity-reconciliation

## Reconcile one application outcome

Work one case through the gates below. Flutter remains shipping. Preserve legacy
code, fixtures and cutover obligations; this workflow authorizes neither deletion
nor push. Read-only assignments remain read-only until exact write paths are granted.

### 1. Select and trace

Read current [AGENTS.md](../../../AGENTS.md), `skill://anima-parity-gap-triage`,
the matching domain skill (for ACP, [ACP integration](../anima-mcp-acp-integration/SKILL.md)),
and the actual [case ledger](../../../docs/rune-test-parity.jsonl). Exclude protected
rows **5556/6700/5713**, accepted rows and outcomes already credited elsewhere,
unless explicitly reopened.

Select **one pending row**. Recover its exact original digest, input, risk,
expectations and original Flutter/source test. Trace its real Rune action into
the typed runtime owner and inspect existing assertions. Separate an
existing-behavior characterization/assertion gap from genuinely missing behavior.
Related domain tests do not replace a transport codec assertion.

**Done:** identify the user consequence, production anchors, existing witness or
smallest missing assertion, likely paths, primary package/binary/name and caller
blast radius. Keep unproved cases pending; obtain decisions before implementing
material behavior changes.

### 2. Agree the contract

- **PORTED:** the retained outcome is preserved. Native local identities may
  replace remote identifiers only when the adaptation is documented and reviewed;
  never fabricate or expose remote IDs to mimic an old label.
- **CHANGED:** presentation or behavior is consciously adapted and not equivalent.
  State both the old and new outcomes and obtain agreement before writing.
- An existing-behavior regression is not a production repair. Record no observed
  RED when none exists. Static compile defects and test races are not production RED.

**Done:** reviewers can distinguish preserved assertions, deliberate adaptations
and remaining gaps. No invented fallback, wire shim or legacy presentation requirement.

### 3. Freeze scope before granting a writer

The coordinator records exact HEAD, a clean index, existing work, source/ledger
hashes, all original objects and protected raw records. Preserve unrelated work;
never clean the tree to manufacture a baseline. Use a private, access-restricted
evidence root under `~/.cache/7n1m4/<wave>/`; exclude credentials and real user data.

Grant one writer per exact path. Usually own one test file with bounded fixture
or helper changes. Production/API changes require concrete evidence and a renewed
grant; avoid a new framework. Preserve prior accepted assertions.

**Done:** frozen baseline, candidate contract, exclusive paths, protected-record
comparison, evidence location and exact acceptance parents are recorded.

### 4. Build the narrow witness

Prefer a meaningful existing consumer; add a parent only for the missing edge.
For ACP, reuse a test-owned external agent and real public Start, confirmation,
Prompt and Reject/Allow actions. For other domains use the equivalent real consumer.

Assert consequences, not injected view state or a fake echo:

- Record the actual external payload and validate the response against the
  captured request and exact offered option. The fixture validates approval or
  denial **before** emitting its completion. Agent-controlled terminal completion
  is fixture behavior, not a universal guarantee that Reject completes a turn.
- Assert local session/owner context and exact labels inside the keyed card in
  accessibility and active RenderTree descendants (`!exiting && !flying`), not
  merely somewhere on screen. Use existing readability helpers; geometry is not
  pixel or Wayland evidence.
- Check supplied private/raw canaries in both public outputs. Claim configuration
  secrecy only when a configuration canary was actually supplied and checked.
- Verify the intended card and authoritative queue reconcile, the correct owner
  remains selected, and no unintended request is answered or agent respawned.
- On success, stop/drain owned work, Quit, observe profile lock release, child
  lifetime-lock release and PID reap, then clean reopen; do not claim panic-path
  cleanup unless explicitly exercised.

Use bounded `until`/completion gates, not sleeps or scheduling assumptions. An
intermediate subprocess log read must wait for complete newline-terminated
records; local card removal alone does not prove the child finished logging.
`json!` cannot index an array literal inline: bind the value first, then index it.
Request-keyed cards imply no arrival-order guarantee. Keep native controls;
do not re-add legacy queue markers or labels just to match old text.

**Done:** one new primary parent earns only the selected row; regression parents
protect callers without earning extra rows. No broad duplicate coverage.

### 5. Review source, then verify once through the coordinator

Obtain separate focused **SPEC** and **Standards** source reviews. Repair blockers
and release every writer before gates. Only the coordinator formats owned Rust
with the crate edition and `skip_children=true`, runs exact affected parents, and
runs strict affected-target Clippy (`--no-deps -- -D warnings`). Use Cargo
`--offline --locked`, isolated test-owned resources and serial execution.

Use the repository environment:

```text
CARGO_INCREMENTAL=0
RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"
AWS_LC_SYS_USE_SYSTEM=0
TMPDIR=/tmp
```

Bound each coordinator-owned process tree to 90 seconds. On unexpected failure
or timeout, stop; record it as unaccepted, diagnose before retrying, and cancel/
reap only owned processes. Retain pre-repair failures rather than relabeling them.
Count distinct `(package, binary, exact name)` parents, with one observed pass
each; zero matches, fixture-entry-only success and compile-only runs earn no pass.

**Done:** reviewed source is frozen to hashes with exact passing receipts and a
separate strict Clippy receipt. Evidence states characterization versus repair.

### 6. Reconcile metadata in the same slice

After green receipts and an explicit metadata grant, update only the selected
row's allowed status, target, coverage/reason. Preserve every original object and
digest, frozen audit fields unless separately authorized, and all nonselected/
protected raw records. Update `docs/feature-parity-checklist.md` snapshot/counters
with concise user-facing wording and append the loop-log outcome at
the wave's evidence notes in this skill.

Preserve modes and endings: ledger **0600**, checklist **no final LF**, loop log
**final LF**. Validate feature/status totals and the frozen denominator; use no
historical counts as constants. The coordinator runs
`scripts/check-rune-parity.py --audit` and `--compare` using its current documented
arguments and frozen baseline. Record their output as metadata validation, not
replacement test execution or application parity proof.

**Done:** exactly one row reconciled, counts agree, originals/protected records
match and both metadata audits are accepted.

### 7. Review the exact selective draft, then request commit authority

Create a **fresh** `commit.draft(agents="*")`, then call `only()` with the exact
approved paths. Prove its serialized selected diff matches the frozen candidate,
including complete postimages, modes and LF endings. Match the whole-ledger
capture contract, not just the changed row. Abort empty, partial or default-agent
captures; never compensate through manual staging.

Two separate independent reviewers, **SPEC** and **Standards**, review this exact
draft/candidate together with source-bound receipts and metadata. A source review
is not a substitute. Changes invalidate the draft and affected review evidence.
Only after both accept, obtain a **separate explicit local commit grant**.

Commit exact approved paths through the selective commit API. Verify the intended
parent, committed blobs/modes/endings and clean index. No push, amend,
reset/restore/clean/stash, manual staging or hook bypass.

**Done:** the reviewed candidate, selective draft and authorized local commit are
identical; unrelated work remains untouched.

### 8. Close with bounded evidence

Report commit hash, exact scope, distinct test receipts, Clippy, metadata audits,
updated counts and limitations separately. After edits rerun only invalidated
checks; preserve green execution evidence across docs-only changes when its
recorded source binding remains exact.

Scoped witnesses establish no pixel/Wayland, real-provider/device, all-platform,
whole-suite or cutover proof. State remaining gaps honestly; preserve the shipping
Flutter path and stop without pushing.


## Merged from anima-test-env

## Known test-environment failures

Consult this list before re-debugging a flake. Each entry: symptom,
disposition, last seen. One ledger only. Environment-blocked failures are never
"fixed" by fabricating receipts or by editing the check to pass.

### 1. `stage-tamagotchi` `typecheck:node` env-red (pre-existing)

- **Symptom:** `pnpm -F @proj-anima/stage-tamagotchi typecheck:node`
  (`hutch pm exec -- tsc --noEmit -p tsconfig.node.json --composite false`) is
  environment-red for pre-existing reasons; not a regression gate.
- **Reproduction:** `pnpm -F @proj-anima/stage-tamagotchi typecheck:node`.
- **Disposition:** Do not treat red as regression. Check whether changed files
  appear in its errors rather than failing the whole run.
- **Source:** `apps/stage-tamagotchi/package.json` (`"typecheck:node"` script).

### 2. Build typecheck asymmetry: `stage-tamagotchi` vs `stage-web`

- **Symptom:** `stage-tamagotchi` build includes typechecking; `stage-web` build
  does not. Full-build verification catches type errors for tamagotchi but not
  for stage-web.
- **Disposition:** For stage-web changes, always run
  `pnpm -F @proj-anima/stage-ui typecheck` explicitly; do not rely on build. For
  stage-tamagotchi, build suffices but `typecheck:node` remains env-red
  (entry 1).
- **Source:** [AGENTS.md](../../../AGENTS.md#8-proportional-validation)
  proportional validation.

### Dropped entries

The former `cards_crud` viewport scroll flake, the `sm audit` / audit-packet
`.wave0` receipt block and the Flutter `.wave0` recovery command belong to
retired trees (`apps/flutter`, `.wave0/`, `scripts/sm.mjs`) that no longer exist
in this Rust app. Do not resurrect them; if a similar block reappears, record a
fresh entry with its own symptom and disposition. Never fabricate a missing
receipt to satisfy an invariant.

