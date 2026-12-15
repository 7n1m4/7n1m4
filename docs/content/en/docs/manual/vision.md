---
title: Vision & Screen Perception
description: How to send images and screenshots to Anima, configure a dedicated Vision-Language Model (VLM), and manage vision costs.
---

# Vision & Screen Perception

Anima's image and screen perception is daemon-owned: opt-in AT-SPI screen-focus metadata and exclusions in `crates/anima-daemon/src/screen.rs` (plus `crates/anima-daemon/src/observe/`), and the bounded one-shot `vision.describe` verb in `crates/anima-daemon/src/gateway.rs`. There is no `apps/flutter/lib/features/vision/` directory; Flutter surfaces presence/status in `apps/flutter/lib/features/stage/presence_event_state.dart` and attaches images via the chat composer (`apps/flutter/lib/features/chat/chat_composer_controller.dart`). The deleted `stage-ui` vision store is a behaviour reference in git history only.

See the [Feature Showcase: Situational Awareness](../showcase/08-situational-awareness) for the user-facing perception and pacing overview.