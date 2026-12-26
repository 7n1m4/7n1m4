---
name: airi-conversational-pacing
description: >-
  Trace Rune onboarding pacing presets and typed card filler policies. Distinguish
  stored metadata and completed-reply speech from the legacy time-to-first-token
  scheduler, preparation budgets and answer handoff.
---

# Conversational pacing: preference versus playback

Start with `apps/anima/src/onboarding.rs` and `crates/anima-runtime/src/onboarding.rs`.
If the user already knows the delay until their first token, they can enter
milliseconds under Thinking and apply a suggestion. A delay below 800 ms
suggests Snappy; 800–2500 ms inclusive suggests Balanced; above 2500 ms
suggests Deep. Typing alone must not replace a chosen preset. This option
neither calls a provider nor measures a turn.

The Rune choices `setup-pacing-snappy`, `setup-pacing-balanced` and `setup-pacing-deep`
set `pacingPreset`. `starter_document` writes `snappy`, `balanced` or `deep_cot`
to `data.extensions.airi.acting.pacing.pacingProfile`; an unknown preset becomes
`balanced`. The thinking module gates `enabled` and the opt-in dynamic asides flag.
Follow the shared decision protocol in [AGENTS.md](../../../AGENTS.md).

## Diagnose the right boundary

1. For a lost preference, inspect the saved character document and
   `crates/anima-core/src/cards.rs`: `AiriPacing`, `AiriPacingProfile`,
   `AiriThinkingFiller` and `AiriThinkingFillerCategory`. Preserve the card's
   camelCase fields, optional values, per-filler enablement and category. A preset
   does not populate a filler list or grant permission to send text to a provider.
2. For actual sound, inspect `AppEvent::TurnFinished` in `apps/anima/src/shell.rs`
   and `RuntimeHandle::speak` in `crates/anima-runtime/src/voice.rs`. The host
   selects a completed reply; `TtsChunker` divides its spoken copy. This is **not**
   first-answer timing, speculative playback or a thinking-filler scheduler.
3. No native turn timer or filler playback owner follows from these fields.
   Treat absent spoken fillers as a behavior difference, not a broken microphone,
   a missing API key, or proof of parity. Do not attach an independent view timer,
   inspect private reasoning for speech, or run the old controller as a fallback.
   Changes to turn policy span chat and [speech ownership](../airi-speech-runtime/SKILL.md).

## Historical comparison only

`apps/flutter/lib/features/speech/pacing_decisions.dart` and
`turn_pacing_controller.dart` distinguish dispatch, first usable answer and
terminal completion. Their bounded time-to-first-token history uses an initial
1,800 ms deadline without samples, skips the first opportunity at p90 ≤ 700 ms,
and otherwise uses configurable bounds (defaults 900–3,500 ms).

When triaging a legacy case, separate an unstarted filler (yield immediately)
from a playing clip (release the answer once, on completion, failure or timeout).
Only enabled, nonblank phrases qualify. A zero synthesis budget skips preparation;
failed preparation does not authorize a replay. Cancel or a superseding turn must
invalidate timers, in-flight work and late completions. Those are comparison
criteria, not claims about the native runtime.

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test onboarding-legacy-f unknown_pacing_uses_balanced_profile_and_registered_provider
cargo test --locked -p anima-app --features ui-test --test chat-legacy-i parse_pacing_config_
cargo test --locked -p anima-runtime --test voice stop_during_preparation_discards_late_media_and_queued_tail
```

The first two exercise starter/card data; the last exercises cancellation of
ordinary speech. None establishes a time-to-first-token handoff.
