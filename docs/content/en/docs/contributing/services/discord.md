---
title: Discord Bot
description: Contribute to Project Anima
---

> **RETIRED (wave58, 2026-12-14; updated w7383):** the standalone `services/discord-bot` TS service and its `@proj-anima/discord-bot` workspace command were deleted with the TS tree, and the Rust `crates/anima-discord/` crate (REST + Gateway client) that succeeded it retired in w7380. Today only the daemon `discord.*` flag stub plus the Flutter Connections settings (`apps/flutter/lib/features/connections/`) survive — configure the bot token there, not via a sidecar `.env`, and expect "not connected". Body below retained as history only.

### Discord bot integration

```shell
cd services/discord-bot
```

Configure `.env`

```shell
cp .env .env.local
```

Edit the credentials in `.env.local`.

Run the bot

```shell
(deleted TS workspace command)
```

::: tip

For [@antfu/ni](https://github.com/antfu-collective/ni) users, you can

```shell
nr -F @proj-anima/discord-bot dev
```

:::
