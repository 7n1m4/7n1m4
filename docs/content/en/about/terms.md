---
title: Terms & Conditions
description: Terms & Conditions of Project Anima
---

# Terms & Conditions

> **Corrected 2026-12-16.** This page replaces an auto-generated upstream template that falsely described a partially paid commercial service, PostHog/Plausible third-party services, and an `airi@moeru.ai` contact. None of that describes the current product. Per the docs-site maintenance guidance, this page is not rendered by the Flutter app and is not the shipped legal surface; the repository-root `PRIVACY.md` is the canonical privacy statement.

Project Anima is open-source software provided "as is", without warranty. The current product is a local Rust daemon (`crates/anima-daemon`) with the Flutter app (`apps/flutter`) as its sole shipped client. There is no paid Anima service, no Anima account, and no Anima-operated hosted backend.

- **Your configuration, your providers.** If you configure third-party model, speech, or cloud providers, your use of them is governed by those providers' terms and policies, and any charges are charged by them, not by Project Anima.
- **Your machine, your responsibility.** Keep your device and daemon credentials (including the gateway `authToken`) secure. Binding the daemon gateway beyond loopback is your explicit choice and remains token-gated.
- **No telemetry.** The software contains no analytics or tracking services to opt out of.
- **Updates.** The software is developed in the open; no particular update cadence, platform, or feature availability is guaranteed, and retired surfaces (web/Electron builds, cloud sync) may not return.
- **AI features.** AI-generated output can be wrong. Verify important content before relying on it.

These terms may be updated by revising this page in the repository.
