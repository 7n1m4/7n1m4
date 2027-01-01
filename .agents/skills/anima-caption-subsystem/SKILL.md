---
name: anima-caption-subsystem
description: >-
  Trace Rune caption bars, floating text, settings preview, terminal sentence
  segmentation, cancellation and highlighting from consumed audio. Diagnose
  VRM head tracking, follow strength and fixed stage fallback.
---

# Caption subsystem

The stage displays the current reply, not a second transcript. To diagnose a
missing or stale caption, follow the reply from admission to the visible pane.

## Follow one reply

1. [`chat.rs`](../../../crates/anima-runtime/src/chat.rs) binds the character at
   turn admission. In [`shell.rs`](../../../apps/anima/src/shell.rs) check the
   selected session, actor, assistant message and current revision. Switching
   away and back must not reactivate queued speech or captions. Recover the
   transcript from a snapshot after lag; do not replay the missed effects.
2. [`captions.rs`](../../../apps/anima/src/stage/captions.rs) shows partial
   prose as one segment. Completion splits visible text into sentences with
   punctuation intact. A new message replaces the buffer; cancellation, failure
   and empty or control-only replies clear it. Quoted delimiters in ACT data and
   incomplete markers must never leak into the text. Do not modify stored prose.
3. [`voice/captions.rs`](../../../crates/anima-runtime/src/voice/captions.rs)
   matches spoken clips to visible source positions. The first segment starts
   active. Only consumed samples of the current job advance emphasis or page
   the floating text. A queued clip, a general meter event or elapsed time is
   not evidence that a word played. In `shell.rs`, `poll_speech` advances
   captions by position and sends `spoken_sample` by sequence. Mouth movement
   can continue within a phrase or with captions off. Stop must revoke late callbacks.
4. [`caption_settings.rs`](../../../apps/anima/src/stage/caption_settings.rs)
   previews draft changes. Save waits for outstanding reads and rebases
   untouched fields. A rejected save keeps the submission even after Back.
   [`settings/caption_preferences.rs`](../../../crates/anima-runtime/src/settings/caption_preferences.rs)
   distinguishes invalid values from unavailable storage. Neither permits a
   blind rewrite. The stage switch saves visibility with the corresponding
   control preference. Hiding keeps the edge; enabling from `none` selects
   the bottom edge.

## Layout and availability

Global disable and docking `none` suppress the overlay. Check single versus
multiple sentences, top versus bottom, font percentage, opacity, follow-stage
visibility, the dock and the chat inset. Head docking and a separate floating
plank are distinct. In `captions.rs`, `head_anchor` projects the visible VRM
frame's `Player::head_uv()` through `stage-model-frame` and placement scale.
`overlay` blends the fixed stage position toward that point by follow strength,
then applies signed offsets and clamps to the available pane. Zero strength,
an unresolved or hidden model, missing layout or absent coordinates leave the
fixed anchor. Keep the overlay transparent to pointer input. Story subtitles
belong to `story.rs`, not the caption buffer.

See [AGENTS.md](../../../AGENTS.md) and [the architecture](../../../AGENTS.md#12-repository-and-dependency-direction).
The old Flutter overlay and tether are read-only comparisons, not runtime
inputs. Do not reinstate a timer, daemon event or separate audio player.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --lib --test captions --test caption_settings --test stage_studio --test shell`
- `cargo test --locked -p anima-runtime --test chat --test settings --test voice --test transcript_display`

Compare `caption-stage` and `caption-settings` in a [PNG and tree](../anima-wave-parity/SKILL.md).
A static capture cannot prove device playback or cancellation timing.

## Related paths

- Native model lifecycle and cue sinks: [`anima-stage-rendering`](../anima-stage-rendering/SKILL.md)
- Stage composition and control ownership: [`anima-stage-rendering`](../anima-stage-rendering/SKILL.md)
- Runtime voice playback: [`crates/anima-runtime/src/voice.rs`](../../../crates/anima-runtime/src/voice.rs)
