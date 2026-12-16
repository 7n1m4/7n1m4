---
name: airi-memory-event-log
description: >-
  Implement/debug daemon event log: AiriSystemEvent, EventLogService append/recent/recent_text/clear, event_log.append/recent/clear gateway verbs, 500-cap in-memory ledger. Conversation messages use airi-memory-chat-sessions; durable journal use airi-memory-text-journal.
---

# Memory Event Log (Rust daemon owns it)

Bounded system-activity ledger in the daemon. Flutter consumes it via RPC; it never stores events locally. Not chat history and not durable memory.

## Core owner

- `crates/anima-core/src/event_log.rs`: `AiriSystemEvent` (`id`, `timestamp`, `isoTime`, `category`, `type`/`event_type`, `source`, `textSummary`, `autonomous?`, `payload?`, `inspectable?`), `EventCategory` (`vision|tools|chat|proactivity|memory|stage|discord|agentic`, serde lowercase), `EventLogService` (`Arc<Mutex<Inner>>`), re-exported from `crates/anima-core/src/lib.rs`.
- `EventLogService::new()` caps at 500, newest-first (`insert(0, …)` + `truncate(cap)`). In-memory only: restart loses the log; no file/SQLite persistence.
- `append(event)`: fills empty `id` via `crate::new_id()`, `timestamp == 0` via `crate::now_ms()`, empty `isoTime` from `iso_time(timestamp)`; defaults `autonomous` from `payload["autonomous"]` else `false`, `inspectable` from a non-empty object payload. Returns the stored clone.
- `recent(limit)`: newest-first clones. `recent_text(limit)`: one `• [<format_time>] <textSummary>` line per event (`format_time` = `OffsetDateTime::time().to_string()`), `""` when empty. `clear()`: empties the vec.
- Symptom: events vanish on daemon restart is expected (in-memory); events beyond 500 silently drop.

## Daemon gateway

`crates/anima-daemon/src/gateway.rs` registers three verbs against `core.event_log_service()` (`None` → `"core unavailable"` error; constructed in `crates/anima-daemon/src/core.rs`):

| Verb | Gating | Params → reply |
|---|---|---|
| `event_log.append` | `gated(...)` | `category` (unknown/missing → `chat`), `id`, `timestamp`, `isoTime`, `type`, `source`, `textSummary`, `autonomous`, `payload`, `inspectable` → stored `AiriSystemEvent` JSON |
| `event_log.recent` | ungated `handler` | `limit` via `rpc_limit(value, 6)` → `{events, text}` (`text` = `recent_text(limit)`) |
| `event_log.clear` | `gated(...)` | ignores body → `{ok: true}` |

Invariant: append/clear are writes and stay `gated`; do not downgrade them to plain handlers. Unknown category never errors: it becomes `chat`.

## Flutter consumption (UI only, no generation/storage)

- `apps/flutter/lib/daemon_client/daemon_client.dart`: `eventLogAppend({required category, required type, required source, required textSummary, autonomous?, payload?, inspectable?})` — omits null optionals from the payload, throws `DaemonClientException(kind: protocol)` if reply `data` is not a map; `eventLogRecent({int limit = 6})` — reads only `data['events']` (non-list → `[]`), ignores the `text` field; `eventLogClear()` → `bool` from `data['ok']`. No local copy is kept.
- `apps/flutter/lib/features/memory/memory_screen.dart`: calls `eventLogRecent()` (default limit 6) alongside the other memory reads on load, and `eventLogClear()` from its clear action; rendering/filtering lives there, storage semantics here.

## Failure symptoms → check

1. Append reply missing `id`/`isoTime` — gateway passed empty values; `EventLogService::append` should fill them; check core, not Flutter.
2. `recent` empty after restart — in-memory by design, not a persistence bug.
3. Clear succeeds but list repopulates — another client re-appended; log is app-global, no `characterId`/`universeId` scoping.
4. `event_log.recent` `text` empty — `recent_text` on an empty vec returns `""`; check the limit actually sent.
5. `"core unavailable"` — `event_log_service()` is `None`; core not initialised in daemon state.

## Verification

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.

From `apps/flutter/`:

```bash
flutter test test/e2e_event_log_append_test.dart test/e2e_event_log_clear_test.dart
```

Expected observables (engine `flutter test`, fake `ScriptedTransport` from `apps/flutter/test/support/fakes.dart`, no socket/daemon): `eventLogAppend emits event_log.append verb and decodes the reply`, `eventLogAppend omits null optionals from the payload`, `eventLogAppend rejects a reply whose data is not a map`, and `event_log.clear roundtrip emits verb and decodes ok reply` all pass.

## Boundaries

- Durable journal entries belong to [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md); settings persist via [airi-settings](../airi-settings/SKILL.md).
- Wire/gating mechanics: [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md).
