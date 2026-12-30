---
name: anima-single-case-parity-reconciliation
description: >-
  Reconcile one pending Flutter-to-Rune parity case from docs/rune-test-parity.jsonl:
  bounded regression or existing witness, PORTED/CHANGED classification,
  coordinator-only verification, metadata, independent combined review and
  authorized selective local commit. Use anima-parity-gap-triage for broader
  wave planning.
---

# Reconcile one application outcome

Work one case through the gates below. Flutter remains shipping. Preserve legacy
code, fixtures and cutover obligations; this workflow authorizes neither deletion
nor push. Read-only assignments remain read-only until exact write paths are granted.

## 1. Select and trace

Read current [AGENTS.md](../../../AGENTS.md), `skill://anima-parity-gap-triage`,
the matching domain skill (for ACP, [ACP integration](../airi-acp-integration/SKILL.md)),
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

## 2. Agree the contract

- **PORTED:** the retained outcome is preserved. Native local identities may
  replace remote identifiers only when the adaptation is documented and reviewed;
  never fabricate or expose remote IDs to mimic an old label.
- **CHANGED:** presentation or behavior is consciously adapted and not equivalent.
  State both the old and new outcomes and obtain agreement before writing.
- An existing-behavior regression is not a production repair. Record no observed
  RED when none exists. Static compile defects and test races are not production RED.

**Done:** reviewers can distinguish preserved assertions, deliberate adaptations
and remaining gaps. No invented fallback, wire shim or legacy presentation requirement.

## 3. Freeze scope before granting a writer

The coordinator records exact HEAD, a clean index, existing work, source/ledger
hashes, all original objects and protected raw records. Preserve unrelated work;
never clean the tree to manufacture a baseline. Use a private, access-restricted
evidence root under `~/.cache/7n1m4/<wave>/`; exclude credentials and real user data.

Grant one writer per exact path. Usually own one test file with bounded fixture
or helper changes. Production/API changes require concrete evidence and a renewed
grant; avoid a new framework. Preserve prior accepted assertions.

**Done:** frozen baseline, candidate contract, exclusive paths, protected-record
comparison, evidence location and exact acceptance parents are recorded.

## 4. Build the narrow witness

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

## 5. Review source, then verify once through the coordinator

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

## 6. Reconcile metadata in the same slice

After green receipts and an explicit metadata grant, update only the selected
row's allowed status, target, coverage/reason. Preserve every original object and
digest, frozen audit fields unless separately authorized, and all nonselected/
protected raw records. Update `docs/feature-parity-checklist.md` snapshot/counters
with concise user-facing wording and append the loop-log outcome at
`docs/autonomous-parity/parity-loop-log.md`.

Preserve modes and endings: ledger **0600**, checklist **no final LF**, loop log
**final LF**. Validate feature/status totals and the frozen denominator; use no
historical counts as constants. The coordinator runs
`scripts/check-rune-parity.py --audit` and `--compare` using its current documented
arguments and frozen baseline. Record their output as metadata validation, not
replacement test execution or application parity proof.

**Done:** exactly one row reconciled, counts agree, originals/protected records
match and both metadata audits are accepted.

## 7. Review the exact selective draft, then request commit authority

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

## 8. Close with bounded evidence

Report commit hash, exact scope, distinct test receipts, Clippy, metadata audits,
updated counts and limitations separately. After edits rerun only invalidated
checks; preserve green execution evidence across docs-only changes when its
recorded source binding remains exact.

Scoped witnesses establish no pixel/Wayland, real-provider/device, all-platform,
whole-suite or cutover proof. State remaining gaps honestly; preserve the shipping
Flutter path and stop without pushing.
