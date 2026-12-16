---
name: airi-memory-systems
description: >-
  Map/trace AIRI memory ownership across Rust daemon and Flutter UI: journal, STMM, echo chips, retrieval, sessions, event log, grounding, universe scope. Debug cross-pillar scope leaks, unavailable-vs-empty RPC, stale prompt context. Prompt assembly uses airi-prompt-builder-engine; wire calls use airi-daemon-rpc.
---

# AIRI Memory Systems — ownership hub

Daemon owns persistence and business logic; Flutter is sole UI and only consumes/renders daemon replies. Never fabricate memory rows in Dart, and do not start remote sync from memory surfaces.

## Pillar map

| Pillar | Owning code | Guide |
|---|---|---|
| Chat sessions | `crates/anima-core/src/sessions.rs` (`export_bounded`, `import_jsonl`); `sessions`/`messages` tables in `crates/anima-store/src/lib.rs` | [airi-memory-chat-sessions](../airi-memory-chat-sessions/SKILL.md) |
| Text journal | `crates/anima-core/src/memory/journal.rs` (`TextJournalService`, `JournalKind`) over `JournalRepo`; `journal_entries` table | [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md) |
| Short-term memory | `crates/anima-core/src/memory/short_term.rs` (`ShortTermMemoryService`, `bucket_sessions_by_day`, `session_scope`); `summaries` table | [airi-memory-short-term](../airi-memory-short-term/SKILL.md) |
| Retrieval / embeddings | `crates/anima-core/src/memory/retrieval.rs` (`MemoryRetrieval`, `search_scoped`, `search`), `crates/anima-core/src/memory/embedding.rs` (`Embedder`, `EmbeddingClient`); `memory_embeddings` table | [airi-memory-retrieval-engine](../airi-memory-retrieval-engine/SKILL.md) |
| Echo chips | `crates/anima-core/src/memory/echo.rs` (`EchoService`, `EchoChip`); `echo_chips` table | [airi-memory-echo-chips](../airi-memory-echo-chips/SKILL.md) |
| Event log | `crates/anima-core/src/event_log.rs` (`EventLogService`, `AiriSystemEvent`) — in-memory only, cap 500 | [airi-memory-event-log](../airi-memory-event-log/SKILL.md) |
| Grounding | `crates/anima-core/src/grounding.rs` (`GroundingBlock`, `assemble`, `budget_grounding_messages`); pure formatting/budgeting, no storage | [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md) |
| Memory UI | `apps/flutter/lib/features/memory/memory_screen.dart`, `apps/flutter/lib/features/settings/memory_signals_screen.dart` | [airi-memory-ui-pages](../airi-memory-ui-pages/SKILL.md) |

Storage handle: `Database` in `crates/anima-store/src/lib.rs`. Errors and empty results are distinct: an RPC/protocol error or unavailable verb is a failure state, while a successful reply with zero rows is genuinely empty — never render an error as “no memories” or vice versa.

## Retrieval paths (do not conflate)

- `journal.search` (gateway in `crates/anima-daemon/src/gateway.rs`, client `journalSearch` in `apps/flutter/lib/daemon_client/daemon_client.dart`) queries `journal_entries` directly: lexical by default, cosine-ranked when a query embedding is supplied.
- `retrieval.status` does **not** mirror search: gateway handler returns `{ "available": core.available() }`, so it can be `true` whenever the core is up. Only `retrieval.search` always replies `available: false` with empty `entries`/`results` (no embeddings backend wired at the gateway) — an empty result there means unavailable, not “no matches”. Check `retrievalStatus()` before interpreting emptiness.
- In-chat retrieval is separate: `crates/anima-core/src/chat.rs` opts in only when `grounding_memory_enabled()` and an embedder exist, then calls `MemoryRetrieval::search_scoped(query, None, RETRIEVAL_TOP_K, &scope)` and maps positive-score hits into `GroundingBlock::SemanticMemories`. Two distinct degradations: **no embedder** (`retrieval_embedder()` returns `None` — provider/settings resolution failure) skips the block entirely and never aborts the turn; **embedder present but query-embedding call errors** inside `search_scoped` degrades to lexical-only ranking (`query_vector = None`, `hybrid_score` yields the lexical score alone) and still returns hits. DB errors still propagate.

