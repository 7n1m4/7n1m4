---
title: Proactivity & Idle Behaviors
description: Learn how Anima senses your environment, decides when to speak spontaneously, and how to configure autonomous heartbeats.
---

# Proactivity & Idle Behaviors

Anima's autonomous Proactivity Engine (the periodic heartbeat loop, environmental telemetry, and `NO_REPLY` decision) is daemon-owned: proactivity settings and awareness live in `crates/anima-daemon` / `crates/anima-core` (the deleted `packages/nan0-runtime` heartbeat engine is a behaviour reference in git history only), and the Flutter client renders the resulting state.

See `docs/design-daemon-gateway.md` and `docs/feature-parity-checklist.md` for the live proactivity contract and parity status; the former `packages/nan0-runtime/src/heartbeat/README.md` was deleted with that package.