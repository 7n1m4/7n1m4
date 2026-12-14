---
title: Configuration Guide
description: Detailed instructions for setting up and managing Anima.
---

# Configuration Guide

Welcome to the Anima Configuration Guide. This manual provides a deep dive into every aspect of the application's behavior, from your character's personality to global system settings.

## Getting Started

To customize your companion, open **Settings** in the Flutter app (`apps/flutter` — the sole live renderer on desktop and mobile). The deleted Vue/Electron clients and their tray/web navigation no longer apply, and the old tutorial video asset was removed with them.

> **RETIRED wave58:** the Settings Overview (`./settings-overview`), Intelligence Modules (`./modules`), and System & Data (`./system-data`) cards below pointed at pages purged in wave58. They are kept as retired markers; the surviving entry points are Character & Card, Studio, Gateway, Discord commands, Memory, Proactivity, and Vision.

## Configuration Categories

Select a category below to learn more:

<div flex="~ gap-6 wrap" mt-8>
  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:rocket />
    <h3 m-0 mb-2>Settings Overview — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>Page purged in wave58; use this Configuration Guide as the entry point.</p>
  </div>

  <a href="./character-card" flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" hover:bg="$bg-secondary-color" transition-all no-underline>
    <div text-2xl mb-2 i-lucide:user />
    <h3 m-0 mb-2>Character & Card</h3>
    <p m-0 text-sm opacity-70>Configure personality, behavior, and visual representation.</p>
  </a>

  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:cpu />
    <h3 m-0 mb-2>Intelligence & Modules — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>Page purged in wave58; providers and speech now live in the Flutter Settings (`apps/flutter/lib/features/settings/`).</p>
  </div>

  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:settings />
    <h3 m-0 mb-2>System & Data — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>Page purged in wave58; see Memory and Gateway below for the surviving data and gateway guidance.</p>
  </div>
</div>

---

### Tips for Customization

- **Start Small**: Use the default Anima preset cards to get a feel for the interaction before creating your own from scratch.
- **Provider Performance**: If you notice slow responses, try different LLM providers or adjust the context window in the Short-Term Memory settings.
- **Proactivity**: Fine-tune the proactivity settings to ensure the character feels alive without becoming overwhelming.
