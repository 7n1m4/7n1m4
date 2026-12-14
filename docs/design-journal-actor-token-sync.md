# `<|ACTOR:|>` Token Sync — diagnostics journal (pointer)

> **wave58 rewrite pointer:** Live homes: daemon actor/cue handling (`crates/anima-daemon/src/events.rs`); Flutter speech/stage (`apps/flutter/lib/speech/`, `apps/flutter/lib/features/stage/`). Deleted Vue `speechStore`/README paths below are historical (web-death C3, 2026-12-13); the root-cause journal below is preserved as shipped-fix evidence.

**Status:** historical root-cause journal; the verified fixes shipped, the technical content moved into code.

The `<|ACTOR:actor_id|>` swap-token pipeline — global `speechStore` clock skew, the
generation vs. playback vs. watcher writers, the missing playback barrier, the
chunker text-swallowing bug, single-flight model sync, and the current scoped
resolution/prefetch/handoff implementation — is documented in
[`packages/stage-ui/src/components/scenes/README-actor-token-pipeline.md`](../packages/stage-ui/src/components/scenes/README-actor-token-pipeline.md).

Independent line-by-line validation of the original diagnosis:
[`docs/archive/design-actor-token-sync-postmortem.md`](./archive/design-actor-token-sync-postmortem.md).

Skill: `airi-acting-cue-act-tokens`.