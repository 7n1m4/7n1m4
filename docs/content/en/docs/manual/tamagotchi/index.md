---
title: Guide to Desktop version
description: Architecture and operational pointers for the desktop Anima client.
---

# Guide to Desktop Version

The desktop client is a renderer for the Anima daemon. The daemon owns core state and the local authenticated gateway; the client supplies presentation, view state, and client-local audio or rendering features.

For the accepted architecture, see the code-collected [Daemon client contract](https://github.com/7n1m4/AnimA/blob/main/docs/design-daemon-client.md) and [Flutter client README](https://github.com/7n1m4/AnimA/blob/main/apps/flutter/README.md). For setup and interaction details, use the [Configuration Guide](../config/index), [Gateway Security](../config/gateway), and [Discord commands](../config/discord-commands). The former Settings Overview and Desktop Controls pages are RETIRED (purged wave58).

The Electrobun/Vue desktop implementation was deleted 2026-12-13 (web-death C3) and survives only as a behaviour reference in git history; it is not a second state owner. No retired renderer or deprecated image-generation workflow is presented as an active capability.