## Lifetime text (consumption only)

No lifetime generation/provisioning pipeline is asserted. The only anchored consumption is in `crates/anima-core/src/chat.rs`: the active card's `eternal_record` is formatted by `format_eternal_record_block` and pushed as `GroundingBlock::LifetimeMemory`, rendered by `format_lifetime_memory_block` in `crates/anima-core/src/grounding.rs`. Missing/empty record pushes nothing. Do not invent a build verb, table, or resume flow.

## Scopes and invariants

- Rows carry nullable `character_id`/`universe_id`. Distinguish three states: scoped to a character/universe, NULL-scoped (legacy/global), and unscoped `JournalScope::all()` / default `SummaryScope` — they are not interchangeable, and conflating them leaks memory across universes. Match with `session_matches_scope`/`session_scope` in `short_term.rs` and scoped repo queries in `crates/anima-store/src/lib.rs`.
- `retag_universe` in `crates/anima-store/src/lib.rs` moves only `universe_id` on `journal_entries`, `summaries`, `echo_chips`; content/timestamps untouched, NULL rows untouched, re-run is a no-op.
- Journal core is append-only: `TextJournalService` exposes append/list/count, no update/delete. `journal.delete` is an explicit gateway/UI-layer exception — do not add core update paths or rewrite entries during retagging.
- Event log is non-persistent (`Arc<Mutex<...>>`, newest-first, truncated at 500): disappearance on daemon restart is expected, not sync loss. `event_log.append/recent/clear` are the only surfaces.
- Grounding budgets truncate in insertion order (`DEFAULT_MAX_TOTAL_CHARS`, `DEFAULT_MAX_PER_BLOCK_CHARS` in `grounding.rs`). Memory present in DB but absent from prompt usually means wrong scope first, budget truncation second.
- STMM day keys are local-time (`format_local_day_key`/`local_day_key`, `bucket_sessions_by_day` in `short_term.rs`); regrouping by UTC makes today/yesterday summaries vanish or duplicate.
- Session export is bounded: `export_bounded` in `sessions.rs` fails oversized exports instead of silently truncating.

## Flow

Session rows → STMM rebuild (daemon) → journal appends index lexically in `JournalRepo` → optional embeddings enable cosine ranking → grounding assembles budget-limited blocks → Flutter renders daemon replies only. Search typing is presentation (debounce/kind filter in `memory_screen.dart`); scoring and scope stay daemon-side.

## Verification artifacts (named, not run here)

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchors: `apps/flutter/test/tdd/w288_memory_screen_tdd_test.dart`, `apps/flutter/test/tdd/w277_memory_signals_screen_tdd_test.dart`.

- `crates/anima-store/tests/journal_scoping.rs` — scope isolation.
- `apps/flutter/test/memory_ui_test.dart` — real `journal.search` verb, presentation-only filtering, unavailable surfaces fabricate nothing; plus `apps/flutter/test/journal_scope_test.dart`.
- `crates/anima-daemon/src/stmm_upsert_tests.rs`, `crates/anima-daemon/src/journal_retrieval_execution_tests.rs`, `crates/anima-daemon/src/session_execution_tests.rs`.
- Narrow command (cwd = repo root, not run here): `cargo test -p anima-core --locked --lib memory::retrieval` — expect retrieval unit tests green, including lexical-fallback-on-embedding-error; from `apps/flutter/`: `flutter test test/memory_ui_test.dart` — expect journal search to call the real verb and unavailable surfaces to fabricate nothing.

## Related

- [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md), [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md), [airi-settings](../airi-settings/SKILL.md)
