# Project Anima — Privacy Policy & Architectural Trust Model

> **Presence without custody. Your companion belongs to you.**

An AI companion is not a generic utility or a web search box. Over weeks and months of daily interaction, a companion observes behavior, shares intimate conversations, accumulates relationship history, learns personal routines, holds relational memories, and perceives screen and voice interactions.

This document describes the privacy architecture of the software as it ships today: a local Rust daemon (`crates/anima-daemon`) plus the Flutter client (`apps/flutter`), the sole tracked desktop/mobile application. There is no GitHub Pages web build, no Electron desktop application, and no browser IndexedDB/localforage state in the current product; those surfaces were deleted and survive only in git history.

*Last reviewed against source: 2026-12-16 (HEAD `582facb5`).*

---

## 1. Core architecture

### Local-first daemon

Daemon-owned state — character cards, chat sessions and messages, memory (summaries, journal entries, embeddings, echo chips), dating-sim state, settings sections, and provider instances — is stored by the Rust daemon in a local SQLite database (`airi.sqlite`, under the platform data directory's `airi-slint/` folder; see `crates/anima-daemon/src/core.rs` and `crates/anima-store/src/lib.rs`). The daemon is the single writer for that state.

The Flutter client holds only view/client-local state needed to render and to keep unsent work safe on this device (for example composer drafts and the client-local stage scene library). Client-local files are not daemon state and are not uploaded anywhere by Anima itself.

### No developer-operated backend

There is **no Project Anima server operator**, no multi-tenant corporate database, and no central backend operated by this project. The daemon runs on your machine. The Flutter client talks to it over a WebSocket gateway that binds to loopback by default (port 6121, overridable) and requires the paired `authToken`; a non-loopback bind is an explicit operator choice and still requires that token (`crates/anima-daemon/src/gateway.rs`). Your conversations and memories are not sent to the project author or to any central service operated by this project.

### Zero telemetry

Project Anima contains **0 telemetry, 0 tracking scripts, and 0 analytics SDKs**. There is no PostHog, Plausible, Google Analytics, Sentry, or hidden heartbeat phoning home. Nothing is logged or transmitted about how you use the app, which characters you build, or how long you interact. (Source check: no analytics/telemetry client exists in the daemon or Flutter sources; the word "Sentry" in `crates/anima-core/src/cards.rs` is a character-expression enum variant, not a crash-reporting service.)

---

## 2. Privacy & trust matrix

| Question | Reality |
| :--- | :--- |
| **What leaves the device?** | Only what you configure it to send: requests to the third-party model, speech, transcription, or vision providers you have selected, using your own credentials. Anima itself operates no relay in between. With only local providers configured, conversation content need not leave the machine at all. |
| **Who can connect to the daemon?** | Only clients presenting the gateway `authToken`. The gateway binds loopback by default; binding a LAN/VPN/tailnet address is an explicit choice and additionally requires literal TLS configuration (`crates/anima-daemon/src/gateway.rs`). |
| **Can server operators read conversations?** | **No server operator exists.** There is no developer-hosted intermediary. The providers you configure receive the prompts/audio you send them under their own privacy policies. |
| **What telemetry or analytics exist?** | **Zero.** No analytics, no telemetry, no tracking pixels, no crash telemetry, and no usage profiling. |
| **Is cloud sync (BYOS) shipped?** | **No.** Bring-Your-Own-Storage sync (user-owned S3/R2/KV, Cloudflare PKCE, and a Cloud Relay Discord presence) is a design in progress, not a shipped feature of this build. Nothing syncs to cloud storage unless/until such a feature ships and you enable it. |
| **What about Discord?** | The current Discord surface is a local stub: daemon verbs report/start/stop a local flag and a secret-free settings section. There is no cloud Discord bot reading your synced state, because there is no synced state. |
| **Can you export your companion?** | Yes. Character cards export as portable JSON locally; the daemon vault can export `characters`/`chats`/`memory` as a ZIP archive (provider secrets are excluded, and `backgrounds` is rejected — stage scenes are Flutter client-local `scenes.json`, never vault content). Exports are files you write where you choose. |
| **Can you delete your data?** | Yes. Delete cards, sessions, journal entries, and other records through the app's own management surfaces, or remove the daemon's data directory / uninstall the app to erase local state on that machine. |

---

## 3. How data flows

### A. Local stage (default)

- **Storage**: daemon SQLite (`airi.sqlite`) for daemon-owned state; small client-local files (for example `composer_drafts.json`) inside the Flutter client's own storage for unsent drafts and view state. There is no IndexedDB, localforage, or browser storage in the shipped product.
- **Inference**:
  - **Local models**: where a local engine is configured (for example on-device LLM/STT/TTS adapters in the daemon or Flutter client), inference runs on your hardware.
  - **Configured providers**: if you configure a cloud provider (for example OpenAI, Anthropic, Google, OpenRouter, ElevenLabs, or a self-hosted compatible endpoint), the prompts, audio, or images needed for that request are sent from your machine directly to that provider's endpoint using **your** credentials. Anima operates no intermediate proxy or inspection layer, and the provider's own policy governs what it does with the request.
- **Perception & sensors**: screen-awareness metadata (app name / window title from AT-SPI focus events, `crates/anima-daemon/src/screen.rs`) and bounded one-shot `vision.describe` image requests (`crates/anima-daemon/src/gateway.rs`) are opt-in, exclusion-aware, and stay local except for the content dispatched to a provider you configured for that request. Credential-manager apps are excluded by a built-in denylist that is never persisted.

### B. What is *not* shipped

The following appeared in earlier drafts of this policy and in the retired web/Electron product. They are **not** part of the current build and no data flows through them:

- A GitHub Pages web build or an Electron desktop app.
- Browser IndexedDB/localforage state (`local:*`, `outbox:*`).
- Cloudflare Zero Trust / PKCE Bring-Your-Own-Storage sync to R2/KV, and a Cloud Relay worker maintaining a Discord presence while your machine is off.

If a future release ships such a feature, this policy will be revised before it is relied upon.

### C. Custody and erasure

- **Local deletion**: removing cards/sessions/entries in the app, deleting the daemon data directory, or uninstalling the app permanently deletes local state on that machine (subject to files you exported elsewhere).
- **Provider copies**: Anima cannot delete copies a third-party provider received under your credentials; manage those in that provider's console.

---

## 4. Voice, vision, and rendering notes

- Speech synthesis/transcription use the engines and providers you configure. Several catalogued providers are explicitly `Unsupported` or `Partial` in `crates/anima-speech/src/config.rs`; an unsupported provider does not silently send your text anywhere.
- Character rendering is native (VRM, Spine, and MMD on the Linux host; Live2D rendering is a license-gated stub — see `docs/design-live2d-legal-gate.md`). Rendering itself sends no images off-device.

## 5. Summary

Project Anima does not monetize your data, sell telemetry, or trap your companion inside a walled garden. The daemon runs on your machine, stores state in a local SQLite database, and talks to the outside only through the providers you configure.

**Your memories belong to you. Your conversations belong to you. Your character belongs to you.**
