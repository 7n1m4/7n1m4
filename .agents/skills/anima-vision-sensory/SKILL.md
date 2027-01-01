---
name: anima-vision-sensory
description: >-
  Trace explicit image attachments from Rune through anima-runtime and shared vision types, and diagnose image limits, provider selection and caption failure. Trace opt-in Wayland window metadata, temporary source selection, local filtering and revocation. Distinguish chat vision from opt-in Wayland metadata and legacy AT-SPI focus; distinguish stored preferences from access, microphone consent and legacy heartbeat or sleep behavior.
---

# Image sharing and screen privacy

Start at `apps/anima/src/chat/mod.rs::pick_images` for a photo or `apps/anima/src/onboarding.rs` (`Step::Vision`, `Step::Screen`) for preferences. These are different user decisions. Follow [AGENTS.md](../../../AGENTS.md); use [sensory telemetry](../anima-vision-sensory/SKILL.md) for source permission and device lifetime.

## Trace an attached image

1. The Rune picker binds the operation to the originating draft. Check `AttachmentDescriptor::validate` and `validate_chat_attachments` in `crates/anima-types/src/media.rs`: PNG, JPEG, WebP or GIF, at most four, 128 KiB each and 384 KiB total. `image_preview` has separate decoder bounds. A picker error, cancellation or rejected batch must not erase existing text or move images into a different session.
2. `crates/anima-runtime/src/chat.rs` validates `RuntimeHandle::send` before accepting a turn. `accept` normalizes MIME types and appends the user row; `generate` passes the decoded attachments into core. Use `Arc<[u8]>` in process. Do not route image data through a local RPC or expose it in logs.
3. In `crates/anima-core/src/chat.rs`, `describe_attachments` calls `ChatService::describe_vision` per image with the **turn provider and model**. The resulting captions become turn-scoped `[IMAGE ANALYSIS]` grounding, not a second user message. An empty or failed caption yields unavailable analysis, not a fabricated description. Trigger-only turns skip this step. `llama-cpp-local` cannot take vision input.
4. For unexpected routing, compare `stage_preferences` in `crates/anima-runtime/src/onboarding.rs` and `VisionSettings` in `crates/anima-core/src/settings.rs`. Setup saves provider/model and direct/forward preferences; `crates/anima-runtime/src/settings.rs` scrubs `active_advanced` before editing. Stored choices alone do **not** prove a separate direct-vision route in Rune chat.

## Do not conflate the other paths

- Standalone description uses `VisionDescribeRequest::validate`: one nonempty image up to 384 KiB, prompt up to 2 KiB. Core uses no tools, a 30-second default timeout (120-second cap) and a 4 KiB caption cap. `crates/anima-daemon/src/gateway.rs` resolves the legacy `vision.describe` request from stored configuration, not caller credentials. There is no corresponding standalone Rune action or runtime method; do not recreate that gateway.
- `card_preferences` in runtime onboarding keeps `screen_watching.enabled` and `enable_vlm` off. An attachment, saved preference, imported card or downloaded model is not permission to observe the desktop.
- The separate Screen setup preview starts with **Review access**. **Allow listing** can expose metadata for all Wayland windows, including titles, while listing, choosing, waiting and previewing. Selection narrows the result, not the permission. **Start** shows a recognized app label only for matching compositor activity, not keyboard focus. Titles are filtered locally, not shown or saved. There are no pixels, OCR, image provider calls or background observation after the step. Pause ends access.
- Legacy focus metadata in `crates/anima-daemon/src/screen.rs` is app/title only. Keep unresolved or excluded apps out of both events and digests. A separate on-demand subtree in `crates/anima-a11y/src/digest.rs` skips protected and password-like subtrees, redacts lines and defaults to 200 nodes, depth 8, 500 characters per line and 4,000 total. Never persist a digest or probe the user's desktop for verification.

Coordinator checks with isolated fixtures:

- `cargo test --locked -p anima-app --features ui-test --test chat picker_cancel_and_invalid_image`
- `cargo test --locked -p anima-runtime --test chat decoded_attachment_limits`
- `cargo test --locked -p anima-runtime --test chat accepted_attachments_use_fail_soft_vision`

## Merged from anima-proactivity-sensory-telemetry

## Sensory consent and availability

Start in `apps/anima/src/onboarding.rs` (`Step::Proactivity`, `Step::Screen`) and `crates/anima-runtime/src/onboarding.rs::card_preferences`. Follow [AGENTS.md](../../../AGENTS.md). For an image explicitly supplied to chat, see [vision](../anima-vision-sensory/SKILL.md).

