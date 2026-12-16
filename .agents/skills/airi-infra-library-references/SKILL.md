---
name: airi-infra-library-references
description: >-
  Reconcile Rust workspace and Flutter dependency pins against Cargo.lock and
  pubspec.lock, inspect consumers before bumps, and tighten docs prose.
  Daemon/anima-channel protocol and Flutter renderer boundaries stay in peers.
---

# AIRI Infra & Library References

The Rust daemon (`crates/anima-daemon`) owns state and business logic and
hosts the gateway; `crates/anima-channel` defines the wire protocol. Flutter
(`apps/flutter`) is the sole renderer on desktop and mobile and a thin
WebSocket client of that gateway. See `docs/README.md`. This skill covers
only manifest/lockfile reconciliation and prose; domain behavior lives in peers.

## Manifests promise ranges; lockfiles resolve them

| Manifest | Declared | Resolved in lockfile |
| :--- | :--- | :--- |
| `Cargo.toml` `[workspace.dependencies]` | `serde = "1"` | `Cargo.lock`: serde 1.0.229 |
| `apps/flutter/pubspec.yaml` | `web_socket_channel: ^3.0.0` | `apps/flutter/pubspec.lock`: 3.0.3 |

Invariants:

- Never hand-edit `Cargo.lock` or `apps/flutter/pubspec.lock`; change the
  manifest, then let cargo/pub regenerate the lockfile.
- A manifest/lockfile mismatch is the symptom (stale resolution, failed
  update), not something to patch around: re-resolve deliberately and review
  the lock diff.
- Workspace crates inherit ranges from `[workspace.dependencies]`; a
  crate-local re-pin that diverges is a suspect, not a convenience.
- `pubspec.yaml` forbids embedded-core bridges: transport is
  `web_socket_channel` only, and rendering is the path dep
  `flutter_anima_render`. Bundled notices are copies: edit the repository-root
  `THIRD_PARTY_NOTICES.md` / `LICENSES/` and re-copy into
  `apps/flutter/assets/notices/` per that directory's `README.md`; never edit
  the copies.

## Before bumping any pin

1. Find the owning manifest entry (`Cargo.toml` or `pubspec.yaml`) and the
   resolved version in the matching lockfile; note exact vs ranged.
2. Inspect consumers: search the workspace crates / `apps/flutter/lib` for
   the package's symbols and features in use. Check for comments in
   `Cargo.toml` recording shared-major constraints (e.g. the `cpal` note
   shared by `rodio`/`anima-stt`/`anima-speech`, the dual rustls providers).
3. Watch feature creep: the root manifest lists features additively and does
   not set `default-features = false` for `reqwest` or `image`, so defaults
   stay on; adding a feature, or a crate enabling one downstream, changes the
   build, not just the version. Check the features actually resolved for
   touched consumers (`cargo tree -f "{p} {f}"`) before assuming a restricted set.
4. Bump one pin, regenerate only its lockfile, and read the lock diff for
   transitive surprises before moving on.

## Scoped checks (readers run these; pick the smallest that covers the diff)

- Rust pin: from repo root, `cargo check -p anima-channel --locked` —
  compiles the wire-protocol crate against the committed lockfile.
- Flutter pin: from `apps/flutter`, `flutter analyze` — resolves pubspec
  against `pubspec.lock` and type-checks the client.
- Wire-affecting pins (`serde`, `serde_json`, `tokio`, `web_socket_channel`):
  the three `AGENTS.md` golden-fixture checks, once — Rust from repo root,
  Flutter from `apps/flutter`:

```bash
cargo run -p anima-channel --example export-golden-fixtures --locked -- --check
cargo test -p anima-channel --locked --test golden_fixtures
flutter test test/golden_fixtures_test.dart   # cwd: apps/flutter
```

Expected: fixture check clean, `golden_fixtures` passes on both sides.

Note: pins-only edits need no fake tests; any accompanying code/script/dependency behavior change follows [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) Red→Green TDD.

## Prose and peer boundaries

- Docs/user prose wording → [Prose](references/prose.md) (the only retained
  reference): ~20 words procedural, one command per step, never rewrite
  code, paths, key names, or error strings.
- Validation scope and release safety → `airi-codebase-verification`.
- Locale files and translation sync → `airi-i18n-localization`.
- Flutter theme/layout → `airi-ui-design-conventions`.
