---
name: airi-memory-retrieval-engine
description: >-
  Implement/debug memory retrieval and embedding search, hybrid cosine/lexical
  ranking, journal.search scoping, 5W-expanded queries, stale/empty hits.
  Journal storage uses airi-memory-text-journal; prompt consumers use
  airi-prompt-builder-engine.
---

# Memory Retrieval Engine

## Owns vs neighbors

- Owns daemon-side candidate scoring and ranking over stored embeddings/journal rows, plus the `retrieval.*` and `journal.search` wire verbs.
- Does not own journal persistence (see [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md)) or prompt assembly (see [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md)).
- The Rust daemon owns the SQLite store (`airi.sqlite`); Flutter is a client only. No remote sync start.

## Core hybrid retrieval (chat grounding)

1. `crates/anima-core/src/memory/retrieval.rs`: `MemoryRetrieval::search` / `search_scoped`, `hybrid_score`, `cosine`, `lexical_overlap`. (`search_expanded`/`build_prompt_block`, `MemoryIndexer`, and `five_w::FiveWAnalysis` retired in the conveyor waves.)
2. `crates/anima-core/src/memory/embedding.rs`: `Embedder` trait, `EmbeddingClient` (OpenAI-compatible `POST {base_url}/embeddings`), `DEFAULT_EMBEDDING_MODEL = "text-embedding-3-small"`, `EmbeddingError::{Transport,Empty,Decode,InvalidConfig}`.
3. Table `memory_embeddings` (migration v3) via `MemoryEmbeddingRepo::list_for_prompt`; at most `MAX_EMBEDDINGS_SCANNED = 2000` most-recent rows scored per query.
4. Score: `hybrid = 0.75 * cosine + 0.25 * Jaccard-token-overlap` (`SEMANTIC_WEIGHT`/`LEXICAL_WEIGHT`). Sort desc by score, tie-break `source_id` asc, truncate `top_k`. Empty query or `top_k == 0` returns empty without touching the DB.
5. Embedding failure degrades, never fails: if the embedder errors/returns empty, or no candidate has a vector, `semantic` is `None` and ranking is lexical-only. DB errors still propagate as `Err`.
6. There is no live 5W expansion path: `search_expanded` and `five_w` retired; `search`/`search_scoped` take the query as given.
7. `kind` filters: `'journal'` | `'summary'`; `None` searches both. `search_scoped` applies `SummaryScope` (character/universe) before ranking — scope is a filter, not a re-ranking hint, in core retrieval.
8. Indexing: journal append writes text + supplied vector atomically; retrieval never writes the journal/summary source tables. (The former `MemoryIndexer` backfill path retired.)

## Daemon wire verbs (separate paths — do not conflate)

9. `crates/anima-daemon/src/gateway.rs`:
   - `retrieval.status` -> `{"available": core.available()}`; acks even when unavailable.
   - `retrieval.search` -> stub `{"available": false, "entries": [], "results": []}`. Only this verb lacks an embeddings backend; it never returns hits today. Do not "fix" ranking here, and do not generalize the stub to the chat path below.
   - `journal.search` -> LTMM search over `journal_entries`: optional `queryEmbedding`/`query_embedding` (capped `JOURNAL_EMBEDDING_MAX_DIM = 4096`) enables cosine ranking against the stored `embedding` column; without it, order is `created_at desc, rowid desc`. Bounded by `JOURNAL_SEARCH_SCAN_CAP = 100_000` rows and `JOURNAL_SEARCH_MAX_SCAN_BYTES = 8 MiB`; sets `truncated` when exceeded. `character_id`/`universe_id`: missing/null leaves that dimension unfiltered (not global-only, not an error).
10. Chat grounding is separate: `crates/anima-core/src/chat.rs` builds `MemoryRetrieval::new(db, retrieval_embedder)` only under `grounding_memory_enabled` (with `retrieval_embedder()`), and maps hits into grounding items so only one header appears. The former standalone prompt-block formatter retired; hits are mapped directly. `crates/anima-daemon/src/core.rs` also constructs a `MemoryRetrieval`; neither is the `retrieval.search` wire stub.

## Flutter consumption

11. `apps/flutter/lib/daemon_client/daemon_client.dart`: `retrievalSearch(query, {limit})` calls verb `retrieval.search`, decodes `entries` first, falls back to `results`, both empty when unavailable. `retrievalStatus()` reads `data['available'] == true`.
12. Flutter never embeds or ranks locally. Symptom "search returns nothing in UI": check `retrieval.status`/stub semantics first — empty is the current correct daemon reply, not a client bug, unless the journal path (`journal.search`) was intended.

## Invariants / failure symptoms

- Wire hygiene: `journal.search` replies must never carry `embedding`, vectors, secrets, or host paths; entry keys are exactly `id,kind,content,created_at,updated_at,character_id,universe_id` (golden-locked in the daemon test). Embeddings stay server-side.
- Determinism: identical `journal.search` payload returns identical ordered reply; ordering ties are stable (core: `source_id`; journal: `created_at, rowid` desc).
- Scope leak symptom (cross-character/universe hits): check `search_scoped` scope vs `journal.search` null-scope handling; `journal_search_isolates_two_scopes` is the oracle.
- Empty-after-unavailable symptom (stale hits): Flutter `retrievalSearch` must return `[]`, not previous results, when the daemon reports unavailable.
- Lexical-only surprise: scores drop but results persist when the embedding provider is down — that is designed degradation (`warn!` logged), not data loss.
- `retrieval.status` available ≠ search works: status reflects core availability only.

## Verification (unexecuted by this guide)

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchor: `apps/flutter/test/journal_retrieval_golden_execution_test.dart`.

```sh
# cwd: repo root
cargo test -p anima-daemon --locked journal_retrieval_execution_tests
# expect: journal_retrieval_golden_replays_through_real_handlers +
# journal_search_isolates_two_scopes pass against crates/anima-channel/fixtures/golden/trace.journal.retrieval.json
cargo test -p anima-core --locked memory::
# expect: retrieval/embedding module tests pass (hybrid_score, cosine, lexical_overlap, index_missing, five_w)
flutter test test/e2e_retrieval_search_test.dart   # cwd: apps/flutter
# expect: retrievalSearch emits retrieval.search verb, decodes entries/results fallback, empty when unavailable, no stale hits
```
