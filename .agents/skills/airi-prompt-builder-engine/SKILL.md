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
- `crates/anima-core/src/chat.rs`: `ChatService::build_system_prompt_with_persona_for_turn`, `build_system_prompt_inner`, `cap_prompt_history`, `format_scene_hint_block`, `format_datetime_block`, `grounding_topics_enabled`, `grounding_memory_enabled`, `retrieval_embedder`; intrusion staging/lease lifecycle (`stage_journal_intrusion`, `maybe_stage_journal_intrusion`, `stage_artistry_intrusion`, `pending_journal_intrusion`, `pending_artistry_intrusion`, per-turn leases in `build_system_prompt_with_persona_for_turn`, commit/rollback at the persistence boundary). The caller-owned `stream` path does not lease or inject intrusions.
- `crates/anima-core/src/grounding.rs`: `GroundingBlock` (incl. verbatim `Intrusion { text }`), `format_grounding_block`, `assemble`, `GroundingBudget` (`DEFAULT_MAX_TOTAL_CHARS` 7000, per-block 2500).
- `crates/anima-core/src/intrusions.rs`: pure formatters/constants for dream/journal/artistry intrusions and the dating-sim climax formatter (historical templates/gates/elapsed rounding; empty string = gate closed). The climax formatter is pure-only: no live chat wiring, because persisted dating state lacks `enabled`/`positiveScore`/`negativeScore`. The journal producer has landed: gateway `journal.append` calls `ChatService::maybe_stage_journal_intrusion` best-effort after a successful append, staging only when the entry `character_id` is `None`/global or equals the active card id AND the active card's `extensions.airi.textJournal.injectJournalContext` is true (disabled/no active card/other-character scope leaves pending staging untouched; staging is in-memory and lost on restart). Dream synthesis and Rust image-journal/artistry producers remain absent; the dating-sim climax remains pure-only pending persisted state/decisions.
- `crates/anima-core/src/recent_topics.rs`: `score_recent_topics`, `RecentTopicItem` feeding (stopwords, unigram/bigram, recency decay, echo-chip weighting, top-ten).
- `crates/anima-core/src/compaction.rs`: standalone pure helpers `build_winnow_compaction_windows`, `cap_winnow_survivors_to_budget`, `estimate_message_list_tokens`, `WINNOW_TARGET_BUDGET_RATIO` (0.75), `WINNOW_WINDOW_SIZE` (2). Production chat does not call the window/survivor helpers; `crates/anima-core/src/chat.rs` `cap_prompt_history` imports only `estimate_tokens` and `WINNOW_TARGET_BUDGET_RATIO` and implements its own newest-first selection. Do not describe winnow windows as the production compaction path.
- `crates/anima-core/src/cards.rs`: `AiriGeneration` / `AiriGenerationCompaction` (`extensions.airi.generation.compaction`, `known.preserveToolHistory`).

## Composition order and invariants

