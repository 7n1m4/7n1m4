---
name: anima-conversational-pacing
description: >-
  Trace Rune setup presets, one-send Chat consent for a card phrase, delayed
  synthesis, cancellation and completed-answer handoff. Distinguish the native
  fallback delay from Flutter's adaptive time-to-first-token scheduler.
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

## Trace one ordinary Send

1. **Offer.** `RuntimeHandle::review_filler` in `crates/anima-runtime/src/chat/pacing.rs`
   reads the chat character's `AiriPacing` and saved speech route without starting
   synthesis. Look for enabled, audible speech, enabled pacing, positive budgets
   and an enabled plain phrase (at most 80 characters, one unchanged speech chunk).
   Setup supplies neither phrases nor permission.
2. **Consent.** In `apps/anima/src/chat/pacing.rs`, check the displayed words and
   cost warning before enabling **Speak on next Send only**. It starts off. The
   choice permits one extra synthesis using saved speech settings, possibly
   billed, not a fixed number of HTTP calls. `TurnAdmission::with_filler` consumes
   the offer for one ordinary Send, never a retry or a restored draft. Check the
   character, card revision and captured route again at admission. A stale choice
   must not send different words or redirect speech to another provider.
3. **Delay.** Follow `generate` in `crates/anima-runtime/src/chat.rs` after it
   acquires generation capacity. `Pacing::during` uses a 1,800 ms fallback bounded
   by the card's arm limits within 900–3,500 ms. Trace the first usable answer,
   not a blank delta, a split ACT marker or the final completion notification.
4. **Handoff.** `voice/filler.rs` uses the profile's [speech queue](../anima-voice-pipeline/SKILL.md).
   A busy queue skips the phrase. The first usable answer cancels unstarted work;
   a playing phrase can finish within its budget before the host speaks the
   completed reply once. Preparation and playback have separate deadlines.
   Failure skips the phrase without retrying it or failing the reply.
5. **Revocation.** Trace `shell.rs` foreground ownership and `cancel_filler` on
   Stop, hiding Chat, session changes or replacement. Check route invalidation
   separately. A late callback must not start audio or cancel the next owner.

## Historical comparison only

`apps/flutter/lib/features/speech/pacing_decisions.dart` and
`turn_pacing_controller.dart` distinguish dispatch, first usable answer and
terminal completion. Their bounded time-to-first-token history uses an initial
1,800 ms deadline without samples, skips the first opportunity at p90 ≤ 700 ms,
and otherwise uses configurable bounds (defaults 900–3,500 ms).

Rune does not learn that history, prewarm a phrase cache or generate contextual
asides. Compare the retained controller without running it as a fallback.

## Coordinator checks

- `anima-app --features ui-test --test chat chat_filler_`: held presses, one-send
  consent, retry and phone revocation. `--test chat-legacy-i parse_pacing_config_`
  checks card parsing only.
- `anima-runtime --lib filler_`: compare `filler_first_answer_discards_ready_but_unstarted_media`
  with `filler_playing_survives_turn_release_and_precedes_one_answer`. Check
  expiry, route changes and Stop separately from live device output.
