---
name: airi-prompt-builder-engine
description: >-
  Compose/debug daemon system prompts: persona join, grounding assembly, recent topics, semantic retrieval opt-ins, scene hint, datetime, and winnow history compaction. Request dispatch uses airi-llm-dispatch-gateway; marker execution uses airi-acting-cue-act-tokens.
---

# Prompt Builder Engine

Owns prompt composition inside the Rust daemon and the wire-shaped persona it joins. Flutter sends sections; the daemon is authoritative for grounding, ordering, budgets, and which history reaches the provider.

## Source map

- `crates/anima-channel/src/wire.rs`: `PersonaPrompt` and `PersonaPrompt::join` (fixed section order, `Nickname:` prefix, greeting bullets, dating-sim prefixes). `deny_unknown_fields` rejects daemon-owned keys such as `system`, `a2ui`, `genUi` inside `persona`. `genUi` is allowed (and expected) on the outer `ChatSendRequest` (`gen_ui`); only nesting it inside `persona` is rejected.
- `apps/flutter/lib/features/chat/chat_composer_controller.dart`: `personaFromCardDocument` builds the actual `PersonaPrompt` map sent by Flutter (`systemPrompt`, `nickname`, `description`, `personality`, `scenario`, `greetings` incl. ccv3 `first_mes`/`alternate_greetings`, `actingDirectives`, `artistryInstruction`, `textJournalInstruction`, `sandboxInstruction`). The Rust-only dating-sim fields (`dating_sim_premise`, `dating_sim_appearances`, `dating_sim_scene`) are not populated by this composer; do not claim Flutter sends them.
- `crates/anima-core/src/chat.rs`: `ChatService::build_system_prompt_with_persona`, `build_system_prompt_inner`, `cap_prompt_history`, `format_scene_hint_block`, `format_datetime_block`, `grounding_topics_enabled`, `grounding_memory_enabled`, `retrieval_embedder`.
- `crates/anima-core/src/grounding.rs`: `GroundingBlock`, `format_grounding_block`, `assemble`, `GroundingBudget` (`DEFAULT_MAX_TOTAL_CHARS` 7000, per-block 2500).
- `crates/anima-core/src/recent_topics.rs`: `score_recent_topics`, `RecentTopicItem` feeding (stopwords, unigram/bigram, recency decay, echo-chip weighting, top-ten).
- `crates/anima-core/src/compaction.rs`: standalone pure helpers `build_winnow_compaction_windows`, `cap_winnow_survivors_to_budget`, `estimate_message_list_tokens`, `WINNOW_TARGET_BUDGET_RATIO` (0.75), `WINNOW_WINDOW_SIZE` (2). Production chat does not call the window/survivor helpers; `crates/anima-core/src/chat.rs` `cap_prompt_history` imports only `estimate_tokens` and `WINNOW_TARGET_BUDGET_RATIO` and implements its own newest-first selection. Do not describe winnow windows as the production compaction path.
- `crates/anima-core/src/cards.rs`: `AiriGeneration` / `AiriGenerationCompaction` (`extensions.airi.generation.compaction`, `known.preserveToolHistory`).

## Composition order and invariants

1. Final order: client persona (`PersonaPrompt::join`) then daemon grounding (A2UI instruction when requested, unconditional datetime, grounding blocks), then scene hint last. See `build_system_prompt_with_persona` and `join_system_sections`.
2. Persona sections in `join` order: system prompt, nickname, description, personality, scenario, greetings, acting directives, artistry, text-journal, sandbox, dating-sim premise/appearance/scene. Empty sections are skipped; empty greetings become `- ` bullets.
3. `personaFromCardDocument` sends card `scenario` verbatim and never sets the Rust `PersonaPrompt` dating-sim fields; no storyline-replaces-scenario behavior is proven in the Flutter composer or daemon join. If a future client supplies dating-sim fields, `join` appends them after sandbox with fixed prefixes; until then treat that branch as wire-only.
4. Grounding block order inside `build_system_prompt_inner`: VLM analysis (turn-scoped, never persisted), short-term continuity, eternal/lifetime record, opt-in semantic memories, opt-in recent topics. `assemble` preserves insertion order under the 7000-char total budget; chat passes a lifted 7000 per-block cap so short-term memory is not truncated to 2500.
5. Scope before content: session scope (`session_scope`) filters summary rows via `prompt_summary_matches`; unknown/unscoped dimensions admit only global (NULL) rows, never all rows. Echo chips and recent-topic summaries are further filtered to the session/universe.
6. Continuity, retrieval, and topics are best-effort: a locked summary store, missing embedder, empty index, or retrieval error logs and skips the block; it must never abort the turn or lose the user message.
7. Semantic retrieval is opt-in: `grounding_memory_enabled` (direct flag, `universe_rag.enabled`, `first_hop_processor == UniverseRag`, or `cognition.search_engine.universe_rag_enabled`). Hits require `score > 0.0` and `score >= retrieval_min_score`; zero-score hits are never evidence. Embedder credentials come only from daemon provider table/settings, never the chat request.
8. Recent topics are opt-in per card (`grounding_topics_enabled` / `extensions.airi.groundingTopicsEnabled`). Sources feed `score_recent_topics` in order: user/assistant turns, newest-first scoped summary texts (filtered to this session or legacy rows with no source list), echo-chip phrases (`content` field else raw JSON).
9. Scene hint (`format_scene_hint_block`) is client text verbatim, trimmed, capped at 2500 chars with a truncation marker, appended after grounding. Blank/absent hint leaves the prompt byte-identical.

