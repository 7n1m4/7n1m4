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
  round-trips `event.token_delta.partial`/`final` fixtures.
- **Daemon execution** modules beside `crates/anima-daemon/src/gateway.rs`, e.g.
  `session_execution_tests.rs`, drive real dispatch against in-memory state.

## Flutter fixtures and fakes

- Widget/unit tests live in `apps/flutter/test/<area>_test.dart`, e.g.
  `chat_feed_vertical_slice_test.dart` drives `ChatFeedController` through
  `ScriptedChatFeedAdapter` (`apps/flutter/test/support/scripted_chat_feed_adapter.dart`,
  `emitNext()` yielding seq 1, 2, 4, then replayed 3).
- Socket-level tests use `ScriptedTransport` in `apps/flutter/test/support/fakes.dart`
  (`receive(frame)`/`fail(error)`, records `sent`) under the real `DaemonClient`;
  e.g. `daemon_client_test.dart`. No live socket or daemon is started.
- Close stream controllers in `tearDown` (`ScriptedTransport.dispose()`,
  `ScriptedChatFeedAdapter.close()`) or widget tests hang on open streams.

## Semantic isolation

- Fresh store/tempdir/fake per test; no shared mutable state between tests, so
  order-dependent failures point at the leaking fixture.
- Inject deterministic ids/time (e.g. `emotionTag(tag: 'joy', seq: 42, tsMs: 1700000000200)`
  in `fakes.dart`) instead of wall-clock or random values.
- Fake only the transport/port seam (`DaemonTransport`, `ChatFeedPort`); keep the
  real codec/controller under test. Example mock boundary:
  `crates/anima-speech/tests/mock_tts_e2e.rs` for the speech client surface.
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

Confirm scoped changes with the exact file's suite, e.g. `flutter test
test/chat_feed_vertical_slice_test.dart` in `apps/flutter`. Full gates and CI
routing: [airi-codebase-verification](../airi-codebase-verification/SKILL.md).
