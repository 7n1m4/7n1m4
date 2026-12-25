# Rune migration cycle

Use the [peer protocol](../../AGENTS.md#11-peer-led-execution) for authority, voting and team limits. The [runbook](hillclimb-runbook.md) covers coordinator commands. A wave improves retained behavior in one local Rust app; it does not certify a platform or authorize a release.

## 1. Establish a behavior baseline

Read [the migration contract](../../ARCHITECTURE.md), the relevant [project skills](../project-specialized-skills.md) and the [feature checklist](../feature-parity-checklist.md). Start with a user action and observable result. Trace the old Flutter feature and the Rust code it called; keep validation, privacy, persistence, failure handling and ordering. Identify which parts are only transport or obsolete UI structure. Do not reimplement those in Rune.

Map each retained behavior to its Rune action, typed runtime operation, domain owner, expected outcome and existing witness. A setting without a consumer is not a feature. Classify claims as evidenced, actionable gap, decision needed or blocked. Keep conflicting evidence visible. Preserve original case identities; do not turn a missing witness into a retirement.

## 2. Partition and dispatch

The coordinator freezes one evidence set for the wave, including the base revision, working-file digests, risk IDs and named test targets. Publish its hash with an ownership matrix. Assign the complete vertical slice to one lead where possible. Explicitly list editable paths, read-only dependencies, required edge cases and the other affected leads. Align the union of assignments with the intended scope, including files already modified in the working tree. No concurrent writers on the same file.

Use the [horizontal Kanban board](../../AGENTS.md#horizontal-kanban) in that matrix for implementation and review. Launch independent lanes together. For architecture reviews, pair `task` leads across a boundary, such as a Rune action and the runtime that owns its cancellation. They exchange evidence directly and record disagreements on the card. Use `smol` workers only for bounded supporting research or exclusive mechanical tasks, not architecture verdicts. The coordinator owns shared records and the final join; assign each shared code file to one implementation lead. No delegated checks or formatting.

## 3. Resolve differences horizontally

For uncertain APIs and interaction patterns, use the [consultation protocol](../../AGENTS.md#consult-the-framework-and-interaction-leads). Send questions directly to the framework or interaction lead. Record relevant source anchors or observed actions on the existing card, not a separate approval queue.

Send the affected peers the exact case, anchors and failure mode. Distinguish a missing native behavior from a deliberate constraint: for example, a preview must not adopt a production profile, and an unavailable provider is not an empty successful result. Resolve a shared design by agreement or the [equal-vote process](../../AGENTS.md#horizontal-decisions-and-voting). Record the options, eligible voters, votes, dissent, resolution and affected files. A read-only role does not reduce voting rights. Do not count a proposal, silence or a worker's return status as a vote.

For authorized repairs, send a confirmed failure directly to the card's named implementer, waking their existing session if necessary. Keep the trigger, proposed outcome, replies and any objection on the same card. Do not spawn a duplicate owner or use the coordinator as a message relay.

A shared contract or ownership change needs a versioned update. Stop the previous writer first and notify all affected owners. Continue work elsewhere. Never vote away a safety boundary, the user's direction or a required product decision.

## 4. Integrate and demonstrate behavior

Use the handoff fields in [AGENTS.md](../../AGENTS.md#evidence-recovery-and-acceptance). Reconcile actual paths, the specific failure being prevented, callers, assertions and open risks. Preserve unverified and missing items. Correct rejected work with bounded assignments instead of repeatedly dispatching the entire sweep.

Once all edits settle, the coordinator formats the changed Rust files, runs the selected checks and inspects relevant Rune PNGs. Verify failure, cancellation and stale-state paths as well as success. Reconcile exact test names and results against the behavior claims. Keep visual evidence, automated assertions and manual device evidence separate.

## 5. Close the scope, not the migration

Record the evidence and unresolved decisions in the wave pack. Update the product checklist only for substantiated changes. State what was tested, what was blocked and which decisions remain. Do not schedule unattended work, publish, remove the legacy implementation or alter installed profiles as a side effect. The [cutover gates](../../ARCHITECTURE.md#cutover-and-release-gates) govern full replacement.
