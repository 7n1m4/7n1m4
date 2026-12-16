---
name: airi-conversational-pacing
description: >-
  Implement/debug thinking fillers during inference waits: TTFT deadline,
  arm/fire/disarm/cancel, reasoning-category classifier, synthesis budgets,
  answer handoff, stale-generation playback. Ordinary speech intents use
  airi-speech-runtime; synthesis/playback transport uses airi-audio-pipeline.
---

# Conversational Pacing

Own filler eligibility while a chat turn waits for its first answer token.
Pure decision core plus one Flutter turn controller; no audio cache,
prewarm, or reasoning channel exists on the live client yet.

## Source map

- Rust pure core (`crates/anima-core/src/pacing.rs`, including `TurnPacing`)
  retired in the conveyor waves; the Dart core below is the live decision
  core. No Rust pacing consumer/wire/timer remains.
- Rust card policy: `crates/anima-core/src/cards.rs` — `AiriPacing`,
  `AiriThinkingFiller` under `extensions.airi.acting.pacing`.
- Flutter pure core (live decision core; the former Rust mirror retired):
  `apps/flutter/lib/features/speech/pacing_decisions.dart` — `TtftWindow`,
  `PacingPolicy`, `CategoryClassifier`, `TurnPacing`, `FillerSelection`.
- Flutter live wiring: `apps/flutter/lib/features/speech/turn_pacing_controller.dart`
  — `TurnPacingController`, `parsePacingConfig`, `daemonFillerSynthesizer`,
  `pcmFillerPlayer`.
- Chat binding/TTFT feed: `apps/flutter/lib/features/chat/chat_screen.dart`
  — `_pacing`, `_bindPacing`, `_ttftRing`, `recordTtft`, `onAnswer`.
- Onboarding preset: `apps/flutter/lib/features/onboarding/onboarding_rules.dart`
  — `pacingForTtftMs` (the former Rust `pacing_for_ttft_ms` mirror in
  `crates/anima-core/src/onboarding_rules.rs` retired in w7409).


## Invariants

- `startTurn` supersedes any prior turn (generation bump + abort). Timers
  and async completions recheck generation/disposal/abort after every await.
- TTFT ring: default 32 samples, rejects non-finite/negative; percentile is
  nearest-rank on a sorted copy, ring stays chronological. No samples →
  1800 ms deadline; p90 ≤ 700 ms disables the initial opportunity; arm
  delay clamps to 900–3500 ms.
- First answer closes filler opportunity: armed-unplayed filler yields;
  already-playing filler finishes unless cancelled, and answer release
  waits for device completion. Never queue filler behind/over answer
  speech. `onAssistantEnd` is not first-answer time.
- Every opportunity is uncached synthesis bounded by `maxPrepareMs`
  (from `maxFillerSynthesisBudgetMs`); zero budget skips it. Failed/null/
  timed-out preparation settles the turn — the core has no cache-miss
  rollback, so do not invent retry accounting.
- Caps: committed fillers clamp 1..8, attempts 2× that. Selection prefers
  strongest unused category; generic is fallback only. Fillers must be
  enabled with non-blank trimmed text.
- Classifier: bounded 1024-char reasoning buffer, chunk-invariant,
  trailing word only on flush, negation suppresses the next term.
  Category evidence must never leak into ordinary TTS.
- `parsePacingConfig` reads `data.extensions.airi.acting.pacing`
  (camelCase) plus speech `activeProvider`/`voice`/`activeModel`;
  malformed/missing fields degrade to defaults, unknown categories map to
  generic, disabled/filler-less policies gate the controller off.
- Synthesis uses daemon `speech.synthesize` (`daemonFillerSynthesizer`,
  empty audio → null). `pcmFillerPlayer` polls `AbortHandle` every 50 ms;
  cancel its watcher in `finally` or it stops later clips.
- Keep phase, `fillerPlaying`, and diagnostics distinct: a closed pacing
  window does not mean answer playback finished.

## Verification

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/pacing_decisions_test.dart`, cwd `apps/flutter`) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- The former Rust inline pacing tests retired with `pacing.rs`; coverage
  for the surviving rules lives in the Dart tests below.
- `apps/flutter/test/pacing_decisions_test.dart`: invalid-sample rejection,
  pinned EMA, preset boundaries, chunk-invariant classification, both
  opportunity kinds, skipped-initial rearm, u64 saturation, zero-budget skip.
- `apps/flutter/test/turn_pacing_controller_test.dart`: answer during a
  playing clip waits for completion; late completion cannot revive a
  cancelled turn. Verify from `apps/flutter` with:
  `flutter test test/pacing_decisions_test.dart test/turn_pacing_controller_test.dart`
  and expect all tests above to pass.
- Manually: slow turn (filler fires, answer waits), fast turn (no filler),
  cancel during synthesis and playback, second send superseding the first.
