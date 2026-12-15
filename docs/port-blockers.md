# Port Blockers

This document tracks blockers for the TS→Rust/Flutter port that require user action, licensing, or external assets.

> **Note (2026-12-16):** The TS→Rust/Flutter migration is complete (Rust
> daemon + Flutter UI). The VRM fixture section below is updated to the
> current tracked fixture path; the former `packages/stage-ui/...` VRM path
> was deleted with the TypeScript/Vue tree.

## VRM Fixture Binary Missing (`AvatarSample_A.vrm`)

**Status:** Tests gated with `#[ignore]` (see `crates/anima-render/tests/vrm_*_test.rs`)

**Description:** The tracked VRM test fixture is now at
`apps/flutter/test/fixtures/AvatarSample_A.vrm` (used by
`crates/anima-render/tests/vrm_desktop_integration.rs` and
`crates/anima-render/tests/vrm_generic_contract_test.rs` via
`CARGO_MANIFEST_DIR/../../apps/flutter/test/fixtures/AvatarSample_A.vrm`).
The former bundled path
`packages/stage-ui/src/assets/vrm/models/AvatarSample-A/AvatarSample_A.vrm`
(deleted with the TypeScript/Vue tree) matched the `.gitignore` pattern:

```
**/assets/vrm/models/*
```

**Impact:**
- Ignored VRM tests are marked `#[ignore = "requires bundled VRM fixture (gitignored asset)"]` in `crates/anima-render/tests/vrm_desktop_integration.rs` (6) and `crates/anima-render/tests/vrm_generic_contract_test.rs` (3)
- `cargo test --workspace --locked` passes (ignored tests don't run)

**Resolution Options:**
1. Add the VRM binary file to the repository (if licensing permits)
2. Provide a minimal VRM fixture for testing
3. Accept gated tests as permanent

**Note:** The VRM rendering infrastructure is implemented (Linux native backend works via `crates/anima-render/cpp/vrm_backend.{h,cpp}`). The tests require a real VRM file to exercise the full pipeline.

## Flutter Test Environment

**Status:** Known limitation in headless test environment

**Description:** Multiple Flutter widget tests exhibit non-deterministic failures in the headless test environment. These failures exist on the baseline `main` branch and are not introduced by this port work.

**Examples:**
- `chat_autoscroll_bottom_test.dart`: Tests expecting specific scroll behavior are timing-sensitive
- `chat_composer_recall_test.dart`: Keyboard event timing in headless mode
- `ust_transform_test.dart`: Widget controller issues with `Single` widget lookup

**Resolution:** Tests pass when run individually with `flutter test --concurrency=1` per file. The failures appear to be environment-related (missing fonts, timing issues) rather than code defects.

## Next Steps

Blockers requiring user action are documented above. Most items in the 50-sweeper audit are implementation work that can proceed once these blockers are resolved or acceptably gated.