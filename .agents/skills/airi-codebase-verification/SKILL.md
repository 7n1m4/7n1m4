---
name: airi-codebase-verification
description: >-
  Choose/run proportional validation for Rust daemon and Flutter changes: scoped cargo test, clippy/fmt, flutter analyze/test, CI jobs, and the three golden wire checks. Testing hygiene and test authoring use airi-code-testing-hygiene.
---

# Codebase verification

The Rust daemon owns state/logic; Flutter in `apps/flutter` is the sole renderer and a thin WebSocket client (`web_socket_channel` in `apps/flutter/pubspec.yaml`). For bug fixes and behavior changes, follow **Red→Green TDD** first (failing scoped `red_cmd` → minimal fix → `green_cmd`; see `airi-code-testing-hygiene`), then widen to the smallest verification suite that proves the changed surface; never claim a check not run.

## Sources of truth

- `.github/workflows/ci.yml` — jobs `fmt-clippy` (sets `CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0"`), `rust-test` (same low-write Cargo env + `-- --test-threads=1`), `flutter-desktop-hosts` (desktop host presence, `flutter analyze`, `scripts/test_check_diff_coverage.py`, `flutter test --coverage --branch-coverage`, and `scripts/check-diff-coverage.py` against `.github/coverage-floor.json`), and `flutter-anima-render` (`dart analyze`, `flutter test`, and standalone C++ `plugin_controller_test`).
- `.github/workflows/ci-wire-conformance.yml` — jobs `rust-conformance`, `dart-conformance`.
- `.github/coverage-floor.json` — monotonic coverage floor (`96.0%` line / `90.5%` branch on `apps/flutter/lib/**/*.dart`) and PR diff gate (`≥90%` line / `≥80%` branch).
- `Cargo.toml` — workspace manifest for `crates/anima-*`.
- `apps/flutter/pubspec.yaml` — Flutter app manifest; also `packages/flutter_anima_render/pubspec.yaml`.
- `AGENTS.md` section 8 — Red→Green TDD and proportional validation policy.

## Pick the check by surface

| Change | Run (cwd = repo root unless noted) | Observable result |
|---|---|---|
| Docs/comment/label only | Review diff; no script | No compile surface changed |
| Flutter styling/layout | Inspect surface; add analyze/test only if compilation/behavior could change | UI renders as intended |
| Rust logic/interface/import in one crate | `cargo test -p anima-store --locked` (swap in the touched crate) | Named crate tests pass |
| Rust logic, meaningful | `cargo test --workspace --locked` | Whole workspace passes; CI sets `CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0"` and adds `-- --test-threads=1` |
| Rust format/lint | `cargo fmt --all --check` then `cargo clippy --workspace --locked -- -D warnings` | Clean fmt; zero warnings (CI `fmt-clippy`) |
| Flutter/Dart logic + coverage ratchet | `flutter analyze` and `flutter test --coverage --branch-coverage` (cwd `apps/flutter`), then from repo root `python3 scripts/check-diff-coverage.py --lcov apps/flutter/coverage/lcov.info --add-prefix apps/flutter --floor .github/coverage-floor.json --diff-base origin/main` | No issues; tests pass; floor (`96.0%` line / `90.5%` branch) and PR diff (`≥90%` line / `≥80%` branch) green (CI `flutter-desktop-hosts`) |
| Coverage ratchet script | `python3 -m unittest scripts/test_check_diff_coverage.py` | Unit tests for `scripts/check-diff-coverage.py` pass (CI `flutter-desktop-hosts`) |
| Render package (Dart + C++ controller) | `flutter pub get`, `dart analyze`, `flutter test` (cwd `packages/flutter_anima_render`), plus from repo root `g++ -std=c++17 -Wall -Wextra -Werror -Ipackages/flutter_anima_render/linux packages/flutter_anima_render/linux/plugin_controller.cc packages/flutter_anima_render/linux/test/plugin_controller_test.cc -o /tmp/plugin_controller_test && /tmp/plugin_controller_test && rm -f /tmp/plugin_controller_test` | CI `flutter-anima-render` green; use `flutter test`, not `dart test` (imports `flutter_test`); C++ plugin controller tests pass |
| Build config/entry/packaging | Affected workspace build | Artifact builds; desktop-host CI only proves hosts exist + analyze/test, it is NOT `flutter build linux\|macos\|windows` |

Symptoms: a `cargo clippy` warning fails CI `fmt-clippy` (`-D warnings`) even if local `cargo test` passes. A missing desktop host file or a floor/diff-coverage regression fails `flutter-desktop-hosts`. CI `rust-test` serializes with `--test-threads=1`: the unified workspace carries both rustls CryptoProviders and TLS tests install aws-lc-rs explicitly (`crates/anima-channel/src/lib.rs`).

## Wire changes: exact three golden checks (AGENTS.md section 8)

Any serde/wire change must pass all three. Both sides read the same checked-in fixtures: `crates/anima-channel/fixtures/golden/` (Rust resolves it via `CARGO_MANIFEST_DIR` in `crates/anima-channel/tests/golden_fixtures.rs` and `crates/anima-channel/examples/export-golden-fixtures.rs`; Dart resolves `../../crates/anima-channel/fixtures/golden` from `apps/flutter` in `apps/flutter/test/golden_fixtures_test.dart`):

1. Repo root: `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` — fixtures not stale (regenerate without `--check` first if intentionally changed).
2. Repo root: `cargo test -p anima-channel --locked --test golden_fixtures` — Rust round-trip through wire types (`crates/anima-channel/tests/golden_fixtures.rs`).
3. Cwd `apps/flutter`: `flutter test test/golden_fixtures_test.dart` — Dart codec (`ServerFrame`, `GatewayEventFrame`, `CoreStatus`, `RpcError`) parses identical JSON.

CI mirror: `.github/workflows/ci-wire-conformance.yml` job `rust-conformance` runs step 1, then step 2 as a name filter — `cargo test -p anima-channel --locked golden_fixtures` — whereas AGENTS.md requires the explicit integration target `--test golden_fixtures` (check 2 above); use the AGENTS form locally. Job `dart-conformance` runs step 3.

## Invariants

- Pass `--locked` only to cargo commands that accept it (`test`, `clippy`, `run`, `build`); `cargo fmt` does not accept `--locked` — run `cargo fmt --all --check` bare. Workspace resolves from root `Cargo.toml`.
- Low-write Cargo env: CI sets `CARGO_INCREMENTAL=0` and `RUSTFLAGS="-C debuginfo=0"` on `fmt-clippy` and `rust-test`; locally also add `-C link-arg=-fuse-ld=lld`, `AWS_LC_SYS_USE_SYSTEM=0`, and `TMPDIR=/tmp`, and batch multiple test files per invocation instead of looping per file.
- Red→Green & scope first: start with the smallest failing test (`cargo test -p anima-store --locked <filter>` or `flutter test test/golden_fixtures_test.dart`), confirm green after the minimal fix, then widen to workspace/full suite + coverage ratchet for cross-crate or meaningful executable changes.
- If a relevant test is unavailable, prohibitively expensive, or unrelated, state that and pick the closest alternative; never fabricate a green run.
- Report exactly what remains in the working tree after edits/commits; preserve unrelated changes separately, never silently include or discard them. `main` is the release surface: never push/land untested executable changes.
- Write meaningful assertions that uphold the monotonic `.github/coverage-floor.json` surface floor (`96.0%` line / `90.5%` branch) and PR diff gate (`≥90%` line / `≥80%` branch) on changed executable code.

## Related

- Test authoring and fixtures: `airi-code-testing-hygiene`.
