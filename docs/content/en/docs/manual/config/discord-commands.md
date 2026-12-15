---
title: Discord Slash Commands
description: Discord is not live today; slash commands are not registered.
---

# Discord Slash Commands

> **Discord integration is not live today.** The former `anima-discord` crate retired in w7380; slash commands are **not** registered with Discord and there is no bot token setup that connects Anima to Discord today.

What does exist:

- Daemon `discord.status` / `discord.start` / `discord.stop` flag verbs (local flag only; replies report not connected).
- Secret-free daemon `discord` settings (token is write-only, never echoed back).
- Flutter modules editor for those settings (`apps/flutter/lib/features/modules/modules_screen.dart`).

Live truth: [airi-discord-integration skill](../../../../../../.agents/skills/airi-discord-integration/SKILL.md). Historical design bodies: [docs/archive](../../../../../archive/README.md).

The full historical guide text (intended command surface) is preserved in git history at commit `95aa9bd92` (pre-stub).
