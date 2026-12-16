---
name: airi-discord-integration
description: >-
  Wire/debug the Discord stub surface: daemon discord.status/start/stop
  local flag, secret-free discord settings, Flutter modules editor. The
  former anima-discord REST/gateway crate is retired; slash commands and
  voice are absent; daemon WS transport uses airi-gateway-websocket-protocol.
---

# AIRI Discord Integration (Rust daemon + Flutter)

Rust daemon owns state; Flutter is the sole renderer. The live tree has no
slash-command registration, voice channel, or cloud relay.

## Surface coverage (check first)

| Operation | Daemon | Flutter |
|---|---|---|
| REST / gateway receive | **no engine**: the former `crates/anima-discord` crate (`DiscordRestClient`, `DiscordGatewayClient`) was retired in w7380 Rb; nothing constructs a Discord client | no caller |
| Settings | `DiscordSettings` (`crates/anima-core/src/settings.rs`) via `CoreService::discord_settings_get()` (`crates/anima-daemon/src/core.rs`) | `settingsGet/settingsSet('discord')` in `apps/flutter/lib/features/modules/modules_screen.dart` |
| Lifecycle | `discord.status/start/stop` handlers (`crates/anima-daemon/src/gateway.rs`) -> `CoreService::{discord_status,discord_set_running}` (flag only, replies are stub-shaped) | `discordStatus/discordStart/discordStop()` (`apps/flutter/lib/daemon_client/daemon_client.dart`) |

Adding an operation means building the engine and wiring every column, or stating the gap. If Discord wiring is ever scheduled, the retired crate is restorable from git history; the settings/editor surface below was deliberately kept.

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
4. **Never auto-connect.** There is no Discord client in the tree: nothing auto-connects, retries, or queues. Any future engine must stay caller-driven with no auto-reconnect, and sends stay human-initiated.
5. **Trust gates when wiring receive:** before routing any future `MessageCreate` to chat, check `MessageAuthor.bot`, `ownerUserId`, `dmsEnabled`.
6. **Transports:** there is no Discord Gateway WS in the tree today (the retired crate's opcode 0/6 HELLO/IDENTIFY/heartbeat is gone with it). The daemon<->Flutter WS is a different transport and is not D-Bus.

## Wire changes

Change `DiscordStatusReply` (`crates/anima-channel/src/wire.rs`) and its
Dart twin together; run the shared conformance commands from
`.github/workflows/ci-wire-conformance.yml` (see Verify).

## Verify

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-daemon --bin anima-daemon discord_lifecycle_verbs_are_gated_and_status_is_token_free` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

1. `cargo test -p anima-daemon --bin anima-daemon discord_lifecycle_verbs_are_gated_and_status_is_token_free`
   (repo root) — expected: `crates/anima-daemon/src/gateway_contract_tests.rs` passes: start/stop gated, status token-free. (The former `cargo test -p anima-discord` crate tests retired with the crate.)
2. `cargo test -p anima-channel --locked --test golden_fixtures` and refresh check
   `cargo run -p anima-channel --locked --example export-golden-fixtures -- --check`
   — expected: `crates/anima-channel/tests/golden_fixtures.rs` passes,
   fixtures under `crates/anima-channel/fixtures/golden/` current.
3. `flutter test test/golden_fixtures_test.dart` (cwd `apps/flutter`) —
   expected: same fixtures parse in Dart.
4. `flutter test test/modules_discord_editor_test.dart` (cwd
   `apps/flutter`) — expected: masked PATCH never wipes the token;
   `modules-discord-status/-start/-stop` controls render.
