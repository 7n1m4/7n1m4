---
name: airi-prompt-builder-engine
description: >-
  Trace a Rune chat request into scoped Rust prompt assembly, persona, visual
  context, summaries, lifetime memory, optional retrieval, recent topics and
  history budgets. Distinguish chat grounding from the Recall display.
---

# Trace the prompt sent by Chat

A visible row is not proof of prompt inclusion. Conversely, an unavailable
Recall tab does not disable all grounding. Follow the actual turn through
`apps/anima/src/chat/mod.rs`, `crates/anima-runtime/src/chat.rs` and
`crates/anima-core/src/chat.rs`. The views do not assemble a second prompt or
call a daemon. See [AGENTS.md](../../../AGENTS.md).

## From selection to provider

1. Identify the session, selected character and universe at admission. Runtime
   `accept` reads session metadata and captures context for the turn. Distinguish
   the saved session character from the stage card used when there is no scoped
   character. A later selection change is not permission to retarget the turn.
2. Follow `send_accepted_message_with_attachments` into core. The small builder
   in `crates/anima-core/src/prompt.rs` handles persona/profile text; it is not
   responsible for every model input. Search for `build_system_prompt_inner`
   when diagnosing missing memory. Compare the actual outgoing provider messages,
   not an intermediate formatter or a displayed transcript.
3. Check recent UTC day keys and `prompt_summary_matches`. Scoped summaries feed
   continuity. Missing dimensions do not mean all owners. A failed summary read
   can omit a day without aborting the turn. Story's explicit rebuild uses local
   dates; see [summary storage and generation](../airi-memory-short-term/SKILL.md).
4. Inspect the ordered grounding blocks: turn-local vision analysis, continuity,
   card lifetime record, optional semantic memories, recent topics and any
   supplied intrusion blocks. `crates/anima-core/src/grounding.rs` budgets the
   formatted projection in insertion order. The default 2,500-character block
   cap is not the total 7,000-character budget; continuity has its own allowance.
   Truncation must not change persisted rows. Keep scene hints separate.
5. Semantic lookup needs opt-in, an embedder and qualified positive hits. Recent
   topics are a separate opt-in. `crates/anima-core/src/recent_topics.rs` scores
   supplied turns, summaries and echo phrases. Echoes require the session's
   character and the same universe or a global chip. A missing universe admits
   global chips only. A chip need not appear verbatim in the final request.

## Distinguish absent context from failure

- The Rune Memory page passes no embedding backend to its explicit recall query.
  That `Unavailable` result is not a chat request. Inspect the separate
  [retrieval path](../airi-memory-retrieval-engine/SKILL.md) before changing ranking.
- `AppEvent::MemoryChanged` requests a refresh; it does not push context into an
  accepted turn. A summary or chip saved later is not retroactive prompt text.
- `crates/anima-core/src/compaction.rs` and `crates/anima-core/src/intrusions.rs`
  are helpers. Check the caller and outcome before claiming a compaction write,
  generation job or consumed lease. Never log raw user prompts or credentials.

## Focused coordinator checks

Use `cargo test --locked -p anima-runtime --test chat --test memory` and
`cargo test --locked -p anima-app --features ui-test --test chat --test memory`.
Use two universes, distinct synthetic markers and a captured provider request.
Assert the selected marker and absence of unrelated text. Test the real selection
and send action separately from pure formatting and [memory storage](../airi-memory-systems/SKILL.md).
