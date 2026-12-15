---
title: Introduction
description: Overview of Project Anima — The private, persistent character runtime
---

# Project Anima

**Presence without custody.**

A private, persistent character who can remember, perceive, speak, appear, and act—without surrendering ownership of their life to a platform.

Built for AI companions, virtual characters, and anyone who wants more than a chatbot wearing an avatar.

---

## A character, not a collection of features

Anima is a **character runtime**.

The character has an identity that can be carried, senses that can be changed, a voice that can be replaced, bodies that can be exchanged, memories that can deepen, and tools that can extend what they are able to do. Those faculties may evolve independently. The character connecting them remains continuous.

**One enduring presence across conversations, models, bodies, applications, and machines—owned by the person who shares a life with it.**

---

## The Character Stack

| Faculty | What Anima Provides |
|---|---|
| **Identity** | Portable AIRI Cards, character profiles, acting cues, and per-character configurations |
| **Continuity** | 8-layer memory architecture: Short-Term Awareness (STMM), Text Journals, Lifetime Archives, and Echo Chips |
| **Perception** | Hearing, screen vision perception, image understanding, desktop awareness, and attention gating |
| **Mind** | Interchangeable cloud or local LLM brains, prompt synthesis, and cognitive streaming pipelines |
| **Voice** | Swappable speech (TTS) and transcription (STT) engines, voice profiles, Audio Studio, and sub-second live audio |
| **Body** | Native VRM (3D), Spine, and MMD rendering on the Linux host with tactile touch, expressions, and wardrobe customization; Live2D rendering is a license-gated stub |
| **Agency** | Proactivity heartbeats, MCP tools, roleplay directors, and autonomous background loops (image generation is disabled/deprecated) |
| **World** | Flutter desktop/mobile stage with docked Control Strip; Discord is a local status/settings stub, not a bot integration. There is no web or pocket-companion client |
| **Sovereignty** | Local-first daemon SQLite storage, portable character data, zero third-party telemetry; user-owned cloud sync (BYOS) is planned and unshipped |

---

## Getting Started

Anima ships one live client: the **Flutter app** (`apps/flutter`), the primary and sole active renderer on desktop and mobile, talking to the Rust daemon (`crates/anima-daemon`). The Vue web stage (`apps/stage-web`) and Electrobun desktop app (`apps/stage-tamagotchi`) were deleted 2026-12-13 (web-death C1–C3); git history is the sole behaviour reference. The Flutter app is the full stage experience — docked Control Strip, daemon-owned memory/providers/speech, native character/model rendering, background vision, and system sensor telemetry flow through the daemon.

<div flex gap-2 w-full justify-center text-xl>
  <div w-full flex flex-col items-center gap-2 border="2 solid gray-500/10" rounded-lg px-2 pt-6 pb-4>
    <div flex items-center gap-2 text-5xl>
      <div i-lucide:laptop />
      /
      <div i-lucide:computer />
    </div>
    <span>Desktop & Mobile (Flutter)</span>
    <a href="https://github.com/dasilva333/airi/releases/latest" target="_blank" decoration-none class="text-primary-900 dark:text-primary-400 text-base not-prose bg-primary-400/10 dark:bg-primary-600/10 block px-4 py-2 rounded-lg active:scale-95 transition-all duration-200 ease-in-out">
      Download Desktop
    </a>
  </div>
  <div w-full flex flex-col items-center gap-2 border="2 solid gray-500/10" rounded-lg px-2 pt-6 pb-4 opacity-50>
    <div flex items-center gap-2 text-5xl>
      <div i-lucide:app-window />
    </div>
    <span>Web Stage — RETIRED</span>
    <span class="text-primary-900 dark:text-primary-400 text-base not-prose block px-4 py-2">Deleted 2026-12-13 (web-death)</span>
  </div>
</div>

* **Flutter app**: Desktop and mobile, full flagship experience (see above).
* **Web Stage**: RETIRED wave58 — the browser build was deleted; use the Flutter app.

<div flex gap-2 w-full flex-col justify-center text-base>
  <a href="../manual/tamagotchi/" w-full flex items-center gap-2 border="2 solid gray-500/10" rounded-lg px-4 py-2>
    <div w-full flex items-center gap-2>
      <div flex items-center gap-2 text-2xl>
        <div i-lucide:laptop />
      </div>
      <span>Desktop Guide</span>
    </div>
    <div decoration-none class="text-gray-900 dark:text-gray-200 text-base not-prose rounded-lg active:scale-95 transition-all duration-200 ease-in-out text-nowrap">
      How to use?
    </div>
  </a>
  <div w-full flex items-center gap-2 border="2 solid gray-500/10" rounded-lg px-4 py-2 opacity-50>
    <div w-full flex items-center gap-2>
      <div flex items-center gap-2 text-2xl>
        <div i-lucide:app-window />
      </div>
      <span>Web Stage Guide — RETIRED wave58</span>
    </div>
    <div class="text-gray-900 dark:text-gray-200 text-base not-prose rounded-lg active:scale-95 transition-all duration-200 ease-in-out text-nowrap">
      Browser build deleted 2026-12-13; use the Desktop Guide.
    </div>
  </div>
</div>

## Contributing

For guides that help you understand how to contribute to this project, please refer to the [Contributing](../contributing/) page.

For references to help you design and improve the UI of Project Anima, please refer to the [Design Guidelines](../contributing/design-guidelines/) page (the former `resources` subpage was purged wave58).
