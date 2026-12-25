---
name: airi-caption-subsystem
description: >-
  Trace and migrate stage captions in the in-process Rune app: typed caption settings, missing stage rendering, turn and voice ownership, and the historical Flutter sentence-sync contract. Use this guide to preserve caption behavior without reintroducing a daemon, wire event, or plugin path.
---

# Caption subsystem

The Rune application currently has a typed `CaptionsSettings` section, but the
stage surface does not yet render a caption overlay. Treat that as an explicit
migration gap. Do not restore the old `token.delta` transport or copy Flutter
widgets into Rune.

## Current owners

- Settings are read and updated through `RuntimeHandle::settings` and
  `RuntimeHandle::update` in [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs).
  `CaptionsSettings` is a registered public section; updates are serialized and
  emit the normal typed core invalidation.
- Rune stage state and composition live in
  [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs).
  `Stage::refresh` rereads settings, cards, scenes and model placement. The
  module paints the backdrop, model, cue status and controls, but has no
  caption state or caption element.
- Turn text and voice playback are separate runtime outputs. The shell handles
  `AppEvent::Turn`/`TurnFinished` and `AppEvent::Voice` in
  [`apps/anima/src/shell.rs`](../../../apps/anima/src/shell.rs); voice level is
  forwarded to `stage::spoken_level` for native mouth animation. A caption
  implementation must consume authoritative turn text and the shared playback
  clock, not synthesize text from PCM levels.
- `StoryState.subtitle` is a story-specific subtitle in
  [`apps/anima/src/story.rs`](../../../apps/anima/src/story.rs). It is not the
  stage caption overlay and must not be used as a general chat caption source.

## Behavior to retain from the legacy comparison

The old Flutter implementation under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage)
remains a read-only comparison until cutover. Preserve these semantics when a
Rune caption view is implemented:

- A caption is visible only when captions are enabled and docking is not
  `none`; head docking and the independent head-tethered plank are distinct
  states.
- Sentence splitting occurs on terminal turn text, retains punctuation, and
  marks only the first sentence active initially. Cancellation and error
  outcomes clear the turn. A new message id replaces the prior buffer.
- Actor/session selection follows the active card and session. Replayed or
  stale updates cannot replace newer authoritative text.
- Playback highlighting follows actually played voice levels. It must stop on
  pause, cancellation, disconnect or a failed turn. Do not advance by wall
  clock alone.
- Head pose is unavailable from the current native runtime. A future head
  anchor must be an explicit Rune view input, never an invented renderer pose.

The legacy `stage_caption_overlay.dart`, `head_tethered_caption.dart` and
`stage_overlay_state.dart` are behavior references only. Their Flutter event
and daemon dependencies are not replacement APIs.

## Practical tracing

1. Confirm `CaptionsSettings` can be read and updated through the typed runtime.
2. Trace the selected session/card in `apps/anima/src/shell.rs` before adding a
   view subscriber. The runtime event stream is invalidation plus typed cue and
   voice events; it is not a text transport.
3. Keep caption view state in the Rune host and reread the authoritative turn
   snapshot after invalidation or lag. Never put captions in `Runtime` as a
   second transcript store.
4. Keep the stage overlay ordering in `Stage::backdrop`: background, model,
   cue status, then future captions and controls. A caption error should be an
   actionable local view state, not a hidden fallback.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before changing the
ownership boundary. The old caption skill's daemon/event instructions are
retired for Rune work.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test scenes`

Those targets cover the current stage and scene surfaces. Caption-specific
coverage is not present in the Rune app yet; add behavior coverage with the
view implementation rather than claiming the old Flutter tests prove it.

## Related paths

- Native model lifecycle and cue sinks: [`airi-character-rendering`](../airi-character-rendering/SKILL.md)
- Stage composition and control ownership: [`airi-stage-ui-surfaces`](../airi-stage-ui-surfaces/SKILL.md)
- Runtime voice playback: [`crates/anima-runtime/src/voice.rs`](../../../crates/anima-runtime/src/voice.rs)
