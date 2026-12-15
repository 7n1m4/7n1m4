---
title: Guide to Web version
description: How to use Web version of Project Anima
---

# Guide to Web version — RETIRED

> **RETIRED (wave58, 2026-12-14):** the Vue web UI (`apps/stage-web`, deleted 2026-12-13 web-death C1–C3) and its Vite host no longer exist. There is no browser build of Anima; the sole live renderer is the Flutter app (`apps/flutter`) on desktop and mobile, talking to the Rust daemon (`crates/anima-daemon`, gateway port 6121). The body below is retained as history only — follow the [Flutter client README](https://github.com/7n1m4/AnimA/blob/main/apps/flutter/README.md) and the [Desktop guide](../tamagotchi/index) for the live client. Links to the purged Interacting and Desktop Controls pages are marked retired in the body.

The browser build of Anima was the `stage-web` app: a Vite/Vue host that reuses the same `stage-ui` core (character, chat, memory, voice, rendering) as the desktop build, served as a static site.

The former stage-web README survives only in git history (`apps/stage-web` deleted web-death C1, 0 tracked files at HEAD); for the live client see the Flutter README and the Desktop guide above; the shared interaction model was documented in Ways to Talk & Interact — RETIRED wave58 (page purged, unlinked), and desktop-specific controls were in Desktop Controls & Shortcuts — RETIRED wave58 (page purged, unlinked).