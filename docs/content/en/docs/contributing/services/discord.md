---
title: Discord Bot
description: Discord is not live today; stub surface only.
---

# Discord Bot

> **Discord integration is not live today.** The former `anima-discord` crate (REST + Gateway client) retired in w7380; slash commands, voice, and any live gateway login are absent.

What does exist:

- Daemon `discord.status` / `discord.start` / `discord.stop` flag verbs (local flag only; replies report not connected).
- Secret-free daemon `discord` settings (token is write-only, never echoed back).
- Flutter modules editor for those settings (`apps/flutter/lib/features/modules/modules_screen.dart`).

Live truth: [airi-discord-integration skill](../../../../../../.agents/skills/airi-discord-integration/SKILL.md). Historical design bodies: [docs/archive](../../../../../archive/README.md).

The full historical guide text is preserved in git history at commit `95aa9bd92` (pre-stub).
