# AIRI Documentation — Start Here

This directory is the engineering record of AIRI. `README.md` (this file) states the
architecture philosophy and maps everything else. When a doc here contradicts the code,
the code wins — and the doc gets fixed.

## One Rust app, one local runtime

The [migration contract](../ARCHITECTURE.md) targets **anomalyco/Rune**, not the scripting language of the same name. `apps/anima` owns the host and views; `crates/anima-runtime` orchestrates the local profile and reuses the domain, engine and storage crates. Views call typed operations directly. They do not start or connect to another Anima process. The [feature checklist](./feature-parity-checklist.md) separates the native preview from the historical baseline.

## Rules for contributors

1. Follow the actual screen action through the typed operation into the domain owner. Preserve cancellation, consent, scope and failure recovery. Share existing Rust types, not protocol envelopes.
2. Consult the [project skills](./project-specialized-skills.md), [peer decision protocol](../AGENTS.md#horizontal-decisions-and-voting) and [migration cycle](./agents/hillclimb-cycle.md). The [runbook](./agents/hillclimb-runbook.md) covers Rune scene PNGs and evidence.
3. Update the [persistence inventory](./data-catalog.md) for stored-key changes. Use old [gateway](./design-daemon-gateway.md) and [Flutter](./design-flutter-godot-pivot.md) flows for behavioral comparison only. Preserve their trust gates while legacy consumers remain.

## Scoped verification

Use named runtime and view targets from the repository root. See [AGENTS.md §8](../AGENTS.md#8-proportional-validation) and the [verification guide](../.agents/skills/airi-codebase-verification/SKILL.md). Keep fixture evidence separate from manual device checks.

Only for legacy wire changes, Rust and Flutter share serde JSON fixtures in `crates/anima-channel/fixtures/golden/`. Run all three checks.

| Working directory | Command |
| --- | --- |
| Repository root | `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` |
| Repository root | `cargo test -p anima-channel --locked --test golden_fixtures` |
| `apps/flutter` | `flutter test test/golden_fixtures_test.dart` |

## How docs/ is organized

- **Current implementation guides** — start with the [Rune and runtime skill catalog](./project-specialized-skills.md)
  or the [live skill map](./rosetta-stone.md#rune-and-runtime-skill-map). The numbered
  Rosetta Stone sections also preserve historical TypeScript paths. See [retired topics](./project-specialized-skills.md#retired-topics)
  for former guides and their current counterparts where available.
- **Engineering references** include the [data catalog](./data-catalog.md). The old JS/Vitest testing guide is historical. The [native ledger](./rune-test-parity.jsonl) records individual risks and their status.
- **Migration history** includes `settings-yaml.md`, `port-manifest/features.md` (RETIRED/historical port manifest) and the [Godot renderer spike](./research-godot-renderer-spike.md) (retired research, retained as historical context). The former Vue, Electrobun and Capacitor clients survive in version history.
- **Architecture blueprints** — how things work today or the approved design for what
  lands next. Prefixes: `arch-*` (subsystem architecture), `design-*` (feature/system
  design; the authoritative ones), `research-*` / `analysis-*` / `blueprint-*`
  (investigations and viability reports), `feat-*`, `catalog-*`.
  The [old provider catalog](./provider-catalog.md) is historical. Use the
  [provider registry guide](../.agents/skills/airi-provider-core-registry/SKILL.md)
  for supported APIs and local engines.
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

- [Live2D rendering and DSL history](../.agents/skills/airi-character-rendering/SKILL.md#live2d-and-the-retired-dsl) — the Rust DSL retired in w7387. Native rendering requires a user-fetched Cubism Core.
- Stage and scenes — `apps/anima/src/stage/`, `crates/anima-runtime/src/scenes.rs`. Compare `apps/flutter/lib/features/stage/` for earlier caption and background behavior.
- TTS transformer (UST) — [`apps/flutter/lib/speech/ust_transform.dart`](../apps/flutter/lib/speech/ust_transform.dart) (port of the deleted `applyUSTTransformations`); Rust speech in `crates/anima-speech/`.
- Storage / providers / text journal — Rust `crates/anima-store/`, `crates/anima-core/src/memory/`; the former `packages/stage-ui/src/database/` docs were deleted with that package.
- Card handling spans `apps/anima/src/library.rs`, `crates/anima-runtime/src/cards.rs` and `crates/anima-core/src/cards.rs`. See the [original ownership decision](./decision-card-ownership.md) for historical context.
- Content manual (user-facing stubs) — [`docs/content/en/docs/manual/`](./content/en/docs/manual/) — short stubs that link out to the code-colocated documents above.

### Design history

`design-agentic-os.md` records the rationale for daemon-owned presence and autonomy. `plan-flutter-native-model-rendering.md` documents the original rendering plan. For current implementation paths, use the [live skill map](./rosetta-stone.md#rune-and-runtime-skill-map).
