---
name: airi-infra-library-references
description: >-
  Reconcile the anomalyco/Rune revision, Cargo workspace features, lockfile and
  native package consumers for anima-app and anima-runtime. Use the prose
  reference for accurate user-facing and migration language.
---

# Dependencies of the local Rust app

Follow [AGENTS.md](../../../AGENTS.md) and the [dependency direction](../../../ARCHITECTURE.md).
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
   not fetch Cubism Core or imply optional engines ship in preview packages.

## Ask a Rune peer before guessing

Use the [consultation protocol](../../../AGENTS.md#consult-the-framework-and-interaction-leads).
Send the component, interaction, feature set, observed mismatch and relevant
state owner directly to the framework lead. Check the answer against the
[pinned tree](https://github.com/anomalyco/rune/tree/080b6271e3f0d3e15b2d7c0a718265217a6a8084),
not the latest gallery. The paths below are relative to that tree.

| Question | Where to look | What matters in Anima |
| --- | --- | --- |
| Why is a result missing or stale? | [AppHandle](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-host/src/app/handle.rs#L257-L272) | `AppHandle::update` runs the handoff on the UI thread. Do heavy work before it, recheck request identity inside it and never rely on a closed host to finish a durable write. |
| Why does a narrow control row clip? | [Viewport](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-el/src/runtime/cx/window.rs#L220-L281) and the [UI guide](../airi-ui-design-conventions/SKILL.md) | Apply safe insets once. Use `flex_wrap()` for child controls, `wrap()` for text. Inspect stderr as well as pixels. |
| Who owns Enter, Escape and focus? | [Key handling](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-runtime/src/runtime/input/keys.rs#L127-L151) | Let composition finish before shortcuts. Keep one keyed editor and one submit policy. Assert focus on the actual input, not its surrounding field. |
| Which chat rows can change? | [Virtual rows](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-el/src/el/virtual_rows/builders.rs#L47-L103) | Key by message identity, not index. Paging older history changes the prefix; it is not append-only. Offscreen rows may be unmounted. |
| Does the platform guarantee cleanup? | [Quit requests](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-host/src/app/quit_request.rs#L145-L191), `ANDROID.md`, `IOS.md` | User-requested close can be deferred. OS termination need not wait. Keep drafts durable before exit; closing a shared window does not imply a final shutdown. |
| Is the avatar actually presented? | [Presentation timing](https://github.com/anomalyco/rune/blob/080b6271e3f0d3e15b2d7c0a718265217a6a8084/crates/rune-present/src/timing/presented.rs#L67-L133) | A captured frame is not scanout. Match the correct window and frame sequence to a real presentation timestamp. See the [PNG runbook](../../../docs/agents/hillclimb-runbook.md). |

## Coordinator evidence

Inspect the production graph separately from `ui-test`. For example, from root:

```sh
cargo tree --locked -p anima-app --no-default-features -e normal,build
cargo tree --locked -p anima-runtime -e features
cargo test --locked -p anima-app --features ui-test --test data
```

The last target exercises the Rune file-handle boundary; select an affected
consumer instead for unrelated pins. A target-specific graph or build covers
only that platform. Compare the actual [preview workflow](../../../.github/workflows/build-anima-native.yml)
before claiming package support. Existing Flutter manifests describe the old
renderer only; its libraries are not Rust replacement dependencies.

For wording and durable links use [the prose guide](references/prose.md).
