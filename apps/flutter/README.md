# Anima — Flutter UI (desktop + mobile)

Flutter is the sole renderer. The Rust daemon (`crates/anima-daemon`) owns all
core state and business logic — settings, chat sessions, cards, memory,
providers, speech synthesis — and Flutter talks to it over the WebSocket
gateway (`airi-channel/1`). Flutter holds view state only; it is never a
second state writer. There is no web app: the former Vue/electrobun apps were
deleted, and git history is their only remaining reference.

Authoritative design contracts:
[`docs/design-flutter-godot-pivot.md`](../../docs/design-flutter-godot-pivot.md)
and [`docs/design-daemon-client.md`](../../docs/design-daemon-client.md).

## Layout

| Area | Files | Notes |
| --- | --- | --- |
| Entry + theme | `lib/main.dart`, `lib/app.dart`, `lib/theme/app_theme.dart` | Material 3 theme driven by daemon theme settings. |
| Navigation shell | `lib/navigation/navigation_shell.dart` | Seven destinations: Control, Chat, Settings, Connections, About, Stage, Speech. Labels come from `AppLocalizations` (`lib/l10n/app_en.arb`). |
| Feature screens | `lib/features/**` | Live RPC-backed screens: about, cards, chat, connections, data (vault), dating sim, home, memory, models, modules (MCP/ACP/Discord), onboarding, providers, sessions, settings, speech, stage, stickers. |
| Connection form | `lib/connection/connection_settings.dart`, `connection_settings_screen.dart` | Host/port/`ws`↔`wss`/token, validation, derived endpoint. |
| Daemon client | `lib/daemon_client/**` | Frame codec, transport abstraction, auth handshake, typed RPC, event subscription (`token.delta` streaming, re-subscribed after reconnect), backoff reconnect. |
| Shared widgets | `lib/ui/**` | Snackbar, loading placeholder, model stage, lip-sync bridge, shared `LaunchUrl` typedef (`lib/ui/launch_url.dart`). |
| Tests | `test/**` | 159 `*_test.dart` files plus `test/support/fakes.dart`; in-memory fake transport, no live daemon required for unit/widget tests. |

## How it talks to the daemon

Protocol is reused verbatim from `crates/anima-channel/src/wire.rs` — nothing
new is invented here:

- WebSocket path `/ws`, default port `6121` (`ConnectionSettings.defaultPort`;
  env override on the daemon side).
- **First frame must be auth**: `{"type":"auth","authToken":"…"}` (or the
  mirror `{"type":"module:authenticate","data":{"token":"…"}}`). Bad token →
  close 1008.
- JSON text frames only, 1 MiB cap. Loopback plaintext `ws://`; non-loopback
  forced `wss://` with the locally minted CA (fail-closed — the bearer token
  is never sent in cleartext).
- Replies carry `ok`, optional `data`/`error`, and echo the client-supplied
  `id`. Event frames arrive on the same socket via `event.subscribe`;
  chat tokens stream as `token.delta` events after the `chat.send` ack.
- Protocol identifier is the **literal carve-out `airi-channel/1`** — do not
  rename it to `anima-*` (wire version 1 stays additive).
- **Keepalive**: once authenticated, the client sends `{"type":"ping"}` every
  30 s (`DaemonClient.heartbeatInterval`); it stops on disconnect/reconnect
  and never runs pre-auth.

`DaemonTransport` (`lib/daemon_client/transport.dart`) is the only
socket-facing abstraction; `DirectWebSocketTransport` implements direct LAN/
loopback WS today. Flutter is a remote thin client in every topology — there
is no embedded core and no local mobile daemon.

## Toolchain and commands

Floors come from `pubspec.yaml`: Dart `>=3.13.0 <4.0.0`, Flutter `>=3.47.0`.

```sh
flutter pub get
flutter gen-l10n   # after editing lib/l10n/app_en.arb; never hand-edit generated files
flutter analyze
flutter test
```

Localization: `app_en.arb` is the only ARB template (`en` only). Add keys
there, run `flutter gen-l10n` from `apps/flutter`, and consume them via
`AppLocalizations.of(context)!.<key>`. Generated files are
`lib/l10n/app_localizations.dart` and `lib/l10n/app_localizations_en.dart`.

> **After `flutter gen-l10n`:** re-check the imports at the top of
> `lib/l10n/app_localizations.dart` — the Flutter SDK template can restore
> deprecated `flutter_localizations` imports for
> `GlobalMaterialLocalizations`/`GlobalCupertinoLocalizations`. Restore
> `package:material_ui/material_ui.dart` and
> `package:cupertino_ui/cupertino_ui.dart`, keep `flutter_localizations`
> narrowed to `show GlobalWidgetsLocalizations`, then run `flutter analyze`.

Desktop/mobile host scaffolding (`linux/`, `macos/`, `windows/`, `android/`,
`ios/`) is checked in. CI job `flutter-desktop-hosts` in
`.github/workflows/ci.yml` runs `flutter pub get`, `flutter analyze`, and
`flutter test` in `apps/flutter`; that is not release validation.

## Still deferred

- **Remote transports** (libp2p / Cloudflare Tunnel) for mobile: seams only
  (`airi-wxp.3.5`); direct LAN/loopback WS is what ships today.
- **Secure token storage**: the gateway token is held in memory only this
  session; Keychain/Keystore persistence (`airi-u71.6`) is not landed.
- **Packaging/signing and release pipelines** for desktop hosts.

Everything else above — settings, providers, memory, cards, sessions, chat
streaming, event subscription — is implemented against live daemon RPC verbs,
never a second Dart store.
