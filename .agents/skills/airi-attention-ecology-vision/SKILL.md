---
name: airi-attention-ecology-vision
description: >-
  Trace explicit image attachments from Rune through anima-runtime and shared
  vision types. Diagnose image limits, provider selection and caption failure;
  distinguish chat vision from opt-in Wayland metadata and legacy AT-SPI focus.
---

# Image sharing and screen privacy

Start at `apps/anima/src/chat/mod.rs::pick_images` for a photo or `apps/anima/src/onboarding.rs` (`Step::Vision`, `Step::Screen`) for preferences. These are different user decisions. Follow [AGENTS.md](../../../AGENTS.md); use [sensory telemetry](../airi-proactivity-sensory-telemetry/SKILL.md) for source permission and device lifetime.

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