## History compaction

- `cap_prompt_history` in `crates/anima-core/src/chat.rs` builds only the prompt copy; persisted rows are never mutated. Unknown roles are skipped; images/tool payloads stay out of the text copy.
- When total cost exceeds `HISTORY_PROMPT_TOKEN_THRESHOLD`, budget drops to 75% of threshold (`WINNOW_TARGET_BUDGET_RATIO`), newest messages are kept first, then original order is restored.
- Only the newly inserted user message (`current_user_id`) bypasses the budget and is appended last content-wise; trigger-only turns have no bypass, so their last assistant message is costed normally.
- `estimate_tokens` (in `crates/anima-core/src/compaction.rs`): CJK code points cost 1 each, remainder `ceil(utf16_units / 4)`, blank text costs 1.
- Standalone helpers (tests only, not production): `build_winnow_compaction_windows` groups non-empty turns into windows of 2 (`User:` / character label lines, ids `w0`, `w1`, ...); `cap_winnow_survivors_to_budget` with no/zero threshold returns candidates unchanged. Production behavior is `cap_prompt_history` above.

## Symptoms

- Context missing every turn: check card opt-in flags (`groundingMemoryEnabled`, `groundingTopicsEnabled`) and scope filtering before blaming retrieval; unknown session admits only global rows.
- Duplicate or nested semantic header: map hits to `SemanticMemoryItem` directly; wrapping hits as prompt-block text nests its header inside the SemanticMemories header.
- Newest day of continuity clipped: per-block cap reverted to 2500; chat must lift it (see invariant 4).
- History vanishes after threshold: expected winnow at 75% budget, except the current user turn; verify with `cap_prompt_history` tests rather than changing persisted rows.
- Unexpected dating-sim text in prompt: the Flutter composer does not populate those Rust fields; check whether a non-Flutter client sent them rather than assuming storyline replacement happened.
- Persona section order changed: `PersonaPrompt::join` is the only ordering authority; daemon grounding always follows it.

## Verification

From repo root:

1. `cargo test -p anima-core --locked build_system_prompt` locks grounding order, opt-ins, scoping, echo chips, scene hint, and single-header semantic output. Expect all matching tests pass.
2. `cargo test -p anima-core --locked compaction` covers token estimation, winnow windows, and survivor capping. Expect all pass.
3. `cargo test -p anima-daemon --locked --test golden_chat golden_chat_persona_fixture_joins_in_fixed_order` proves the persona fixture joins in fixed order and daemon-owned keys are rejected inside `persona` at the wire. Expect that filtered test passes.
4. Manually toggle memory/topics opt-ins, grounded vs ungrounded session, and over-threshold history; confirm prompt gains blocks only when scoped and opted in, and persisted history is unchanged after compaction.

## Peers

- [LLM dispatch gateway](../airi-llm-dispatch-gateway/SKILL.md): provider request/stream after composition.
- [Interaction pipelines](../airi-interaction-pipelines/SKILL.md): end-to-end chat trace through gateway and Flutter feed.
- [Memory systems](../airi-memory-systems/SKILL.md): summary/journal scope ownership behind continuity blocks.
- [ACT tokens](../airi-acting-cue-act-tokens/SKILL.md): acting directive execution after prompt construction.
