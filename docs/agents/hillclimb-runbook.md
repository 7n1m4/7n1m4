# Coordinator runbook for Rune migration

Use with the [cycle](hillclimb-cycle.md) and [peer protocol](../../AGENTS.md#11-peer-led-execution). Run from the repository root. Leads and workers supply evidence and proposed targets; only the coordinator executes the checks below, after writers have released their files.

## Recovery and coordination

Keep the ownership matrix, frozen evidence and hashes, roster, transcript references, decision records and command outputs under `~/.cache/7n1m4/<wave>/`, outside the checkout. Preserve pre-existing edits. If a lane stalls, send a specific question about the missing deliverable. Inspect the last handoff and partial work before resuming in place or transferring ownership. Do not redispatch a completed lane or count a replacement twice.

For a contested decision, list the options and eligible participants first. Record each peer's choice and supporting source anchor, abstentions, unresolved objections and the outcome. The coordinator publishes the decision, not a separate override. A vote never grants file ownership. Send a matrix revision to the old and new owners before a transfer.

Before implementation dispatch, freeze the base revision, path digests and the live matrix. Consult the named specialist early on version-sensitive cases. Contact the current owner, bind findings and releases to the matrix revision, and supersede obsolete objections only in a later revision.

## Scoped Rust checks

Use the workspace's pinned Rune dependencies. On the Linux development host:

```sh
export CARGO_INCREMENTAL=0 AWS_LC_SYS_USE_SYSTEM=0 TMPDIR=/tmp
export RUSTFLAGS='-C debuginfo=0 -C link-arg=-fuse-ld=lld'
```

Select targets for the change and its callers. For example, for composer behavior:

```sh
cargo test --locked -p anima-runtime --test composer --test chat
cargo test --locked -p anima-app --features ui-test --test chat --test chat-legacy-f
```

For formatting, use `rustfmt --edition 2024 --config skip_children=true --check` followed by the owned edition-2024 files. Never format another writer's modules incidentally. Confirm that the expected names actually ran. A passing exit with zero matches, an ignored case or a missing target is not a pass. Keep only the latest result per package, target and fully qualified name. Do not add retries to totals.

## Inspect a Rune PNG without driving the desktop

Use Rune's own offscreen scene entry point, not a screenshot of the user's desktop. The `ui-test` feature enables fixture profiles in `apps/anima/src/lib.rs`. Start with `--list-scenes` or put `--scene` first; the app rejects a scene without an output.

```sh
out=$(mktemp -d)
cargo run --locked -p anima-app --features ui-test --bin anima -- --list-scenes
RUNE_CPU_FIRST=only cargo run --locked -p anima-app --features ui-test --bin anima -- \
  --scene settings --size 900x700 --scale 1 --settle \
  --snap "$out/settings.png" --tree "$out/settings.json"
```

Inspect the PNG itself for clipping, contrast, overlays and readable controls. Compare the corresponding tree for labels and state. Use a narrow size for compact layouts. A tree is not pixels; a zero-time `--settle` pass does not guarantee asynchronous model, audio or provider readiness. CPU rendering is for eligible scenes only. A fixture cannot prove device presentation, input behavior or startup latency. Live end-to-end testing is by hand on the user's existing Wayland compositor with a disposable profile, never through scripted input or a live automation harness.

For a compact layout, use `--scene phone --size 390x844`; for tablet reflow use `--scene tablet --size 1024x740`. Resizing the desktop scene alone does not select the mobile fixture. To vary the system inputs, add `--theme dark` or `--theme light`, `--text-scale 1.25`, or `--prefer reduce-motion,increase-contrast` after the scene name. Check `dark_system`, `text_scale` and `reduced_motion` in the tree. An explicit app theme can still produce the same pixels for both system themes.

These fields report the requested system preferences. `--text-scale` alone does not enlarge the app’s Kit labels. Compare actual label sizes or pixels before claiming a scaling result. Inspect the tree’s `warnings` and check the outer edges of the actions against the **padded** composer: a button can fit the viewport but still clip inside a pane.

Request CPU rendering with the environment variable above, not a `--cpu` flag. Check stderr for layout warnings, degraded effects and backend changes. Use `RUNE_CPU_FIRST=off` for a separate GPU comparison; neither setting proves hardware acceleration or display presentation. Keep the viewport, scale, fonts, assets and revision fixed when comparing captures.

Choose the capture boundary deliberately:

- **Whole scene**: use `--snap` with `--tree` above. For async fixtures install a bounded `App::settle_ready` predicate. A file can be written on timeout: require `settle.ready` and reject `settle.timedOut` when using a predicate. Without a predicate, the `settle` object may be absent. Check the intended state separately: `model-ready` needs `stage-model-frame` and visible pixels, not a loading or error panel.
- **One keyed component**: in an isolated Rune fixture, complete layout with `rt.frame(0.0)` and call `rt.capture_subtree_pixels(key)`, then `pixels.to_png()`. Handle both results. This is a transparent CPU rendering of that subtree, not proof of sibling overlap, ancestor clipping or native GPU composition.
- **A rendered frame**: `Tx::capture_frame` and `Tx::capture_frame_rect` deliver a later rendered frame or a capture error; `FramePixels::to_png()` returns an `Option`. A semantic frame alone cannot complete the callback. For offline GPU readback, `App::headless_stepper` provides `step_and_read_rgba()` and frame timings. None of these proves presentation on a display.

## Evidence and handoff

- For ledger edits, compare `python3 -B scripts/check-rune-parity.py --audit --compare "$baseline"` with the pinned pre-edit JSONL file in `baseline`. This checks the audit, not the replacement tests. Require an exact source-risk match, named test discovery and an observed passing assertion before credit.
- If a credited witness covers the wrong outcome, preserve its original and audit. Replace it only with an observed match and a reason, or remove `target` and `coverage`, return the case to `pending` and append a reason to `corrections`. Keep that history on later re-credit. Record changed source under `current` with a reason; this is separate from the credit decision. Use both complete Flutter machine logs for `--check-baseline`.
- For compatibility changes, preserve the relevant [legacy checks](../../AGENTS.md#8-proportional-validation). New native code does not depend on the legacy transport.
- Keep each observation exact to its named target, frame and revision; do not extrapolate across other tests, frames or captures. At handoff, leave no card in Verify or stale state: record Done or a named blocked disposition.
- Before an authorized commit, run one preflight comparing the approved base, paths, hunks, hashes and commit count with the selected units, including the large-file ledger unit. Fail closed before committing on any mismatch. Verify the receipt after commit; stop and escalate on discrepancy, with no extra commit or amend.
- Store exit codes, failures, genuine blockers and observed outcomes. Record live-device checks separately. Do not commit or publish as part of verification.
