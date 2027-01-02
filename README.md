<img width="1086" height="1448" alt="image" src="https://github.com/user-attachments/assets/16a95f09-0a89-4796-833c-b05610dc6202" />

> **PoC under active redesign phase.**  Expect nothing to work, this way disappointment will never hit you :3 

# Project AnimA is a cross-platform app for AI characters

<img width="1671" height="941" alt="image" src="https://github.com/user-attachments/assets/0c8c6aa6-a5a2-4526-8c03-156e06738a17" />

## Quick Start

<!-- TODO: interactive video demo -->

Use a native Wayland session and an isolated, disposable profile. From the
workspace root, with Rust, the native build toolchain and audio libraries installed:

```sh
cargo run --locked -p anima-app --bin anima -- --profile "$(mktemp -d)"
```

Keep the directory path if you want to reopen that preview. Do not point it at
an installed profile. No Flutter client, AnimA service, pairing or gateway is
needed. Rune views call typed runtime operations in the same process. For
an offscreen preview without a live session, see [the wave cycle skill](./.agents/skills/anima-wave-parity/SKILL.md).

For chat, open **Providers** and select a local engine or an account that uses
an OpenAI-compatible API. Configure transcription and speech separately in
**Voice**. Gemini Live and remote inference adapters that require a different
API are retired. If a saved provider is unavailable,
[choose a supported account and model](./docs/content/en/docs/manual/config/index.md#choose-a-chat-provider-in-the-rune-preview)
for that task. You don't need to delete the old account.

## Avatar Formats

<img width="1672" height="941" alt="image" src="https://github.com/user-attachments/assets/7add503e-8017-457e-bbd4-83cef626a2a0" />

The stage renders VRM (glTF 2.0), Inochi2D puppets (`.inp`/`.inx`) and layered
Tachie portraits. Live2D/Cubism, Spine and MMD are not supported. Convert an old
asset with the [Blender VRM Add-on](https://vrm-addon-for-blender.info/) or
[Inochi Creator](https://github.com/Inochi2D/inochi-creator). The
[avatar stage design](./docs/design-vrm-only-build.md) lists the supported
formats and the attribution.

The [architecture](./AGENTS.md#12-repository-and-dependency-direction) defines the replacement and its release
gates. The [feature checklist](./docs/feature-parity-checklist.md) distinguishes
native evidence from earlier Flutter coverage.

## Repository Map

<img width="1703" height="924" alt="image" src="https://github.com/user-attachments/assets/2a86597a-d002-443a-88a7-28efae8b4939" />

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

## Development and Testing

<img width="1915" height="821" alt="image" src="https://github.com/user-attachments/assets/c5731ce3-41a4-4a3f-a6bf-5205997e5f65" />

Run checks for the affected component. For broader changes, see
[AGENTS.md §8](./AGENTS.md#8-proportional-validation) and the
[verification guide](./.agents/skills/anima-codebase-verification/SKILL.md).

### Native checks

```sh
cargo test --locked -p anima-runtime --test chat
cargo test --locked -p anima-app --features ui-test --test chat
```

## Git Odyssey: From Electroslave to Rustamaster

<img width="1914" height="822" alt="image" src="https://github.com/user-attachments/assets/de3320a9-c809-4989-bae6-c60cf0078af9" />

**Master ETA ~40% into ERA 4.**  Most things are broken as of now :c At least this repo provides some historic value as of one of least efficient way to burn tokens?

- Project AnimA is an open source R&D prototype, no contributions/PRs/issues/bugreports accepted by 7n1m4 labs! Use it at your own risk!
- Code is licensed under MIT unless stated otherwise, so feel free to tinker in your fork! But do include copyright and permission notices
with copies or substantial portions of the software.

<!--
Third-party dependencies, fonts and assets have their own terms. Review the ToS before redistributing a build.
-->
<a href="https://visitorbadge.io/status?path=https%3A%2F%2Fgithub.com%2F7n1m4">
  <img src="https://api.visitorbadge.io/api/visitors?path=https%3A%2F%2Fgithub.com%2F7n1m4&label=my%20little%20clicks%20counter&labelColor=%23132136&countColor=%237c3aed" />
</a>

##  Key Performance Indicators

<img width="1672" height="941" alt="image" src="https://github.com/user-attachments/assets/ba09e4e2-5689-4261-9db7-a3968a8785b5" />
