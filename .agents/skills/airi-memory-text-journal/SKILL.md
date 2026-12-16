---
name: airi-memory-text-journal
description: >-
  Implement/debug long-term text journal (LTMM) in Rust daemon and Flutter:
  scoped append/search, kind whitelist, immutable entries, explicit user
  deletion, legacy NULL-scope rows, journal_scope failures. Retrieval ranking
  and remote sync are separate/out of scope.
---

# Long-Term Text Journal (LTMM)

Daemon-owned SQLite journal; Flutter only calls RPC and renders results.

## Anchors

- Store: `crates/anima-store/src/lib.rs` — `Database`, `JournalRepo`, `StoredJournalEntry`, `JournalScope`, `JOURNAL_KINDS`, `append_scoped`, `search_scoped`, `delete`.
- Core: `crates/anima-core/src/memory/journal.rs` — `TextJournalService`, `JournalKind` (`note|dream|milestone|summary`), `append_scoped`, `append_with_embedding_scoped`. (The former per-kind append helpers retired; callers pass the kind explicitly.)
- Gateway: `crates/anima-daemon/src/gateway.rs` — gated `journal.append`, `journal.search`, gated `journal.delete`.
- Flutter: `apps/flutter/lib/daemon_client/daemon_client.dart` (`journalAppend`, `journalSearch`, `journalDelete`); `apps/flutter/lib/features/memory/memory_screen.dart` (scope keys `memory-character-scope`/`memory-universe-scope`, debounced search, append, delete).

## Invariants

- Append-only for tools/workers: `TextJournalService` has no update/delete; corrections are new entries (Sacred Journal Rule).
- Sole deletion exception is explicit user action: `JournalRepo::delete(id)` deletes the `journal_entries` row and its `memory_embeddings` row (`kind='journal'`) in one transaction, returning whether a row was removed. Never invoke from assistant tools or background loops.
- `append_scoped` atomically writes both tables, rejects blank content and non-whitelisted kinds, sets `created_at == updated_at`, stores content verbatim. Optional caller-supplied embedding only — never call a provider on append; lexical row uses `[]` fallback.
- `JournalScope{character_id, universe_id}`: `None` = unfiltered (`JournalScope::all()`), `Some(x)` = exact match. Legacy NULL-scope rows appear only unfiltered; never silently assign them to the active scope.
- Filter scope in SQL before `LIMIT` (`search_scoped`); post-filtering drops valid rows. Gateway `journal.search` scans are capped (`JOURNAL_SEARCH_SCAN_CAP`, `JOURNAL_SEARCH_MAX_SCAN_BYTES`, `truncated` flag).

## Contract and failures

- `journal.append`: non-blank `content`, `kind` default `note` (unknown coerces to `note` at gateway; store whitelist still guards), optional snake_case `character_id`/`universe_id`, optional finite `embedding`/`embeddingVector` (non-finite dropped, capped at `JOURNAL_EMBEDDING_MAX_DIM`). After a successful append, the gateway best-effort stages an in-memory journal intrusion for the next enabled chat turn (`ChatService::maybe_stage_journal_intrusion`, timestamp from `crate::audit::now_ms()`) when the active card opts in (`extensions.airi.textJournal.injectJournalContext`) and the entry scope is global (`character_id` `None`) or matches the active card; disabled/no active card/other-character scope leaves pending staging intact. Reply unchanged (`id` + scope echo); staging is in-memory (lost on restart) and not part of store persistence.
- `journal.search`: `query`, `limit` default 50 (`rpc_limit`), optional scope keys, optional `queryEmbedding`/`query_embedding` for cosine ranking. Flutter must omit absent scope keys entirely — consecutive scoped searches stay independent.
- `journal.delete`: non-empty `id` ≤256 bytes, gated; reply `{"deleted": bool}`. `deleted:false` = already gone, not an error; `missing id`/`id exceeds cap` = client bug.
- Symptoms: cross-scope leak → stale/null scope sent or filter after limit; legacy rows missing under scope → expected NULL behavior; truncated search → narrow scope before raising limits.
- UI is consumption only: reload via `journal.search` after append/delete. No Flutter-side persistence, no remote sync start. Wire/gating: [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md); prompt consumption: [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md).

## Verification (narrow, unexecuted)

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.

1. From repo root: `cargo test -p anima-store --locked --test journal_scoping scoped_insert_search_filtered_and_unfiltered` — scoped row found by matching/unfiltered search, absent otherwise.
2. From repo root: `cargo test -p anima-core --locked append_helpers_write_expected_kinds` — `note`/`milestone`/`dream` kinds persisted.
3. From `apps/flutter`: `flutter test test/journal_scope_test.dart` — independent consecutive scopes, snake_case payloads, both scope controls rendered. Add `test/memory_screen_test.dart` when touching delete/list rendering.
