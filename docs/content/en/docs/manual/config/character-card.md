---
title: Character, Scenes & Models
description: How to configure your AI's identity, visual model, and environment.
---

# Character & Visuals

Anima's card identity, per-card module overrides, scene backgrounds, and model configuration are daemon-owned state (`crates/anima-core/src/cards.rs`, `cards.*` verbs in `crates/anima-daemon`) rendered by the Flutter client (`apps/flutter/lib/features/cards/`). The deleted `stage-ui`/`stage-pages` editor is retained only as a behaviour reference in git history.

See the [Feature Showcase: AIRI Card Character System](../../showcase/01-card-system) for the user-facing overview, the [Flutter client README](https://github.com/7n1m4/AnimA/blob/main/apps/flutter/README.md) for the live client, and `docs/design-daemon-gateway.md` for the card-ownership contract.