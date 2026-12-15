# AIRI Documentation — Start Here

This directory is the engineering record of AIRI. `README.md` (this file) states the
architecture philosophy and maps everything else. When a doc here contradicts the code,
the code wins — and the doc gets fixed.

## Rust daemon and Flutter client

The long-lived Rust daemon owns application state and business logic. Flutter provides the desktop and mobile UI, including native character rendering. It keeps view state and handles local audio and rendering. Closing a window leaves the daemon running.

```mermaid
graph LR
  ui["Flutter features"] <--> client["Flutter daemon client"]
  client <-->|"WebSocket · serde JSON"| gateway["anima-daemon gateway"]
  gateway <--> core["anima-core"]
  core <--> store["anima-store"]
```

`anima-channel` defines the wire contract. `anima-daemon` hosts the authenticated WebSocket gateway on port 6121, using loopback by default and `wss://` beyond loopback. Keep the [gateway trust gates](./design-daemon-gateway.md) in place. See the [Flutter client contract](./design-flutter-godot-pivot.md) and [feature checklist](./feature-parity-checklist.md) for UI responsibilities and coverage.

## Rules for contributors

1. Define request, response and event shapes in `crates/anima-channel/src/wire.rs`. Follow dispatch through `crates/anima-daemon/src/gateway.rs` to the Rust implementation.
2. Trace the Dart codec and calls through `apps/flutter/lib/daemon_client/` to a production consumer in `apps/flutter/lib/features/`. See the [RPC](../.agents/skills/airi-daemon-rpc/SKILL.md) and [event](../.agents/skills/airi-daemon-events/SKILL.md) guides.
3. Follow the [settings guide](../.agents/skills/airi-settings/SKILL.md) from `crates/anima-core/src/settings.rs` to the Flutter settings catalog. Update the [persistence inventory](./data-catalog.md) when stored keys change.

## Scoped verification

Start with the affected crate from the repository root, for example `cargo test -p anima-store --locked`. For Dart changes, run `flutter analyze` and the affected `flutter test` files from `apps/flutter`. See [AGENTS.md §8](../AGENTS.md#8-proportional-validation) and the [verification guide](../.agents/skills/airi-codebase-verification/SKILL.md) for broader changes.

For wire changes, Rust and Flutter share serde JSON fixtures in `crates/anima-channel/fixtures/golden/`. Run all three checks.

| Working directory | Command |
| --- | --- |
| Repository root | `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` |
| Repository root | `cargo test -p anima-channel --locked --test golden_fixtures` |
| `apps/flutter` | `flutter test test/golden_fixtures_test.dart` |

## How docs/ is organized

- **Current implementation guides** — start with the [Rust and Flutter skill catalog](./project-specialized-skills.md)
  or the [live skill map](./rosetta-stone.md#live-rust-and-flutter-skill-map). The numbered
  Rosetta Stone sections also preserve historical TypeScript paths. See [retired topics](./project-specialized-skills.md#retired-topics)
  for former guides and their current counterparts where available.
- **Engineering references** include the [data catalog](./data-catalog.md). ([testing parity guide](./project-testing-parity.md) is **RETIRED/historical** — it catalogues the deleted JS/Vitest suite; current verification is Rust/Flutter per “Scoped verification” above and `.agents/skills/airi-codebase-verification/SKILL.md`.)
- **Migration history** includes `settings-yaml.md`, `port-manifest/features.md` (RETIRED/historical port manifest) and the [Godot renderer spike](./research-godot-renderer-spike.md) (retired research, retained as historical context). The former Vue, Electrobun and Capacitor clients survive in version history.
- **Architecture blueprints** — how things work today or the approved design for what
  lands next. Prefixes: `arch-*` (subsystem architecture), `design-*` (feature/system
  design; the authoritative ones), `research-*` / `analysis-*` / `blueprint-*`
  (investigations and viability reports), `feat-*`, `catalog-*`, `provider-catalog.md`.
  A `design-*` / `decision-*` file whose filename names a retired renderer is a
  historical record: it carries a status banner and is not an active contract.
- **Active proposals** (`proposal-*`, `project-*`): RFCs and plans still being executed.
  When one ships or dies, it moves to `archive/` and gets a row in
  [`archive/README.md`](./archive/README.md).
- **History**: `archive/` — completed handoffs, point-in-time model reviews, resolved
  bug investigations, superseded proposals, and the Qt→Slint port record
  (`archive/qt-port/`). The archive README indexes every entry.
- **Docs content**: `content/en` holds user-facing guides for the external docs site (Flutter About links out via url_launcher; there is no in-app docs viewer); technical root docs remain in `docs/*.md`.

## Migrated to code docs

Architecture-only Markdown policy: `docs/` keeps architecture, decisions and history; per-feature technical detail lives beside the code it documents. The specs for the systems below moved into code-colocated documents that are now the source of truth — the `docs/` files that used to hold them are architecture pointers only.

- Live2D DSL / runtime — RETIRED w7387 (`crates/anima-core/src/live2d_dsl/` deleted); see airi-live2d-dsl-interpreter pointer; Live2D rendering license-gated stub
- Captions & scenes — Flutter stage (`apps/flutter/lib/features/stage/`); the former `packages/stage-ui/src/components/scenes/` docs were deleted with that package.
- TTS transformer (UST) — [`apps/flutter/lib/speech/ust_transform.dart`](../apps/flutter/lib/speech/ust_transform.dart) (port of the deleted `applyUSTTransformations`); Rust speech in `crates/anima-speech/`.
- Storage / providers / text journal — Rust `crates/anima-store/`, `crates/anima-core/src/memory/`; the former `packages/stage-ui/src/database/` docs were deleted with that package.
- [Card ownership](./decision-card-ownership.md) spans `crates/anima-core/src/cards.rs` and the Flutter UI in `apps/flutter/lib/features/cards/`. See the [retired topics index](./project-specialized-skills.md#retired-topics) for the historical image journal.
- Content manual (user-facing stubs) — [`docs/content/en/docs/manual/`](./content/en/docs/manual/) — short stubs that link out to the code-colocated documents above.

### Design history

`design-agentic-os.md` records the rationale for daemon-owned presence and autonomy. `plan-flutter-native-model-rendering.md` documents the original rendering plan. For current implementation paths, use the [live skill map](./rosetta-stone.md#live-rust-and-flutter-skill-map).