### What is active?

- **Preferences:** heartbeat enablement requires the proactivity module and `heartbeatsEnabled`. Scheduled start is wake time; end is bedtime. `AiriHeartbeatContextOptions` keeps system load and usage metrics off. Delivery mode, interval or VLM tier can be remembered, while `AiriScreenWatching.enabled` and `enable_vlm` stay false. Setup, card imports and prior settings cannot authorize sensors.
- **Screen:** the Screen setup step offers a temporary metadata preview on supported Linux Wayland desktops. It is not a focus digest, a heartbeat sensor loop or image capture. Never probe at launch or synthesize presence.
- **Explicit audio:** in `apps/anima/src/voice.rs`, `list_devices` enumerates only on request. Trace `listen` → `allow_mic` for one recording: check consent, the saved, enabled input and the transcription choice. `record_utterance` reports listening only on received samples. `stop` cancels work; `apps/anima/src/shell.rs::visible` stops voice on hide. Never re-arm just because a window resumes.
- **Device failures:** `crates/anima-runtime/src/device.rs::capture` uses a blocking worker with a single input permit. A closed receiver or cancellation aborts admission. `selected_device` must not silently replace a missing named device with the default. `InputProcessor` produces mono 16 kHz PCM16 through a bounded queue. Distinguish `VoiceError::Denied`, `Unavailable`, `InvalidAudio`, `Failed` and `Cancelled`; don't turn a stalled or full stream into successful silence.

### Trace the one-time preview

1. In `apps/anima/src/onboarding/awareness.rs`, **Review access** only shows the disclosure. **Allow listing** opens the request. `crates/anima-runtime/src/awareness/wayland.rs` can receive display details and metadata for **all windows**, including titles, throughout listing, selection, waiting and preview. Selecting one source limits what is shown, not what is shared.
2. `awareness/policy.rs` filters app IDs, product names and titles locally. Only recognized IDs map to fixed app labels. Do not expose, persist or log raw titles. A window choice needs a unique app label. Unsupported, ambiguous or suspected private windows must not produce activity. Warn that filters can miss sensitive windows. Custom exclusions are temporary, case-insensitive substrings: at most 256 nonblank entries, 128 Unicode characters each and 32 KiB in total.
3. `awareness.rs` limits discovery to 10 seconds and the picker to 60 seconds. Only **Start** authorizes a preview, for at most five minutes including waiting. Match the compositor’s active window, not keyboard focus. Distinguish waiting from no eligible sources, denial, unavailable or unsupported desktops and revoked access. There is no screenshot, provider, network or AT-SPI fallback.
4. Check **Pause**, **Stop**, exclusion edits, leaving setup, reported hide and shutdown. Clear the active label and reject stale actions or results. Resume and refresh return to review, never directly to activity. Advise pausing before hiding: not every compositor reports it. Offscreen fixtures cannot establish live compositor support.

### Legacy behavior to compare, not to bootstrap

In `crates/anima-daemon/src/`, `state.rs::Awareness` originally armed all seven sources. **Do not copy this default.** `effective_armed` is per-source enablement AND not user-paused AND no active sleep/lock reason; OS availability is separate. `control.rs` clears the memory-only ring on pause; wake/unlock must not override user pause. `ring.rs` caps the ring at 200. `wake_facts.rs` resets failures on wake, not suspend, counts all failures and keeps three newest consecutively deduplicated names.

`screen.rs::Exclusions` combines user app-name substrings (up to 256 nonblank entries, 128 characters each) with always-on `keepass`, `1password`, `bitwarden`, `secret-service`, case-insensitively. Reject unresolved/excluded focus before recording. `crates/anima-a11y/src/` supplies OS accessibility helpers, not permission to probe at launch. Keep OS access optional, bounded, redacted and separate from any internal control service.

Coordinator checks (no hardware, accessibility bus or live capture):

- `cargo test --locked -p anima-runtime --test onboarding profile_vision_and_module_choices_are_effective_without_sensor_or_tool_grants`
- `cargo test --locked -p anima-runtime --lib awareness::`
- `cargo test --locked -p anima-app --features ui-test --lib onboarding::awareness::tests`
- `cargo test --locked -p anima-app --features ui-test --test voice microphone_requires_explicit_consent`
- `cargo test --locked -p anima-runtime --test device`

