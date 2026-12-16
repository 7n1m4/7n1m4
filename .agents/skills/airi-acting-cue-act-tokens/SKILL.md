---
name: airi-acting-cue-act-tokens
description: >-
  Trace/debug ACT markers: Dart stripMarkers for display, daemon CueParser
  publishing emotion.tag cues, and Flutter stage cue application.
---

# ACT markers: stripping vs. stage execution

Two lanes share one marker text. A bubble leak is Lane 1; a missing
expression is Lane 2.

## Lane 1 — display stripping (Dart)

- `stripMarkers` in `apps/flutter/lib/features/chat/chat_message_display.dart`
  removes closed `<|...|>` spans (multiline) plus legacy plain-`>`
  ACT/ACTOR/DELAY/STICKER/llm_* tags.
- `apps/flutter/lib/features/chat/chat_screen.dart` applies it only to
  assistant `m.text` at render/copy time. Stored/streamed raw text is never
  rewritten; GenUI parsing (`_finishGenUiTurn`) consumes it intact.
- Evidence: `apps/flutter/test/chat_marker_stripping_test.dart`.

## Lane 2 — stage execution (daemon → Flutter)

1. `CueParser::feed` in `crates/anima-daemon/src/events.rs` carries an
   unterminated `<|ACT:` tail across deltas (bounded by
   `MAX_PENDING_CUE_LEN`), keyed per turn in `EventPublisher`.
2. `parse_act_body` accepts only the short form
   `<|ACT:emotion="..",motion="..",vfx="..",intensity="..",duration="s"|>`
   (also `duration_ms`, `actor`). JSON-chaining form is skipped.
   `normalize_cue_tag` bounds tags; intensity clamps to 0..1, duration caps.
   Default actor is `default` (`DEFAULT_ACTOR_ID`).
3. Wire payload `EmotionTagData` in `crates/anima-channel/src/wire.rs`
   (`EventTopic::EmotionTag`, `CueKind` emotion|motion|vfx): keys
   `actor_id`, `tag`, `kind`, `intensity`, optional `duration_ms`/`session_id`,
   bus-stamped `seq`, `ts_ms`. Fixtures:
   `crates/anima-channel/fixtures/golden/event.emotion_tag.*.json`.
4. Flutter `parseExpressionCue` in
   `apps/flutter/lib/features/stage/model_expression.dart` reads only
   `tag`/`kind`/`intensity`/`actor_id`/`seq`/`ts_ms` (int seq/ts required);
   it drops `duration_ms` and `session_id`, and rejects malformed or
   wrong-actor frames.
5. `StageRenderState.applyCue` in
   `apps/flutter/lib/features/stage/stage_overlay_state.dart` drops
   wrong-actor and stale cues (`cue.seq <= last`); `stageCueChannel` routes
   by kind, unknown kind → null. `native_model_surface.dart` additionally
   forwards accepted cues to `_runtime.emotion(cue)`.
- Evidence: `apps/flutter/test/stage_cue_rendering_test.dart`,
  `apps/flutter/test/emotion_tag_test.dart`,
  `crates/anima-daemon/src/emotion_tag_execution_tests.rs`.

## Invariants

- A parsed cue is a live `emotion.tag` event, not saved message metadata;
  it does not persist with the message or replay from history.
  `clearTransient()` drops it on disconnect; `resetSequenceBaselines()`
  runs only on reconnect (see `stage_overlay_state.dart`).
- No separate ACTOR/DELAY execution lane: those markers are stripped for
  display; only `actor=` inside `<|ACT:...|>` routes a cue.
- `motion`/`vfx` must never be treated as facial morphs (`CueKind`).

## Verify (scoped)

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/chat_marker_stripping_test.dart` for Lane 1, `cargo test -p anima-daemon --locked emotion_tag` for Lane 2) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- From repo root: `cargo test -p anima-daemon --locked emotion_tag` —
  real ACT marker through `chat.send` yields golden `emotion.tag`.
- From `apps/flutter/`: `flutter test test/chat_marker_stripping_test.dart
  test/stage_cue_rendering_test.dart test/emotion_tag_test.dart`.

## Peers

- `airi-character-rendering` — renderer-side execution of accepted cues.
