---
name: airi-code-testing-hygiene
description: >-
  Design Rust inline `#[cfg(test)]` and crate integration tests plus Flutter
  widget/unit tests: semantic isolation, deterministic fixtures/fakes, red-first
  reproduction, and golden wire conformance. Full validation routing uses
  airi-codebase-verification.
---

# Code & Testing Hygiene (Rust daemon + Flutter)

Rust daemon owns state/logic; Flutter is the sole renderer. Test one behavior at
the narrowest real boundary and assert observable output, not internal wiring.

## Rust test placement

- **Inline** `#[cfg(test)] mod tests` for private logic, e.g. the SSE parser tests
  in `crates/anima-llm/src/sse.rs` — run with `cargo test -p anima-llm --locked`
  from the repo root; the named SSE tests pass.
- **Integration** `crates/<crate>/tests/*.rs` for the public surface, e.g.
  `crates/anima-channel/tests/golden_fixtures.rs::event_token_delta_fixtures`
  round-trips `event.token_delta.partial`/`final` fixtures, and
  `crates/anima-render/tests/tdd_cpp_*.rs` exercises the C++ render backend FFI
  headers/implementations (`render_contract`, `vrm_backend`, `mmd_backend`,
  `spine_shell`, `live2d_backend`, `live2d_cubism_abi`).
- **Daemon execution** modules beside `crates/anima-daemon/src/gateway.rs`, e.g.
  `session_execution_tests.rs`, drive real dispatch against in-memory state.
- **Pure-C++ Linux render plugin controller** unit tests live in
  `packages/flutter_anima_render/linux/test/plugin_controller_test.cc` over
  `packages/flutter_anima_render/linux/plugin_controller.{h,cc}` (zero GTK/GLib
  deps):
  `g++ -std=c++17 -Wall -Wextra -Werror -Ipackages/flutter_anima_render/linux packages/flutter_anima_render/linux/plugin_controller.cc packages/flutter_anima_render/linux/test/plugin_controller_test.cc -o /tmp/plugin_controller_test && /tmp/plugin_controller_test && rm -f /tmp/plugin_controller_test`.

## Flutter fixtures and fakes

- Widget/unit tests live in `apps/flutter/test/<area>_test.dart` (e.g.
  `chat_reconnect_stream_test.dart` drives `ChatScreenState` token handling;
  the former test-only `chat_feed_vertical_slice_test.dart` /
  `ScriptedChatFeedAdapter` retired with the chat-feed cluster in w7378 D1, and
  production dedup lives in `chat_screen._acceptTokenFrame`) and the per-file
  Dart TDD suite lives under `apps/flutter/test/tdd/w*_tdd_test.dart`.
- Socket-level tests use `ScriptedTransport` in `apps/flutter/test/support/fakes.dart`
  (`receive(frame)`/`fail(error)`, records `sent`) under the real `DaemonClient`;
  e.g. `daemon_client_test.dart`. No live socket or daemon is started.
- Close stream controllers in `tearDown` (`ScriptedTransport.dispose()`) or
  widget tests hang on open streams.

## Semantic isolation

- Fresh store/tempdir/fake per test; no shared mutable state between tests, so
  order-dependent failures point at the leaking fixture.
- Inject deterministic ids/time (e.g. `emotionTag(tag: 'joy', seq: 42, tsMs: 1700000000200)`
  in `fakes.dart`) instead of wall-clock or random values.
- Fake only the transport/port seam (`DaemonTransport`); keep the real
  codec/controller under test. Example mock boundary:
  `crates/anima-stt/tests/mock_stt.rs` for the STT client surface. (The former
  `anima-speech/tests/mock_tts_e2e.rs` and Dart `ChatFeedPort` retired with
  their subjects.)
- If a test cannot use the real module, fix the production boundary (circular
  dependency, missing export, import-time side effect) rather than the test.
- Bugs: write the smallest failing test naming the symptom, confirm it fails for
  that reason, fix production code, keep the test as the regression.

## Wire/golden changes: three checks (`AGENTS.md` §8)

Fixtures are in `crates/anima-channel/fixtures/golden/*.json`, exported by
`crates/anima-channel/examples/export-golden-fixtures.rs`. Rust compares JSON
values (`round_trip` in `golden_fixtures.rs`: deserialize, re-serialize, `assert_eq`
on `serde_json::Value`).

1. Repo root: `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`
   -> exit 0, no stale-fixture error (drop `--check` to regenerate intended drift).
2. Repo root: `cargo test -p anima-channel --locked --test golden_fixtures`
   -> `every_golden_fixture_is_valid_json` and per-type round-trips pass.
3. `apps/flutter`: `flutter test test/golden_fixtures_test.dart`
   -> Dart codecs parse the enumerated fixtures and preserve typed `EventTopic`.

## Mandatory Red->Green TDD & coverage ratchet

Every bug fix or behavior change follows a strict Red->Green loop before
shipping:

1. **Red (`red_cmd`)**: write the smallest failing test naming the symptom or
   contract, run it, and observe the expected failure (never write code first).
2. **Minimal fix**: change only the production code needed to satisfy the test.
3. **Green (`green_cmd`)**: re-run the targeted test and confirm it passes.
4. **Diff-coverage & floor ratchet**: generate LCOV with branch data and check
   both the monotonic surface floor (`.github/coverage-floor.json`, currently
   `96.0%` line / `90.5%` branch — floors ratchet upward only) and the PR diff
   gate (`>= 90%` diff lines, `>= 80%` diff branches):

   ```bash
   # In apps/flutter:
   flutter test --coverage --branch-coverage
   # From repo root:
   python3 scripts/check-diff-coverage.py \
     --lcov apps/flutter/coverage/lcov.info \
     --add-prefix apps/flutter \
     --floor .github/coverage-floor.json \
     --diff-base origin/main
   ```

   Docs/comments-only diffs with 0 measurable executable lines exit 0 cleanly;
   generated files listed in `exclude_globs` (e.g.
   `apps/flutter/lib/l10n/app_localizations*.dart`) are excluded automatically.
   Changes to `scripts/check-diff-coverage.py` also run
   `python3 -m unittest scripts/test_check_diff_coverage.py`.

## Low-write batched local & swarm runs

Minimize SSD wear and recompilation overhead during TDD loops by exporting
`CARGO_INCREMENTAL=0`, `RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld"`,
`AWS_LC_SYS_USE_SYSTEM=0`, and `TMPDIR=/tmp`, and batching multiple test files
into one `cargo test` or `flutter test` invocation instead of looping per file.

Confirm scoped changes with the exact file's suite, e.g. `flutter test
test/chat_reconnect_stream_test.dart` in `apps/flutter`. Full gates and CI
routing: [airi-codebase-verification](../airi-codebase-verification/SKILL.md).
