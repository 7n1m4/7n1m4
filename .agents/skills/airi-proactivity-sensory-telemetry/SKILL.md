---
name: airi-proactivity-sensory-telemetry
description: >-
  Separate Rune heartbeat and screen preferences from actual OS observation.
  Trace explicit microphone opt-in, device availability and cancellation;
  compare legacy pause, exclusion and wake semantics without adding IPC.
---

# Sensory consent and availability

Start in `apps/anima/src/onboarding.rs` (`Step::Proactivity`, `Step::Screen`) and `crates/anima-runtime/src/onboarding.rs::card_preferences`. Follow [AGENTS.md](../../../AGENTS.md). For an image explicitly supplied to chat, see [vision](../airi-attention-ecology-vision/SKILL.md).

## What is active?

- **Preferences:** heartbeat enablement requires the proactivity module and `heartbeatsEnabled`. Scheduled start is wake time; end is bedtime. `AiriHeartbeatContextOptions` keeps system load and usage metrics off. Delivery mode, interval or VLM tier can be remembered, while `AiriScreenWatching.enabled` and `enable_vlm` stay false. Setup, card imports and prior settings cannot authorize sensors.
- **Observation gap:** `crates/anima-runtime/src/lib.rs` owns the in-process services and `AppEvent`. There is no native awareness observer, focus digest action, heartbeat sensor loop or screen capture activation route. A preference is not evidence that a source is available, observing, offline or reporting an empty result. Do not promise a Settings switch, start a daemon or synthesize presence.
- **Explicit audio:** in `apps/anima/src/voice.rs`, `list_devices` enumerates only on request. `listen` or `request_live_mic` → `allow_mic` checks consent, saved nonempty input, enabled input, and a transcription provider or ready Live session. `capture_audio` marks capture active only on received samples. `stop` cancels work; `apps/anima/src/shell.rs::visible` stops voice on hide. Never re-arm just because a window resumes.
- **Device failures:** `crates/anima-runtime/src/device.rs::capture` uses a blocking worker with a single input permit. A closed receiver or cancellation aborts admission. `selected_device` must not silently replace a missing named device with the default. `InputProcessor` produces mono 16 kHz PCM16 through a bounded queue. Distinguish `VoiceError::Denied`, `Unavailable`, `InvalidAudio`, `Failed` and `Cancelled`; don't turn a stalled or full stream into successful silence.

## Legacy behavior to compare, not to bootstrap

In `crates/anima-daemon/src/`, `state.rs::Awareness` originally armed all seven sources. **Do not copy this default.** `effective_armed` is per-source enablement AND not user-paused AND no active sleep/lock reason; OS availability is separate. `control.rs` clears the memory-only ring on pause; wake/unlock must not override user pause. `ring.rs` caps the ring at 200. `wake_facts.rs` resets failures on wake, not suspend, counts all failures and keeps three newest consecutively deduplicated names.

`screen.rs::Exclusions` combines user app-name substrings (up to 256 nonblank entries, 128 characters each) with always-on `keepass`, `1password`, `bitwarden`, `secret-service`, case-insensitively. Reject unresolved/excluded focus before recording. `crates/anima-a11y/src/` supplies OS accessibility helpers, not permission to probe at launch. Keep OS access optional, bounded, redacted and separate from any internal control service.

Coordinator checks (no hardware, accessibility bus or live capture):

- `cargo test --locked -p anima-runtime --test onboarding profile_vision_and_module_choices_are_effective_without_sensor_or_tool_grants`
- `cargo test --locked -p anima-app --features ui-test --test voice microphone_requires_explicit_consent`
- `cargo test --locked -p anima-runtime --test device`