1. Final order: client persona (`PersonaPrompt::join`) then daemon grounding (A2UI instruction when requested, unconditional datetime, grounding blocks), then scene hint last. See `build_system_prompt_with_persona_for_turn` / `build_system_prompt_inner` and `join_system_sections`.
2. Persona sections in `join` order: system prompt, nickname, description, personality, scenario, greetings, acting directives, artistry, text-journal, sandbox, dating-sim premise/appearance/scene. Empty sections are skipped; empty greetings become `- ` bullets.
3. `personaFromCardDocument` sends card `scenario` verbatim and never sets the Rust `PersonaPrompt` dating-sim fields; no storyline-replaces-scenario behavior is proven in the Flutter composer or daemon join. If a future client supplies dating-sim fields, `join` appends them after sandbox with fixed prefixes; until then treat that branch as wire-only.
4. Grounding block order inside `build_system_prompt_inner`: VLM analysis (turn-scoped, never persisted), short-term continuity, eternal/lifetime record, opt-in semantic memories, opt-in recent topics, then intrusion blocks (`GroundingBlock::Intrusion`, rendered verbatim) appended after recent topics and before `assemble`/scene hint — dream→journal→artistry relative order under the historical `[INSPECTIVE DREAM STATE]` / `[INSPECTIVE JOURNAL REFLECTION]` / `[INSPECTIVE ARTWORK AWARENESS]` wrappers; the scene hint remains after all grounding. `assemble` preserves insertion order under the 7000-char total budget; chat passes a lifted 7000 per-block cap so short-term memory is not truncated to 2500.
5. Scope before content: session scope (`session_scope`) filters summary rows via `prompt_summary_matches`; unknown/unscoped dimensions admit only global (NULL) rows, never all rows. Echo chips and recent-topic summaries are further filtered to the session/universe.
6. Continuity, retrieval, and topics are best-effort: a locked summary store, missing embedder, empty index, or retrieval error logs and skips the block; it must never abort the turn or lose the user message.
7. Semantic retrieval is opt-in: `grounding_memory_enabled` (direct flag, `universe_rag.enabled`, `first_hop_processor == UniverseRag`, or `cognition.search_engine.universe_rag_enabled`). Hits require `score > 0.0` and `score >= retrieval_min_score`; zero-score hits are never evidence. Embedder credentials come only from daemon provider table/settings, never the chat request.
8. Recent topics are opt-in per card (`grounding_topics_enabled` / `extensions.airi.groundingTopicsEnabled`). Sources feed `score_recent_topics` in order: user/assistant turns, newest-first scoped summary texts (filtered to this session or legacy rows with no source list), echo-chip phrases (`content` field else raw JSON).
9. Scene hint (`format_scene_hint_block`) is client text verbatim, trimmed, capped at 2500 chars with a truncation marker, appended after grounding. Blank/absent hint leaves the prompt byte-identical.
10. Intrusion staging is in-memory on `ChatService` (lost on daemon restart; card `pendingJournalMoment`/`pendingArtistryMoment` are schema mirrors, not the live source) and leased once per send keyed by the stable send turn id — tool rounds reuse the built system prompt and never re-lease. Commit happens on persisted assistant content, including stopped-with-partial-content; rollback on error/empty/stopped-empty restores pending journal/artistry only if the slot is still free (newer staging wins). Dream injection reads the active card's `dreamState.pendingDreamChips/Timestamp`; commit (only when dream was leased) clears those fields surgically in the stored card (editor/CC-wrapped shapes), while rollback leaves the card dream fields untouched.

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
- Intrusion missing on a live `send`: check in-memory staging (lost on restart; the journal producer stages automatically only for unscoped/active-card entries when the active card opts into `injectJournalContext` — dream/artistry have no producer yet), the card's per-kind inject flags, and the path — caller-owned `stream` never leases/injects. A dream still present after a failed/empty turn is expected: rollback leaves card dream fields untouched; only commit clears them.

## Verification

**Red→Green TDD:** any prompt-composition bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-core --locked build_system_prompt` red → minimal fix → same green), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`) for any Dart side.

From repo root:

1. `cargo test -p anima-core --locked build_system_prompt` locks grounding order, opt-ins, scoping, echo chips, scene hint, and single-header semantic output. Expect all matching tests pass.
2. `cargo test -p anima-core --locked compaction` covers token estimation, winnow windows, and survivor capping. Expect all pass.
3. `cargo test -p anima-daemon --locked --test golden_chat golden_chat_persona_fixture_joins_in_fixed_order` proves the persona fixture joins in fixed order and daemon-owned keys are rejected inside `persona` at the wire. Expect that filtered test passes.
4. Manually toggle memory/topics opt-ins, grounded vs ungrounded session, and over-threshold history; confirm prompt gains blocks only when scoped and opted in, and persisted history is unchanged after compaction.
5. `cargo test -p anima-core --locked --lib intrusion` covers the pure intrusion formatters and the chat staging/lease/commit/rollback slice (incl. dream card clear on commit only). Expect all matching tests pass.
6. `cargo test -p anima-daemon --locked journal_append` covers the journal producer (`journal.append` staging for unscoped/matching scope when opted in; no staging when disabled/other-scope).

## Peers

- [LLM dispatch gateway](../airi-llm-dispatch-gateway/SKILL.md): provider request/stream after composition.
- [Interaction pipelines](../airi-interaction-pipelines/SKILL.md): end-to-end chat trace through gateway and Flutter feed.
- [Memory systems](../airi-memory-systems/SKILL.md): summary/journal scope ownership behind continuity blocks.
- [ACT tokens](../airi-acting-cue-act-tokens/SKILL.md): acting directive execution after prompt construction.
