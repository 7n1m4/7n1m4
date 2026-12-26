---
name: airi-desktop-lifecycle-power-throttling
description: >-
  Trace Rune visibility, stage pausing, draft durability, detached-window
  ownership and final shutdown on desktop or mobile. Separate these hooks
  from historical lock, sleep, wake and battery observations.
---

# Own the window and profile lifetimes separately

Follow the [agent protocol](../../../AGENTS.md). In `apps/anima/src/lib.rs`, `application` registers `on_visibility`, `on_memory_warning`, `on_close_request`, `on_quit_request` and `on_back_gesture` before the profile opens. Follow the hooks into `apps/anima/src/shell.rs`; closing a secondary surface must not create or drop another runtime.

## Trace a lifecycle fault

- **Hidden or away from the stage:** `State::show` and `visible` route to `stage::pause` in `apps/anima/src/stage/mod.rs`. Check native cadence, cue timers and mouth reset separately from the selected character. A visibility loss stops voice work and schedules a draft write/flush; foregrounding must reread authoritative state, not replay a turn or reactivate a microphone. `trim` is a memory-pressure hint, not proof of suspension. Reduced motion must suppress dynamic hue even on frames triggered by unrelated input.
- **Detached chat:** `new_chat_window` uses `SharedWindowSpec`; `close_primary` can hide the companion while a detached conversation remains. Trace the secondary close and explicit Quit separately. `advance_window` waits for pending files and window readiness before saving the layout. Failure must keep the previous mode and unsent draft usable.
- **Last close:** `begin_shutdown` → `Draining` → `drain` → `Closing`. `chat::poll`, `pending_saves`, `unsaved` and `persist` cover pending and failed edits. In `crates/anima-runtime/src/lib.rs`, `Runtime::shutdown` closes admission, cancels owned work, drains counted operations, flushes drafts and releases the profile last. A recoverable save failure must retain ownership for `RetryClose`: retry, keep editing or explicitly discard. Never treat a failed flush as a clean exit.
- **Managed model transfers:** leaving setup or Settings is not Cancel. Track an active transfer by its request, not the latest displayed percentage. Check explicit cancellation, shutdown and recovery after a failed close separately. Never publish a canceled partial file or detach work that can outlive profile ownership.
- **Mobile:** do not depend on a final quit callback. Check the profile's `support` drafts after pause and process recreation, permission interruption and surface loss. Verify a single runtime, renderer and audio owner. Desktop headless tests do not establish OS callback delivery, background execution or native resource release.

A hidden desktop primary can still receive `AppHandle` updates and timers
while its event loop lives. An update is not a layout or presentation barrier.
A deferred user close can wait for a save; accepted or programmatic quit cannot
be vetoed in the final cleanup hook. Never rely on queued UI callbacks for
durability. See the [pinned Rune references](../airi-infra-library-references/SKILL.md).

## What visibility does not mean

`apps/flutter/lib/navigation/navigation_shell.dart` used `_stageVisible` for tab pausing. Legacy `crates/anima-daemon/src/observe` and `state.rs` tracked separate lock and sleep reasons: only the last matching clear ends lockdown, never overriding user pause or disabled sources. `wake_facts.rs` was volatile; a battery observation was not a throttle action. These are comparison requirements, not evidence that Rune implements OS sensing. Never infer lock, presence, battery or wake facts from a hidden window, or reinstate a daemon to obtain them.

Coordinator: `cargo test --locked -p anima-app --features ui-test --test shell` checks close failure/recovery and folding. `cargo test --locked -p anima-runtime --test profile --test transport-legacy-b` checks stale handles, ownership and listeners. Live lifecycle checks are manual on the user's compositor or actual target device, using isolated data.
