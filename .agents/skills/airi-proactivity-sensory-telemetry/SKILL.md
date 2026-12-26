---
name: airi-proactivity-sensory-telemetry
description: >-
  Trace opt-in Wayland window metadata, temporary source selection, local
  filtering and revocation in Rune. Distinguish stored preferences from
  access, microphone consent and legacy heartbeat or sleep behavior.
---

# Sensory consent and availability

Start in `apps/anima/src/onboarding.rs` (`Step::Proactivity`, `Step::Screen`) and `crates/anima-runtime/src/onboarding.rs::card_preferences`. Follow [AGENTS.md](../../../AGENTS.md). For an image explicitly supplied to chat, see [vision](../airi-attention-ecology-vision/SKILL.md).

## What is active?

- **Preferences:** heartbeat enablement requires the proactivity module and `heartbeatsEnabled`. Scheduled start is wake time; end is bedtime. `AiriHeartbeatContextOptions` keeps system load and usage metrics off. Delivery mode, interval or VLM tier can be remembered, while `AiriScreenWatching.enabled` and `enable_vlm` stay false. Setup, card imports and prior settings cannot authorize sensors.
- **Screen:** the Screen setup step offers a temporary metadata preview on supported Linux Wayland desktops. It is not a focus digest, a heartbeat sensor loop or image capture. Never probe at launch or synthesize presence.
- **Explicit audio:** in `apps/anima/src/voice.rs`, `list_devices` enumerates only on request. `listen` or `request_live_mic` → `allow_mic` checks consent, saved nonempty input, enabled input, and a transcription provider or ready Live session. `capture_audio` marks capture active only on received samples. `stop` cancels work; `apps/anima/src/shell.rs::visible` stops voice on hide. Never re-arm just because a window resumes.
- **Device failures:** `crates/anima-runtime/src/device.rs::capture` uses a blocking worker with a single input permit. A closed receiver or cancellation aborts admission. `selected_device` must not silently replace a missing named device with the default. `InputProcessor` produces mono 16 kHz PCM16 through a bounded queue. Distinguish `VoiceError::Denied`, `Unavailable`, `InvalidAudio`, `Failed` and `Cancelled`; don't turn a stalled or full stream into successful silence.

## Trace the one-time preview

1. In `apps/anima/src/onboarding/awareness.rs`, **Review access** only shows the disclosure. **Allow listing** opens the request. `crates/anima-runtime/src/awareness/wayland.rs` can receive display details and metadata for **all windows**, including titles, throughout listing, selection, waiting and preview. Selecting one source limits what is shown, not what is shared.
2. `awareness/policy.rs` filters app IDs, product names and titles locally. Only recognized IDs map to fixed app labels. Do not expose, persist or log raw titles. A window choice needs a unique app label. Unsupported, ambiguous or suspected private windows must not produce activity. Warn that filters can miss sensitive windows. Custom exclusions are temporary, case-insensitive substrings: at most 256 nonblank entries, 128 Unicode characters each and 32 KiB in total.
3. `awareness.rs` limits discovery to 10 seconds and the picker to 60 seconds. Only **Start** authorizes a preview, for at most five minutes including waiting. Match the compositor’s active window, not keyboard focus. Distinguish waiting from no eligible sources, denial, unavailable or unsupported desktops and revoked access. There is no screenshot, provider, network or AT-SPI fallback.
4. Check **Pause**, **Stop**, exclusion edits, leaving setup, reported hide and shutdown. Clear the active label and reject stale actions or results. Resume and refresh return to review, never directly to activity. Advise pausing before hiding: not every compositor reports it. Offscreen fixtures cannot establish live compositor support.

## Legacy behavior to compare, not to bootstrap

In `crates/anima-daemon/src/`, `state.rs::Awareness` originally armed all seven sources. **Do not copy this default.** `effective_armed` is per-source enablement AND not user-paused AND no active sleep/lock reason; OS availability is separate. `control.rs` clears the memory-only ring on pause; wake/unlock must not override user pause. `ring.rs` caps the ring at 200. `wake_facts.rs` resets failures on wake, not suspend, counts all failures and keeps three newest consecutively deduplicated names.

`screen.rs::Exclusions` combines user app-name substrings (up to 256 nonblank entries, 128 characters each) with always-on `keepass`, `1password`, `bitwarden`, `secret-service`, case-insensitively. Reject unresolved/excluded focus before recording. `crates/anima-a11y/src/` supplies OS accessibility helpers, not permission to probe at launch. Keep OS access optional, bounded, redacted and separate from any internal control service.

Coordinator checks (no hardware, accessibility bus or live capture):

- `cargo test --locked -p anima-runtime --test onboarding profile_vision_and_module_choices_are_effective_without_sensor_or_tool_grants`
- `cargo test --locked -p anima-runtime --lib awareness::`
- `cargo test --locked -p anima-app --features ui-test --lib onboarding::awareness::tests`
- `cargo test --locked -p anima-app --features ui-test --test voice microphone_requires_explicit_consent`
- `cargo test --locked -p anima-runtime --test device`
