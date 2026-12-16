---
name: airi-caption-subsystem
description: >-
  Build/debug captions/subtitles: daemon CaptionsSettings, token.delta sentence-sync, Flutter StageCaptionOverlay and HeadTetheredCaption, captions_values validation, docking/layout/head-plank symptoms. Speech playback uses airi-speech-runtime; settings persistence uses airi-settings; daemon event topics use airi-daemon-events.
---

# AIRI Caption Subsystem

Rust daemon owns persisted caption settings and publishes `token.delta`; Flutter is sole UI.

## Ownership boundaries

- Persisted shape: `CaptionsSettings` in `crates/anima-core/src/settings.rs` (`settings/captions`): `enabled`, `fontSize` (50-200, default 100), `opacity` (0-100, default 20), `docking` (`none|top|bottom|head`, default `none`), `followStageVisibility`, `followStagePosition`, `layoutMode` (`single|multi`, default `single`), `resetTrigger`, `headTetheredCaptionEnabled` (default false), `headTetheredCaptionOffset` (default `{x:0,y:-15}`), `headTetheredCaptionFollowStrength` (default 100). Two distinct partial-offset rules: (a) Rust deserialization has per-field defaults (`default_head_tethered_caption_offset_x/y`) because `settings.set` shallow-merges nested objects, so a daemon patch `{headTetheredCaptionOffset:{x:12}}` keeps `y:-15` instead of resetting it to `0.0`; (b) Flutter `validateCaptions`/`_isOffset` rejects a present offset unless both `x` and `y` are finite numbers — the editor must send a complete offset, never rely on (a).
- Daemon events: `crates/anima-daemon/src/events.rs` `EventPublisher::settings_changed` (`settings_changed("captions")` publishes section name only, never values); token streaming publishes terminal `token.delta` via `crates/anima-daemon/src/gateway.rs`. Trace topic/payload rules in `airi-daemon-events`; do not invent a caption-specific topic.
- Flutter values: `apps/flutter/lib/features/settings/captions_values.dart` mirrors the wire keys exactly (`captionsPersistedKeys`, `captionsDefaults`, `captionsDockingValues`, `captionsLayoutModes`). `validateCaptions` fails closed on any present malformed field; `normalizeCaptions` fills only absent fields and preserves unknown keys.
- Flutter render state: `StageCaptionController`, `StageCaptionSnapshot`, `CaptionSegment`, `StageCaptionStyle` in `apps/flutter/lib/features/stage/stage_overlay_state.dart`. `StageCaptionStyle.fromSettings` derives style from the daemon map (finite numbers only; unknown docking falls back to `bottom`; `head` is a real edge).
- Flutter surfaces: `apps/flutter/lib/features/stage/stage_caption_overlay.dart` (`StageCaptionOverlay`, docked bar; returns `SizedBox.shrink()` when head/invisible/empty) and `apps/flutter/lib/features/stage/head_tethered_caption.dart` (`HeadTetheredCaption`, `ModelHeadAnchor`, `captionPlankTransform`, `subChunkCaptionText`).

## Data flow and invariants

1. Daemon/LLM streaming emits `token.delta` payloads (`delta`, `seq`, `message_id`, `final`, `reason`). Terminal predicate is `isTerminalTokenFrame` in `apps/flutter/lib/features/chat/chat_terminal_frame.dart`: `final == true || reason == 'cancelled' || reason == 'error'` (cancelled/error are terminal even when `final` is false). `StageCaptionController.applyTokenDelta` drops non-string deltas and replayed/out-of-order `seq`; a new `message_id` resets the buffer; terminal frames split on `[.!?。！？]` keeping terminators and absorbing runs (`!!!`, `...`). Failed-turn rule is exact: `terminal && reason != null && reason != 'complete'` drops the whole turn (so `reason:'complete'`, or a terminal `final` with no `reason`, captions normally; `cancelled`/`error` drop it).
2. Exactly the first sentence is `isActive` on terminal; later highlighting advances via `advanceCaptionPlayback(LipSyncRmsData)` using 50 ms RMS windows and phonetic weights (CJK ~1.8, Latin word ~1.3). Without frames, first stays active. Check `airi-speech-runtime` before changing playback timing.
3. `isVisible = enabled && docking != none`; `showsHeadPlank = enabled && (headEnabled || docking == head)`. Precise coexistence: `docking == head` alone shows only the plank — `StageCaptionOverlay` returns `SizedBox.shrink()` when `isHead`, so no docked bar renders. `headTetheredCaptionEnabled == true` with `docking` `top`/`bottom` shows plank and docked bar simultaneously. With `docking == none` and `headEnabled == true`, the bar is hidden but the plank still shows. Head docking alone never enables the plank's independent switch and vice versa; the bar never substitutes for the plank.
4. `StageRenderStateBinding` subscribes to `token.delta`/`emotion.tag` only for the active chat session, filters foreign sessions, and clears captions on disconnect/reconnect baseline reset. Symptom "captions from another session / stale after reconnect" = check this binding, not the overlay widget.
5. Head plank: no native renderer reports head pose/bounds yet, so `ModelHeadAnchor` is a shell-supplied value (default top-center, flat pose). `captionPlankTransform` applies yaw squash/shear X, pitch growth/shear Y, and roll rotation; strength 0 collapses to anchor+offset. `subChunkCaptionText` caps ~80 chars at clause boundaries.
6. Accent color: parse `#RRGGBB`/`#AARRGGBB` only; anything else falls back to theme text color, never invent a stage color.

## Symptoms

- Blank bar but plank shows (or reverse): inspect `enabled`, `docking`, `headTetheredCaptionEnabled` separately; do not toggle one expecting the other.
- Save rejected with generic invalid-values text: persisted blob has a present-but-malformed field; `captions_values.dart` intentionally never echoes raw values. Fix the field, not validation.
- Mid-stream re-chunking every token: splitting must happen only on terminal frames in `applyTokenDelta`.
- Captions freeze on first sentence: no RMS frames reaching `advanceCaptionPlayback`, or phonetic-weight timing; trace TTS frames in `airi-speech-runtime`.
- Partial offset rejected by editor but accepted by daemon patch: expected split in ownership above — editor requires complete finite `{x,y}`; do not loosen `_isOffset` to match serde.

## Verification

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/stage_caption_overlay_test.dart` for rendering, `cargo test -p anima-daemon --locked settings_changed_publishes_section_without_values` for the settings event) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter`: `flutter test test/stage_caption_overlay_test.dart test/stage_caption_golden_execution_test.dart test/settings_captions_editor_test.dart` — expect sentence splitting/active highlight, golden `trace.chat.send.token_delta.json` replay through real `StageCaptionController`, head-plank independence on toggle, and fail-closed captions editor. From repo root: `cargo test -p anima-daemon --locked settings_changed_publishes_section_without_values` — expect `SettingsChanged` topic with section `captions` and no values. Determine full affected workspace checks via `airi-codebase-verification`.

## Related

- `airi-settings` for `settings.set`/section persistence; `airi-daemon-events` for `EventTopic` payloads; `airi-stage-ui-surfaces` for stage shell placement; `airi-speech-runtime` for TTS/RMS timing.
