# Project Anima

Project Anima is a local-first runtime for AI characters. A character's conversations,
memories and settings live in a background service that can keep running when you
close the UI.

> **Under construction.** Anima is experimental and is not a daily driver.
> The instructions below cover development from source on Linux.

## Architecture

The Rust daemon, `anima-daemon`, owns application state and business logic. Flutter
is the sole desktop and mobile renderer. As a thin client, it manages view state,
local audio and native character rendering without becoming a competing writer to
the daemon's store. Requests, replies and events travel over an authenticated
WebSocket gateway. The Rust types in `anima-channel` define the serde JSON wire
format, and Rust and Dart check it against the same golden fixtures. The former
Vue web and Electrobun desktop clients are retired.

```text
Flutter UI and native plugins
          ↕
Flutter daemon client
          ↕  authenticated WebSocket · serde JSON
anima-daemon gateway  ↔  anima-core  ↔  anima-store (SQLite)
```

On Linux the session D-Bus interface `org.moeru.airi.Daemon1` provides gateway
configuration and discovery. Application requests still go over WebSocket.
See the [gateway design](./docs/design-daemon-gateway.md) and the
[Flutter client contract](./docs/design-flutter-godot-pivot.md).

## Current scope

- **Chat and continuity.** The client can stream replies, cancel a turn and browse
  sessions. The daemon manages character cards, conversation history and memory.
- **Configuration.** Flutter provides controls for connections, providers and
  settings. Generating replies requires a configured model provider.
- **Character presentation.** Flutter hosts the stage and native rendering plugin.
  Rendering support varies by platform and model format. Local speech playback
  and lip sync for completed replies require a Piper setup with `PIPER_MODEL` set.

Use the **Flutter column** in the [feature parity checklist](./docs/feature-parity-checklist.md)
to check a specific capability. Some rows describe partial implementations or
stubs. A daemon operation alone does not establish that a user can reach it in Flutter.

## Quick start on Linux

Use two terminals in the same desktop session. Start each at the repository root.

### Prerequisites

- **Backend** — stable Rust with Cargo, a C/C++ toolchain, `pkg-config`, D-Bus and
  ALSA development files, and a running user D-Bus session.
- **Client** — Flutter 3.47.0 or newer with Dart 3.13.0 or newer and below 4.0.0,
  as specified in the [app manifest](./apps/flutter/pubspec.yaml). Set up Flutter's
  Linux desktop toolchain, including Clang, CMake, Ninja, GTK 3 and GLib development
  files. Linux gateway discovery uses `busctl`.

### 1. Start the daemon

In the first terminal, run the daemon in the foreground and leave it running.
If the daemon already owns the session bus name, use that instance.

```sh
cargo run -p anima-daemon --locked -- --foreground
```

The default local endpoint is `ws://127.0.0.1:6121/ws`. Existing configuration can
change the address or enable TLS.

### 2. Build the native renderer and launch Flutter

In the second terminal, build the Rust library before starting Flutter. The
[Linux plugin](./packages/flutter_anima_render/linux/CMakeLists.txt) looks for
`libanima_render.a` and the C++ backend archives under the workspace's `target/`.

```sh
cargo build --locked -p anima-render --lib
cd apps/flutter
flutter pub get
flutter run -d linux
```

### 3. Connect to the local gateway

1. Open **Connections** and choose **Detect from daemon** to fill in the endpoint.
   Discovery deliberately leaves the **Auth token** field alone.
2. Enter the daemon's `authToken` in that field. The default Linux configuration is
   `$XDG_DATA_HOME/airi-slint/server-channel/config.json`, with `~/.local/share` as
   the default data directory. `AIRI_SERVER_CHANNEL_CONFIG` overrides the file path.
   Keep this file private.
3. Choose **Connect**. Authentication and permission to perform actions are separate.
   A connected client can still receive an actions-disabled error.

## Repository map

| Path | Responsibility |
| --- | --- |
| [Cargo.toml](./Cargo.toml) | Rust workspace members and shared dependencies |
| [crates/anima-daemon](./crates/anima-daemon/) | [Process entry point](./crates/anima-daemon/src/main.rs), session integration and [gateway dispatch](./crates/anima-daemon/src/gateway.rs) |
| [crates/anima-channel](./crates/anima-channel/) | Authentication, WebSocket transport and [wire types](./crates/anima-channel/src/wire.rs) |
| [crates/anima-core](./crates/anima-core/) | Character, chat, memory and settings logic |
| [crates/anima-store](./crates/anima-store/) | SQLite persistence |
| [apps/flutter](./apps/flutter/) | [App entry point](./apps/flutter/lib/main.dart), [daemon client](./apps/flutter/lib/daemon_client/) and [feature screens](./apps/flutter/lib/features/) |
| [crates/anima-render](./crates/anima-render/) and [flutter_anima_render](./packages/flutter_anima_render/) | Native rendering library and Flutter plugin |
| [docs](./docs/README.md) | Architecture, engineering guides and decision history |

## Development and testing

Run checks for the affected component. For broader changes, see
[AGENTS.md §8](./AGENTS.md#8-proportional-validation) and the
[verification guide](./.agents/skills/airi-codebase-verification/SKILL.md).

### Backend checks

From the repository root, select the affected crate or test filter. For example,
these commands cover storage and daemon gateway tests respectively.

```sh
cargo test -p anima-store --locked
cargo test -p anima-daemon --locked gateway
```

### Flutter checks

From `apps/flutter` after `flutter pub get`, run analysis and the relevant test file.
Use `flutter test` for the full app suite.

```sh
flutter analyze
flutter test test/protocol_test.dart
```

### Wire changes

Run all three checks against the [shared JSON fixtures](./crates/anima-channel/fixtures/golden/).
The first checks for stale fixtures, the second checks Rust round trips and the
third checks the Dart codec.

| Working directory | Command |
| --- | --- |
| Repository root | `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` |
| Repository root | `cargo test -p anima-channel --locked --test golden_fixtures` |
| `apps/flutter` | `flutter test test/golden_fixtures_test.dart` |

## Contributing and security

- Read [AGENTS.md](./AGENTS.md) and the relevant guides in the
  [skill catalog](./docs/project-specialized-skills.md). Trace changes through the
  daemon handler, Dart client and a production screen. Update the parity checklist
  when coverage changes.
- Preserve local-first ownership. Route shared state changes through the daemon.
  A hosted provider can receive request data, so review its terms before use.
- Keep the [gateway trust gates](./.agents/skills/airi-gateway-websocket-protocol/SKILL.md).
  Authenticate even on loopback. Beyond loopback, use `wss://` and verify the daemon's
  CA certificate. Keep the gateway off the public internet.
- Gated operations require explicit `allowActions` permission. A non-loopback bind
  also requires `allowRemoteActions` for those operations. Keep remote sync opt-in.
- Keep gateway tokens, provider keys, private keys and personal data out of source
  control, logs, screenshots and issue reports.

## Licensing

Anima's Rust workspace, Flutter client and native rendering plugin are licensed
under the [MIT License](./LICENSE). Include the copyright and permission notices
with copies or substantial portions of the software.

Third-party dependencies, fonts and assets have their own terms. Review the
[distribution notices](./THIRD_PARTY_NOTICES.md) before redistributing a build.
