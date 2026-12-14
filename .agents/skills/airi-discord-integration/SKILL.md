---
name: airi-discord-integration
description: >-
  Wire/debug Rust Discord bot: anima-discord REST/gateway client, daemon
  discord.status/start/stop local flag, secret-free discord settings,
  Flutter modules editor. Slash commands and voice are absent; daemon WS
  transport uses airi-gateway-websocket-protocol.
---

# AIRI Discord Integration (Rust daemon + Flutter)

Rust daemon owns state; Flutter is the sole renderer. The live tree has no
slash-command registration, voice channel, or cloud relay.

## Surface coverage (check first)

| Operation | `crates/anima-discord` | Daemon | Flutter |
|---|---|---|---|
| REST | `DiscordRestClient::{get_gateway_url,get_current_bot_user,send_message,get_channel}` (`crates/anima-discord/src/client.rs`) | not wired | no caller |
| Gateway receive | `DiscordGatewayClient::{connect,next_event,resume,reconnect}`; `DiscordGatewayEvent::{Ready,Resumed,MessageCreate}` (`crates/anima-discord/src/gateway.rs`) | not wired | no caller |
| Settings | — | `DiscordSettings` (`crates/anima-core/src/settings.rs`) via `CoreService::discord_settings_get()` (`crates/anima-daemon/src/core.rs`) | `settingsGet/settingsSet('discord')` in `apps/flutter/lib/features/modules/modules_screen.dart` |
| Lifecycle | — | `discord.status/start/stop` handlers (`crates/anima-daemon/src/gateway.rs`) -> `CoreService::{discord_status,discord_set_running}` | `discordStatus/discordStart/discordStop()` (`apps/flutter/lib/daemon_client/daemon_client.dart`) |

Adding an operation means wiring every column, or stating the gap.

## Invariants

1. **Local flag only.** `discord.start/stop` call `discord_set_running()`,
   which flips in-memory `discord_running` and best-effort saves
   `discordRunning` into `settings/discord` (`let _ = store.save(...)`,
   errors ignored). There is no proof of restart persistence (no code
   rehydrates the flag), and no token read or gateway login. Replies are
   `{ok:true, connected:false, stub:true}`; `running=true` is never a
   live Discord login. `discord.status` is ungated and returns
   `DiscordStatusReply{running,hasToken}` (`crates/anima-channel/src/wire.rs`).
2. **Action gates (explicit).** `discord.start`, `discord.stop`, and every
   `settings.set` are wrapped in `gated(...)` -> `require_actions()`
   (`crates/anima-daemon/src/gateway.rs`): literal JSON `true` for
   `allowActions` is required on every bind, plus `allowRemoteActions:true`
   on a non-loopback hostname; missing/invalid config fails closed, and
   auth (`authToken`) stays separate. Additionally `settings.get('discord')`
   requires `allowActions` because `discord` is in
   `SECRET_SETTINGS_PROJECTIONS` (`settings_section_requires_actions()`,
   `crates/anima-daemon/src/core.rs`); its token-free projection is
   `DiscordSettings::public_view()` (`crates/anima-core/src/settings.rs`),
   exposing `hasToken` only.
3. **Token write-only.** Emit a token only via `buildDiscordPatch()` in
   `apps/flutter/lib/features/modules/discord_settings_patch.dart`: masked
   `token`/`hasToken` are dropped, a token is written only from a fresh
   non-blank `typedToken`, and enums are admitted only from
   `discordChoiceValues` (`executionMode`, `chatMode`, `voiceMode`,
   `voiceCall`). Never log/echo tokens.
4. **Never auto-connect.** `crates/anima-discord/src/lib.rs`: blocking
   `reqwest::blocking`/`tungstenite` pipe, no threads, no auto-reconnect,
   no retry/queue on `429` (`DiscordError::RateLimited`, `RateLimit`
   capture in `crates/anima-discord/src/client.rs`). Sends stay human-initiated.
5. **Trust gates when wiring receive:** check `MessageAuthor.bot`,
   `ownerUserId`, `dmsEnabled` before routing `MessageCreate` to chat.
6. **Transports:** Discord Gateway WS (opcode 0/6, HELLO/IDENTIFY/
   heartbeat in `crates/anima-discord/src/gateway.rs`) is not the
   daemon<->Flutter WS and not D-Bus.

## Wire changes

Change `DiscordStatusReply` (`crates/anima-channel/src/wire.rs`) and its
Dart twin together; run the shared conformance commands from
`.github/workflows/ci-wire-conformance.yml` (see Verify).

## Verify

1. `cargo test -p anima-discord --locked --test rest --test gateway`
   (repo root) — expected: `crates/anima-discord/tests/rest.rs` and
   `crates/anima-discord/tests/gateway.rs` pass on local mocks, no network/token.
2. `cargo test -p anima-daemon --bin anima-daemon discord_lifecycle_verbs_are_gated_and_status_is_token_free`
   (repo root) — expected: `crates/anima-daemon/src/gateway_contract_tests.rs:1380`
   passes: start/stop gated, status token-free.
3. `cargo test -p anima-channel --locked --test golden_fixtures` and refresh check
   `cargo run -p anima-channel --locked --example export-golden-fixtures -- --check`
   — expected: `crates/anima-channel/tests/golden_fixtures.rs` passes,
   fixtures under `crates/anima-channel/fixtures/golden/` current.
4. `flutter test test/golden_fixtures_test.dart` (cwd `apps/flutter`) —
   expected: same fixtures parse in Dart.
5. `flutter test test/modules_discord_editor_test.dart` (cwd
   `apps/flutter`) — expected: masked PATCH never wipes the token;
   `modules-discord-status/-start/-stop` controls render.
