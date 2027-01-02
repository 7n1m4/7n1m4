---
name: anima-infra-roadmap
description: >-
  Reconcile the anomalyco/Rune revision, Cargo workspace features, lockfile and native package consumers for anima-app and anima-runtime, and assess proposed features and upstream AIRI interaction patterns against the local Rust/Rune app. Trace retained behavior, compare pinned sources read-only, distinguish missing evidence from retirement and scope a selective port.
---

# Dependencies of the local Rust app

Follow [AGENTS.md](../../../AGENTS.md) and the [dependency direction](../../../AGENTS.md#12-repository-and-dependency-direction).
`apps/anima` owns Rune views and hosts. `crates/anima-runtime` uses `rune-audio`
for media, not the Rune UI. Reuse existing core and store types or neutral
`crates/anima-types` values. Workspace membership is **not** a dependency edge:
`anima-daemon` and `anima-channel` remain reference consumers, not app libraries.
Do not bridge through a client, socket, embedded Flutter or generic JSON dispatch.

## Reconcile before changing a pin

1. Read root `Cargo.toml` (`resolver = "2"`, `[workspace.dependencies]`) and the
   consuming manifest. Identify normal, build, development and target-specific
   dependencies. Compare the resolved package, source and feature graph with
   `Cargo.lock`; a declared range is not an installed version.
2. `rune`, `rune-kit` and `rune-audio` come from **anomalyco/rune** at
   `080b6271e3f0d3e15b2d7c0a718265217a6a8084`, not the crates.io scripting
   language. `scripts/package-anima-macos.sh` and `scripts/package-anima-ios.sh`
   check that exact source via offline locked Cargo metadata. A pin change is a
   cross-target decision, not a local override. Do not bypass an offline mismatch.
3. Check **effective features**, not just imports. Root `rune` disables defaults
   and selects native file dialogs, text editing, accessibility, media and Wayland
   features explicitly. `rune-kit` selects markdown and menu. `reqwest` also
   disables defaults and selects `rustls-tls`; `image` lists codecs without
   disabling defaults. `cpal = "=0.16.0"` is exact. Check feature unification,
   duplicate native libraries, TLS behavior and target toolchains before a bump.
4. For authorized changes, let Cargo resolve a focused manifest edit. Review all
   changed sources and transitive packages; never hand-edit a lockfile or patch a
   cache. Check headers, attribution, redistributability and native notices. Do
   not fetch a proprietary engine or imply a purged engine still ships in
   preview packages.

### Avatar engine pins

- VRM (glTF 2.0, 3D) is in-tree in `crates/anima-render/src/vrm` and needs no
  external engine pin.
- Inochi2D (`.inp`/`.inx`) is **pure-Rust** `inox2d` from
  `https://github.com/Inochi2D/inox2d`, pinned by exact rev
  `d4dd9dd7f16b775042cbda44370570abf9a8cf81` (workspace dependency,
  BSD-2-Clause). It is a parser + deformer only: no `inox2d-opengl`, no custom
  fork. A rev change is a cross-target decision; the BSD-2-Clause attribution
  is mirrored in the `INOCHI2D_NOTICE` literal in `apps/anima/src/settings.rs`.
- Tachie portraits are layered PNGs composed by `anima-render`; no pin.
- Live2D/Cubism, Spine and MMD/PMX/VMD are purged from active Rust/Rune code,
  manifests and the lockfile: there is no Cubism SDK, no Spine C++ vendor tree
  and no D runtime/GC. Do not reintroduce them, do not restore
  `third-party/spine-runtimes`, and do not restore root `THIRD_PARTY_NOTICES.md`
  or root `LICENSES/`. `scripts/package-anima-{macos,ios}.sh` keep their
  `Cubism|Live2D` guards as explicit prohibitions. Never run
  `scripts/anima_notices.py` as a gate (it hard-fails on those intentionally
  absent root files).
- The public wire contract is frozen: `BackendKind::Vrm = 0`,
  `BackendKind::Inochi2D = 4`, 1–3 stay reserved; `CatalogFormat { Vrm,
  Inochi2d }`, `ModelKind { Vrm, Inochi2d, Tachie }`. A dependency change must
  not renumber discriminants or silently misroute legacy saved configs.

## Consult the framework before guessing

Consultation is mandatory before guessing or deciding. Send the component,
interaction, feature set, observed mismatch and smallest open question directly
to the coordinator or the assigned worker, with no separate lead tier. Check the answer against the
[pinned tree](https://github.com/anomalyco/rune/tree/080b6271e3f0d3e15b2d7c0a718265217a6a8084),
not the latest gallery. The paths below are relative to that tree.

| Question | Where to look | What matters in Anima |
| --- | --- | --- |
| Why is a result missing or stale? | [AppHandle](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-host/src/app/handle.rs#L257-L272) | `AppHandle::update` runs the handoff on the UI thread. Do heavy work before it, recheck request identity inside it and never rely on a closed host to finish a durable write. |
| Why does a narrow control row clip? | [Viewport](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-el/src/runtime/cx/window.rs#L220-L281) and the [UI guide](../anima-settings-ui/SKILL.md) | Apply safe insets once. Use `flex_wrap()` for child controls, `wrap()` for text. Inspect stderr as well as pixels. |
| Who owns Enter, Escape and focus? | [Key handling](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-runtime/src/runtime/input/keys.rs#L127-L151) | Let composition finish before shortcuts. Keep one keyed editor and one submit policy. Assert focus on the actual input, not its surrounding field. |
| Which chat rows can change? | [Virtual rows](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-el/src/el/virtual_rows/builders.rs#L47-L103) | Key by message identity, not index. Paging older history changes the prefix; it is not append-only. Offscreen rows may be unmounted. |
| Does the platform guarantee cleanup? | [Quit requests](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-host/src/app/quit_request.rs#L145-L191), `ANDROID.md`, `IOS.md` | User-requested close can be deferred. OS termination need not wait. Keep drafts durable before exit; closing a shared window does not imply a final shutdown. |
| Is the avatar actually presented? | [Presentation timing](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-present/src/timing/presented.rs#L67-L133) | A captured frame is not scanout. Match the correct window and frame sequence to a real presentation timestamp. See the [PNG workflow](../anima-wave-parity/SKILL.md). |

## Coordinator evidence

Inspect the production graph separately from `ui-test`. For example, from root:

```sh
cargo tree --locked -p anima-app --no-default-features -e normal,build
cargo tree --locked -p anima-runtime -e features
cargo test --locked -p anima-app --features ui-test --test data
```

The last target exercises the Rune file-handle boundary; select an affected
consumer instead for unrelated pins. A target-specific graph or build covers
only that platform. Compare the actual local packaging recipe in
[anima-release-packaging-deploy](../anima-release-packaging-deploy/SKILL.md)
and [AGENTS.md §16](../../../AGENTS.md#16-cutover-and-release-gates)
before claiming package support. Existing Flutter manifests describe the old
renderer only; its libraries are not Rust replacement dependencies.

For wording and durable links use [the prose guide](references/prose.md).

## Merged from anima-roadmap-upstream-research

## Research a capability, not a stack

Start with `apps/anima` → `crates/anima-runtime` → existing core/store behavior.
[AGENTS.md](../../../AGENTS.md#12-repository-and-dependency-direction) defines the local single-process goal;
[AGENTS.md](../../../AGENTS.md) governs research, ownership and changes. Research
does not itself authorize implementation, a dependency bump or a shared ledger edit.

### Build a local evidence chain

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

### Compare a pinned reference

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

### Consult upstream before parity or UI decisions

Upstream consultation on feature parity and UI is an essential step, owned
directly by the coordinator or the assigned worker with no separate lead tier.
The coordinator manages the shared comparison. For an authorized review,
use an isolated browser against the [official web app](https://airi.moeru.ai/),
not a user tab or an automated driver for native Anima. Keep the source clone
separate from this repository. Record three distinct identities: the approved
comparison revision, the observed clone commit and the deployment if known.
Do not assign the clone's revision to an unversioned public page.

For each actionable difference, share the entry point, visible control, result,
Back or cancellation behavior, viewport, screenshot and matching source path.
Label routes seen only in source. Stop before supplying credentials, authorizing
devices or modifying a real account. Use a public skip or cancel action where
available, not injected state. Send the evidence directly to the coordinator,
and ask the framework-anchor question to the coordinator or the assigned worker
when a pinned primitive must preserve the interaction. Keep answers in the
existing comparison record. A design comparison is not a parity witness.

#### Useful interaction comparisons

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
  retired by the [provider policy](../../../AGENTS.md#13-product-boundaries-security-and-licensing), not a parity gap.
- **Source-only differences:** the pinned [chat interruption logic](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/packages/stage-layouts/src/composables/use-chat-interruption.ts#L44-L80)
  can interrupt and send a replacement; [model selection](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/packages/stage-pages/src/pages/settings/modules/consciousness.vue#L44-L58)
  can trigger discovery. Keep native Stop separate from sending a draft and
  **Find models** separate from editing or saving an account. Neither change
  is an incidental layout port.

For the transfer example, coordinator checks are `cargo test --locked -p anima-app --features ui-test --test data`
and `cargo test --locked -p anima-runtime --test transfer`. Neither proves native
dialog behavior across platforms. See [verification](../anima-codebase-verification/SKILL.md)
for feature versus final gates. Live E2E is manual only; do not add a harness.

