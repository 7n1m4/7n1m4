<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# anima-discord

Anima Discord bot — blocking REST client plus v10 Gateway WebSocket slice.

**Not yet wired to the daemon (honest STUB).** The crate builds and tests
standalone, but no `anima-daemon` verb performs a network login: the daemon's
`discord.start`/`discord.stop` verbs (`crates/anima-daemon`) flip a persisted
local flag only — no token is read, no `DiscordGatewayClient` is created, and
`discord.status.running` means "flag set", not "connected to Discord". The
real gateway connect lives in this crate (`DiscordGatewayClient::connect`)
with no daemon caller yet, so the bot never connects on its own. Any UI label
must say so (e.g. "Discord flag on/off (not connected)") until daemon wiring
lands.