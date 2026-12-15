---
title: Privacy Policy
description: Privacy Policy of Project Anima
---

# Privacy Policy

> **Corrected 2026-12-16.** This page replaces an auto-generated upstream template that falsely claimed PostHog/Plausible analytics, geolocation collection, a paid commercial service, and an `airi@moeru.ai` contact. None of that describes the current product. The canonical policy is the repository-root `PRIVACY.md`; this page is a short site-coherent summary. Per the docs-site maintenance guidance, this page is not rendered by the Flutter app and is not the shipped legal surface — the root policy is.

Project Anima is an open-source, local-first companion: a Rust daemon (`crates/anima-daemon`) stores state in a local SQLite database on your machine, and the Flutter app (`apps/flutter`) is its sole shipped client.

- **Zero telemetry.** No analytics, tracking scripts, crash reporting, or usage profiling. There is no PostHog, Plausible, Google Analytics, or Sentry in the product.
- **No developer backend.** No Project Anima server receives your conversations, memories, or character data.
- **Data leaves the device only** to the third-party model/speech/vision providers *you* configure, using your own credentials, under those providers' policies. With only local providers, content need not leave the machine.
- **Local access control.** The daemon's WebSocket gateway binds loopback by default (port 6121) and requires the paired `authToken`.
- **No cloud sync shipped.** Bring-Your-Own-Storage sync is design-in-progress, not a live feature; nothing uploads your state to Anima-operated or user-cloud storage in this build.
- **Deletion.** Remove records in the app, delete the daemon data directory, or uninstall to erase local state on that machine. Copies a configured provider received under your credentials are managed in that provider's console.

See the root `PRIVACY.md` for the full trust model, including perception/vision notes and what is explicitly not shipped (web build, Electron app, IndexedDB state, Cloudflare BYOS/Cloud Relay).
