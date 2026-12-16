---
name: airi-memory-chat-sessions
description: >-
  Implement/debug chat-session lifecycle: create/list/fork/activate/delete,
  JSONL export and import, universe/character retagging, auto-title, active
  session persistence. Prompt/greeting composition uses
  airi-prompt-builder-engine; wire transport uses airi-daemon-rpc.
---

# Chat Sessions — Rust Daemon + Flutter UI

Daemon owns sessions/messages in SQLite. Flutter (`SessionsScreen`) is
consumption/UI only: list, fork, activate, retag, import/export, delete.

## Owners

- Storage: `SessionRepo`, `StoredSession`, `StoredMessage` in
  `crates/anima-store/src/lib.rs`. Row: `id`, `title`, `created_at`,
  `updated_at`, JSON `metadata` (holds `universeId`/`characterId`).
- Turns: `ChatService` in `crates/anima-core/src/chat.rs` (`new_session`,
  `ensure_session`, `send_message`, `persist_assistant`, `register_cancel`).
  User turn persists immediately; assistant once on stream finish; stopped
  turns persist non-empty partial text, cancelled turns none.
- Snapshots: `export_bounded` (live export; the former unbounded JSONL export retired), `import_jsonl`,
  `ExportOutcome`, `ImportOutcome`, `ImportStatus`, `EXPORT_MAX_BYTES` in
  `crates/anima-core/src/sessions.rs`. Pure SQLite; callers transport payload.
- Daemon verbs in `crates/anima-daemon/src/gateway.rs`: `sessions.create`,
  `sessions.list`, `sessions.export`, `sessions.import`, `sessions.delete`,
  `sessions.fork`, `sessions.activate`, `sessions.universe.set`,
  `sessions.character.set`, `sessions.auto_title`.
- Flutter: `apps/flutter/lib/features/sessions/sessions_screen.dart`
  (`_load`, `_loadMore`, `_export`, `_delete`, `_fork`, `_activate`,
  `_autoTitle`, `_setUniverse`, `_import`, `_openChat`); client calls in
  `apps/flutter/lib/daemon_client/daemon_client.dart` (`sessionsListPage`,
  `sessionsExport`, `sessionsDelete`, `sessionsFork`, `sessionsActivate`,
  `sessionsUniverseSet`, `sessionsImport`).

## Invariants / pitfalls

- Import (`ImportStatus::as_str`): `applied` (new/newer revision, replaces
  atomically), `duplicate` (same revision+content, no-op), `older` (incoming
  older; local canonical), `conflict` (same revision, divergent; local
  canonical). Only `applied` is success — Flutter refreshes list only then.
- Delete replies `SessionDeleteReply { deleted }`: `deleted: false` (missing
  session) is still success — row removed + list refresh. Missing/misspelled
  `session_id` → typed `invalid request`, not empty-string delete.
- Activate: explicit id validated via `SessionRepo::get` before any write;
  unknown id errors (`unknown session: <id>`) without clobbering stored
  choice. No id: keep valid stored choice, else heal to busiest session.
  Reply `{ok, session_id}`. Fork: optional `at_index` (snake/camel), absent
  forks whole history; activating fork isolates its history from source.
- `.universe.set`/`.character.set` rewrite only that metadata key; malformed
  metadata is rejected (`parse_metadata`), never reset to `{}`.
- Export reads `session_id` only; bounded 8 MiB → `EXPORT_TOO_LARGE`, never
  truncated. Missing/empty session on send auto-creates (`ensure_session`).
  Do not start remote/BYOS sync from this layer.

## Symptoms → first check

- "Import succeeded, session unchanged" — `duplicate`/`older`/`conflict`
  treated as success, or list refresh skipped.
- "Activate clobbered previous session" — write before existence check, or
  stale id passed to `_openChat(initialSessionId:)`.
- "Lost universe/character after retag" — metadata rewritten wholesale.
- "Delete left stale row" — `deleted: false` treated as failure.

## Verification (unexecuted)

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchor: `apps/flutter/test/tdd/w287_sessions_screen_tdd_test.dart`.

- From repo root: `cargo test -p anima-daemon session_execution_tests` —
  expect `sessions_golden_execution_drives_real_handlers_and_store` and
  `activated_fork_isolates_source_history` green, 0 failures
  (`crates/anima-daemon/src/session_execution_tests.rs`).
- Flutter: `apps/flutter/test/sessions_ui_test.dart`,
  `apps/flutter/test/sessions_delete_test.dart`,
  `apps/flutter/test/sessions_import_test.dart`,
  `apps/flutter/test/sessions_golden_execution_test.dart` — expect green;
  UI tests assert RPC counts and list refresh after delete/import.

## Boundaries

Prompt/greeting: [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md).
Wire: [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md). Settings:
[airi-settings](../airi-settings/SKILL.md). Consuming pillars:
[airi-memory-systems](../airi-memory-systems/SKILL.md).
