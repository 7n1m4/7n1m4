---
name: anima-codebase-verification
description: >-
  Select scoped Cargo checks for anima-app Rune views, anima-runtime and storage.
  Interpret check-rune-parity.py, native preview CI, legacy coexistence gates and
  the limits of build, test and manual Wayland evidence.
---

# Verify a native slice

Trace `apps/anima` → `crates/anima-runtime` → the affected core or store behavior.
Use [AGENTS.md](../../../AGENTS.md) for who runs checks and owns shared evidence;
[testing hygiene](../anima-code-testing-hygiene/SKILL.md) covers case design. Give
the coordinator the smallest affected targets, including the consuming view.

## Scoped coordinator checks

From the repository root, choose by failure surface:

```sh
cargo test --locked -p anima-app --features ui-test --test data
cargo test --locked -p anima-runtime --test transfer
cargo test --locked -p anima-store --test schema_open
```

`apps/anima/tests/data.rs` is feature-gated; a run without `ui-test` can succeed
with no cases. `--test transfer` selects an integration binary, not a substring
filter. For one regression append its fully qualified name and `-- --exact`;
check its explicit non-ignored pass and the summary. Batch related targets with
repeated `--test` flags. Record features, platform, actual failures, skips and
unavailable checks. Docs alone need accurate source and link review, not fake tests.

## Migration gates are distinct

`scripts/check-rune-parity.py` reads `docs/rune-test-parity.jsonl`. Preserve frozen
originals and assets. Coordinate any inventory changes; `--baseline APP PLUGIN`
**writes** additive discovery, not approval. These modes are not interchangeable:

| Coordinator invocation | What it proves |
| --- | --- |
| `python3 scripts/check-rune-parity.py --check-baseline "$app_log" "$plugin_log"` | Current discovery matches the inventory. Supply complete Flutter `--machine` logs in app, plugin order; `--compare` accepts a previous inventory. No replacement tests run. |
| `python3 scripts/check-rune-parity.py --audit` | Meaningfulness reviews and merge targets are valid. Standalone; not a Cargo run or zero-pending gate. |
| `python3 scripts/check-rune-parity.py` | Validates the inventory and executes mapped targets if present. Pending cases may remain; read the result. |
| `python3 scripts/check-rune-parity.py --feature transfer` | Only for a completed feature: requires zero pending cases there, reviewed mappings and executable passes. |
| `python3 scripts/check-rune-parity.py --final` | Only for final cutover: zero pending cases overall plus reviewed, executable replacements. Not a platform or release sign-off. |

`scripts/rune_cargo.py` groups by package and features, adds `ui-test` to app
targets, and matches Cargo listing and execution to the same binary and exact
case. Only `ported`, `changed` and `existing` mappings can earn execution
credit. A feature or final gate with no executable replacement cases fails.
For checker changes, `scripts/test_check_rune_parity.py` is its own test module.

Keep the two no-credit outcomes distinct:

- `retired` covers transport or toolkit behavior only, with a matching audit
  and retirement reason.
- `withdrawn` is limited to the complete, explicitly reviewed provider-removal
  cohort for `openai-compatible-and-local-only`. Preserve the frozen original,
  feature, audit, skip review and corrections. Record `current: null`, the
  decision and a `ProviderCut: ` explanation, with no target, coverage or
  retirement. An absent source or an unavailable adapter alone is not approval.

If a credited test does not assert the original outcome, preserve the original
and audit. Record why the credit was wrong in the append-only `corrections`
list and remove the unsupported target and coverage when returning it to
pending. For a replacement target, record its reason and concrete assertions.
A source relocation uses `current`; it does not grant parity credit.

## CI is not runtime observation

- There is no CI workflow in this tree. Desktop tests select `anima-types`, `anima-runtime` and `anima-app` with
  `anima-app/ui-test`; unsigned release builds use `--no-default-features`
  without that test feature. Workspace lint and serial Rust tests are separate.
  Use `CARGO_INCREMENTAL=0` and `RUSTFLAGS="-C debuginfo=0"` for those jobs.
- Preserve Flutter analysis, `scripts/check-diff-coverage.py`, plugin checks, the
  local golden-fixture conformance checks and the Flutter checks while their
  consumers survive. The wire checks are
  `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`,
  `cargo test -p anima-channel --locked --test golden_fixtures` and
  `flutter test test/golden_fixtures_test.dart` from `apps/flutter`, as scoped in
  [AGENTS.md §8](../../../AGENTS.md#8-proportional-validation) and
  [§18](../../../AGENTS.md#18-legacy-clientserver-protocol-anima-channel).
  These are legacy regression checks, not Rune IPC or a Rust coverage baseline.
- [Native packaging](../anima-release-packaging-deploy/SKILL.md) is unsigned staging.
  Live end-to-end checks are manual, on the user's Wayland compositor, never an
  automation harness. A release launch must measure both an actually presented
  character and subscription from process start; a headless frame, package or
  subscription alone does not prove the [startup and cutover gates](../../../AGENTS.md#15-startup-objective).
