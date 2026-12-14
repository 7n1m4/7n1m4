---
title: How Memory & Continuity Works
description: A complete guide to Anima's layered memory architecture, short-term daily summaries, long-term journals, echo chips, and lifetime continuity.
---

# How Memory & Continuity Works

Anima's layered memory and continuity model (short-term daily summaries, the append-only text journal, echo chips, universes, and lifetime artifacts) is implemented in the Rust `anima-core` memory crate (`crates/anima-core/src/memory/`) and served by the daemon to the Flutter client (`apps/flutter/lib/features/memory/`).

See the code-colocated [Memory Architecture](https://github.com/7n1m4/AnimA/blob/main/crates/anima-core/src/memory/README.md) document for the full model, asset hierarchy, timeline migration policy, and persistence architecture.