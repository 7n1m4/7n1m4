> **Under construction.** Anima is experimental and is not a daily driver.

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/d82c3798-639d-4b2c-a883-9f8da95c66e3" />

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/543333c3-4a81-48e6-8cf9-063580cef1f0" />

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/ded1590f-aad9-4ace-b3f2-42f8c517f29e" />

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/1bcc3281-86c2-4cd1-abdb-cb87e4147887" />

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/5cd519a9-95c9-42b2-8009-3d09e02bba6f" />

<img width="1493" height="640" alt="image" src="https://github.com/user-attachments/assets/1587e0fb-b813-479a-9cb8-75f904826a2d" />

### Project Anima is a cross-platform local-first app for AI characters using [Rune](https://github.com/anomalyco/rune).

Use a native Wayland session and an isolated, disposable profile. From the
workspace root, with Rust, the native build toolchain and audio libraries installed:

```sh
cargo run --locked -p anima-app --bin anima -- --profile "$(mktemp -d)"
```

Keep the directory path if you want to reopen that preview. Do not point it at
an installed profile. No Flutter client, Anima service, pairing or gateway is
needed. Rune views call typed runtime operations in the same process. For
an offscreen preview without a live session, see [the wave cycle skill](./.agents/skills/anima-wave-parity/SKILL.md).

For chat, open **Providers** and select a local engine or an account that uses
an OpenAI-compatible API. Configure transcription and speech separately in
**Voice**. Gemini Live and remote inference adapters that require a different
API are retired. If a saved provider is unavailable,
[choose a supported account and model](./docs/content/en/docs/manual/config/index.md#choose-a-chat-provider-in-the-rune-preview)
for that task. You don't need to delete the old account.

The [architecture](./ARCHITECTURE.md) defines the replacement and its release
gates. The [feature checklist](./docs/feature-parity-checklist.md) distinguishes
native evidence from earlier Flutter coverage. The existing Flutter/daemon build
remains a regression reference until cutover, not a fallback in the Rust app.

## Legacy reference: Flutter and the Rust daemon

The earlier build connects Flutter to a separate service over an authenticated
WebSocket. See the [gateway protocol skill](./.agents/skills/anima-gateway-websocket-protocol/SKILL.md).
The scope and
two-terminal instructions below describe that build only.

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

## Running the legacy reference on Linux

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
| [apps/anima](./apps/anima/) | Rust application, Rune views, desktop and mobile hosts |
| [crates/anima-runtime](./crates/anima-runtime/) | Profile ownership and typed, in-process operations |
| [crates/anima-types](./crates/anima-types/) | Shared values used by multiple domain owners |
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
[verification guide](./.agents/skills/anima-codebase-verification/SKILL.md).

### Native checks

```sh
cargo test --locked -p anima-runtime --test chat
cargo test --locked -p anima-app --features ui-test --test chat
```

### Storage and legacy backend checks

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
  [skill catalog](./docs/project-specialized-skills.md). Trace changes from a Rune
  action to its runtime owner and back. Update the checklist with actual evidence.
- Preserve local-first ownership. Route shared changes through the runtime.
  A hosted provider can receive request data, so review its terms before use.
- For the legacy build, keep the [gateway trust gates](./.agents/skills/anima-gateway-websocket-protocol/SKILL.md).
  Authenticate even on loopback. Beyond loopback, use `wss://` and verify the daemon's
  CA certificate. Keep the gateway off the public internet.
- Gated operations require explicit `allowActions` permission. A non-loopback bind
  also requires `allowRemoteActions` for those operations. Do not restore remote sync.
- Keep gateway tokens, provider keys, private keys and personal data out of source
  control, logs, screenshots and issue reports.

## Licensing

Anima's Rust workspace, Flutter client and native rendering plugin are licensed
under the [MIT License](./LICENSE). Include the copyright and permission notices
with copies or substantial portions of the software.

Third-party dependencies, fonts and assets have their own terms. Review the
[distribution notices](./THIRD_PARTY_NOTICES.md) before redistributing a build.
