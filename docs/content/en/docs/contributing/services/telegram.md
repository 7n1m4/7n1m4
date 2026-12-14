---
title: Telegram Bot
description: Contribute to Project Anima
---

### Telegram bot integration

A Postgres database is required.

```shell
cd services/telegram-bot
docker compose up -d
```

Configure `.env`

```shell
cp .env .env.local
```

Edit the credentials in `.env.local`.

Migrate the database

```shell
(deleted TS workspace command)
(deleted TS workspace command)
```

Run the bot

```shell
(deleted TS workspace command)
```

::: tip

For [@antfu/ni](https://github.com/antfu-collective/ni) users, you can

```shell
nr -F @proj-anima/telegram-bot dev
```

:::
