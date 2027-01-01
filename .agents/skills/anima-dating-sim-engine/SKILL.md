---
name: anima-dating-sim-engine
description: >-
  Trace the Rune Story view through typed scene requests, saved choices,
  cancellation, retry and revision-checked persistence. Diagnose narrative
  generation, per-character progress, mood and intimacy evaluation.
---

# Story and dating simulation

Start in `apps/anima/src/story.rs` (`refresh`, `scene_view`, `advance`,
`retry`, `cancel_work`, `stop`). `crates/anima-runtime/src/story.rs` owns
`StoryState`, `StoryRequest`, `StoryAction`, `StoryCancellation` and committed
`StoryTurn` results. Follow [AGENTS.md](../../../AGENTS.md). The older
`apps/flutter/lib/features/dating_sim/dating_screen.dart` is a reference for
visible behavior, not a second persistence or provider path.

## Trace a turn

1. `current_character` prefers the page selection, then stage ID, then first
   card. No character means a selection prompt. `story_state` loads by ID
   without inference. `decode_story` reads legacy string/object progress,
   drops nonfinite metrics and refuses another embedded owner. Distinguish
   empty legacy data from a storage error; don't offer a premise on a failed
   read or fabricate a subtitle or choice.
2. `Begin` needs a nonblank premise and no existing transcript, subtitle or
   choices. `Choice` must match an offered string. Carry the displayed revision
   and character through `advance_story`. Only one page operation can be
   pending; changing characters clears old drafts, recall and pending work.
3. `bounded_context` keeps a UTF-8-safe 8 KiB tail including the action. Pass
   saved universe, numeric mood and intimacy to the existing narrative service
   with the saved provider/model. `crates/anima-core/src/dating_sim_choices.rs`
   caps the subtitle at 4 KiB and up to four choices at 512 bytes each. No
   valid output means unavailable, never a locally invented scene.
4. `commit_story` compares the original row in a transaction, checks
   cancellation and revision, preserves unknown object fields and publishes
   `StoryChanged` after commit. Display the committed transcript (action then
   subtitle), not speculative text. Cancellation can race commit: reload the
   saved state. On provider failure retain the action for explicit retry; on
   stale or invalid selection refresh instead of replaying it. Never surface
   raw provider responses, prompts, SQL or credentials.

## Keep evaluation separate

`evaluate_story` uses `evaluate_with_settings` in
`crates/anima-core/src/dating_sim.rs`. `evaluate_parameters` clamps deltas to
resulting metrics in 0–100; disabling intimacy progression preserves intimacy
without freezing tension. Numeric narrative mood, evaluator emotion and
`Variables::mood()` are distinct: Max needs both metrics above 80; otherwise
tension above 60 is High, below 30 Low, else Normal. A saved preference is not
proof of automatic ticks or scenery playback. Summaries and recall follow
`story_scope` (character and universe); event history is a separate ledger.

## Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test story
cargo test --locked -p anima-app --features ui-test --test story
```

Check a subtitle-only save, unavailable provider, Unicode context, late
completion after switching characters and a rejected write. Verify durable
history, not only the disappearance of a progress indicator.
