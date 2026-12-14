---
title: Vision & Screen Perception
description: How to send images and screenshots to Anima, configure a dedicated Vision-Language Model (VLM), and manage vision costs.
---

# Vision & Screen Perception

Anima's image and screen perception (the dedicated Vision-Language Model routing, attention-ecology screen capture, and cost management) is daemon-owned perception (`crates/anima-daemon/src/screen.rs`, `crates/anima-core`) rendered by the Flutter client (`apps/flutter/lib/features/vision/`). The deleted `stage-ui` vision store is a behaviour reference in git history only; its former code-colocated README was deleted with `packages/stage-ui`.

See the [Feature Showcase: Situational Awareness](../showcase/08-situational-awareness) for the user-facing perception and pacing overview.