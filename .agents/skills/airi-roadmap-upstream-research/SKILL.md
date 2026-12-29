---
name: airi-roadmap-upstream-research
description: >-
  Assess proposed features and upstream AIRI interaction patterns against the
  local Rust/Rune app. Trace retained behavior, compare pinned sources read-only,
  distinguish missing evidence from retirement and scope a selective port.
---

# Research a capability, not a stack

Start with `apps/anima` → `crates/anima-runtime` → existing core/store behavior.
[ARCHITECTURE.md](../../../ARCHITECTURE.md) defines the local single-process goal;
[AGENTS.md](../../../AGENTS.md) governs research, ownership and changes. Research
does not itself authorize implementation, a dependency bump or a shared ledger edit.

## Build a local evidence chain

1. State the user action and expected outcome, including cancellation, permission
   denial, failure and persistence. Check `docs/feature-parity-checklist.md` and
   `docs/rune-test-parity.jsonl` for recorded scope. A proposal, an audited row or
   a passing helper test is not a shipped capability.
2. Trace the surviving Flutter screen and backend behavior as a **reference**.
   Separate the interaction from transport mechanics. For example,
   `apps/flutter/lib/features/data/data_screen.dart` reviews a ZIP before applying
   it. Retain that decision and its privacy limits, not the base64 envelope.
3. Find the actual Rune control, typed operation, state owner and observable
   result. Example: `apps/anima/src/data.rs` → `prepare_import` →
   `RuntimeHandle::inspect_vault` in `crates/anima-runtime/src/transfer.rs` →
   explicit confirmation → `apply_vault` → `commit_archive` in
   `crates/anima-core/src/vault.rs`. Check which domains are really applied.
   `not_applied` is not a completed restore.
4. Report the missing link by target: unimplemented, implemented but unverified,
   blocked by a prerequisite, or transport/toolkit-only retirement with a reason.
   Distinguish a design decision from a bug. Include source anchors, the smallest
   candidate change, tradeoffs and the assertion that would refute the claim.

## Compare a pinned reference

- [moeru-ai/airi at the approved Vue revision](https://github.com/moeru-ai/airi/tree/e4874f8f8ac9860989603f1d9c50fb84931270bb)
  is a reference for human interaction and composition, not a renderer to embed.
  [anomalyco/Rune](https://github.com/anomalyco/rune/tree/080b6271e3f0d3e15b2d7c0a718265217a6a8084)
  supplies the native toolkit; reconcile the root `Cargo.toml` before assuming
  current upstream APIs apply. Name the compared revision and actual path.
- Use authorized read-only sources. Do not assume an `upstream` remote, change
  remotes, push, merge or rebase as part of research. Respect a local-only task.
- Transfer the useful behavior, not an IPC protocol, second state owner, WebView,
  remote sync or silent download. Preserve explicit consent, redaction, data
  formats, attribution and third-party distribution constraints. Unavailable
  licensed models or device capabilities must remain visible as such.

## Share a browser observation with the right peer

Use the [consultation protocol](../../../AGENTS.md#consult-the-framework-and-interaction-leads).
The AIRI interaction lead owns the shared comparison. For an authorized review,
use an isolated browser against the [official web app](https://airi.moeru.ai/),
not a user tab or an automated driver for native Anima. Keep the source clone
separate from this repository. Record three distinct identities: the approved
comparison revision, the observed clone commit and the deployment if known.
Do not assign the clone's revision to an unversioned public page.

For each actionable difference, share the entry point, visible control, result,
Back or cancellation behavior, viewport, screenshot and matching source path.
Label routes seen only in source. Stop before supplying credentials, authorizing
devices or modifying a real account. Use a public skip or cancel action where
available, not injected state. Send the evidence directly to the owning lead;
ask the Rune peer which pinned primitive can preserve the interaction. Keep
answers on the existing card. A design comparison is not a parity witness.

### Useful interaction comparisons

The guest [web app](https://airi.moeru.ai/) identified itself as Web 0.17.1,
`main` at `277ec3fc2f`, matching the prefix of the [observed source tip](https://github.com/moeru-ai/airi/tree/277ec3fc2fe3f494eac7cc03c4e0ec82b55c629d).
It is not the approved comparison pin. Recheck these behaviors after an update.

- **History and Back:** at 1440 CSS px, **Chats** replaced the conversation
  in place; Escape focused the conversation group. At 390 CSS px it opened a
  drawer; Escape returned to **Chats**. Keep the active session, unsent draft
  and reader position independent of this panel. Avoid opening the keyboard
  merely because the drawer closed.
- **Onboarding and recovery:** the guest could continue after a model failure
  and dismiss the provider chooser with Escape. Selection did not prove a
  visible character. In Rune keep explicit **Setup Later**, a recoverable
  model error and navigation even when no model can render.
- **Voice:** narrow Hearing pointed to **Add → Voice call** instead of showing
  the desktop continuous-listening controls. Do not infer microphone consent,
  provider readiness or a two-way call from visible controls. Gemini Live is
  retired by the [provider policy](../../../ARCHITECTURE.md), not a parity gap.
- **Source-only differences:** the pinned [chat interruption logic](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/packages/stage-layouts/src/composables/use-chat-interruption.ts#L44-L80)
  can interrupt and send a replacement; [model selection](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/packages/stage-pages/src/pages/settings/modules/consciousness.vue#L44-L58)
  can trigger discovery. Keep native Stop separate from sending a draft and
  **Find models** separate from editing or saving an account. Neither change
  is an incidental layout port.

For the transfer example, coordinator checks are `cargo test --locked -p anima-app --features ui-test --test data`
and `cargo test --locked -p anima-runtime --test transfer`. Neither proves native
dialog behavior across platforms. See [verification](../airi-codebase-verification/SKILL.md)
for feature versus final gates. Live E2E is manual only; do not add a harness.
