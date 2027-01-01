---
name: anima-app-entry-wiring
description: >-
  Trace the Rust/Rune preview from launch through profile ownership, startup
  errors, first-run selection and the first presented character. Locate desktop
  and mobile entry points or capture a bounded offscreen Rune scene.
---

# Open the local Anima app

Follow the [agent protocol](../../../AGENTS.md) and [migration contract](../../../AGENTS.md#13-product-boundaries-security-and-licensing). One Rune process owns one profile. The separately selectable preview must not auto-discover a daemon, open an installed profile, or substitute temporary storage on failure.

## Trace a failed launch

1. `apps/anima/src/main.rs` calls `anima_app::start`. In `apps/anima/src/lib.rs`, desktop `launch` requires exactly `--profile <absolute preview directory>`; Linux also requires a native Wayland session. `preview_app` constructs the app, not a connected client. The Android entry is `apps/anima/android/native/src/lib.rs` (`rune::android_main!`). Mobile `launch` takes Android files/cache roots or iOS Application Support/Caches; data and support are separate under `anima-preview`, never inside the disposable cache. Verify the packaged `.preview` identity and sandbox separately; a source plist or Rust build is not installation evidence.
2. `application` installs Rune hooks and the Tokio executor. `apps/anima/src/shell.rs`: `State::open_window` → `open` → blocking `Runtime::open(location.resolve()?)`. Look for `opening-profile`, then either an error with Retry/Quit or a subscribed `Snapshot::read`. A failed read must not select onboarding or overwrite existing settings. `State::apply` chooses onboarding only when neither completed nor skipped; desktop chat restore also depends on the stored open preference.
3. `crates/anima-runtime/src/profile.rs`: `ProfilePaths::preview` validates isolated roots. `open` checks protected files, holds a stable `anima.lock` plus the Linux legacy PID guard in the selected data root, and verifies schema and rollback images before writes. Never unlink the stable lock, reset a missing/truncated adopted database, expose paths in errors, or export the private rollback images. Contention is `OpenError::InUse`, not a reason to forward launch or choose a second directory.
4. `apps/flutter/lib/main.dart`, `app.dart` and `crates/anima-daemon/src/main.rs` explain the historical two-process first-run path only. Compare setup and recovery outcomes, not connection state. No service activation, discovery or listener belongs in this launch chain.

Desktop General Preferences can register this executable with its explicit preview profile. Trace `crates/anima-runtime/src/login.rs` to Linux XDG autostart, a macOS LaunchAgent or the Windows user Run key. Never infer permission from a stored Boolean. Test the isolated target only. The Linux entry does not run a packaging shell wrapper: verify dependencies and Wayland availability separately on the installed target.

## Coordinator evidence

- `cargo test --locked -p anima-app --features ui-test --test shell` exercises first paint, contention, retry and draft preservation. `cargo test --locked -p anima-runtime --test profile` covers exclusive ownership, recovery and refusal paths. Use disposable profiles only.
- Use the Rune PNG workflow in [anima-wave-parity](../anima-wave-parity/SKILL.md) for `--scene`, an actual PNG and its tree. `--theme dark`, `--prefer reduce-motion` and `--text-scale 1.25` set system inputs, not saved app preferences. Use `RUNE_CPU_FIRST=only` for eligible scenes (including CPU-capable compositors), not `--cpu`. GPU-only surfaces may require the GPU. `--settle` handles layout; asynchronous readiness needs a non-timeout result from `App::settle_ready`.
- Pinned Rune `crates/rune-el/src/frame/capture.rs`: `Tx::capture_frame::<State>(callback)` returns pixels **to the callback on a later rendered frame** as `Result<FramePixels, CaptureError>`; `FramePixels::to_png()` returns `Option<Vec<u8>>` for straight sRGB RGBA8. Neither semantic `Runtime::frame` nor a capture proves live presentation. For actual launch timing compare `Launch::subscribed` with matching `encoded`/`presented` frame IDs and real character visibility, manually on the user's Wayland compositor. The preview's elapsed marks alone do not establish process-start latency or the launch target.
