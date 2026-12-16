---
name: airi-memory-ui-pages
description: >-
  Build/debug Flutter memory UI: MemoryScreen scope/search/stale results,
  STMM summaries, journal entries, echo chips, retrieval/event log, and
  MemorySignalsScreen dreamState patches. Storage/generation belong to
  dedicated memory skills; RPC wire belongs to airi-daemon-rpc.
---

# Memory UI Pages (Flutter consumption only)

Own presentation + daemon calls from two screens. Daemon (`crates/anima-daemon/`) owns storage, STMM rebuild, journal search, retrieval, echo persistence; Flutter never fabricates rows. No lifetime-artifact/provisioning UI exists in these screens; do not add resume/restart controls without a daemon verb. No remote sync is started here: `_remoteSyncEnabled` is read from `settingsGet('general')` and only displayed.

## Surfaces

| Screen | Path | Client surface |
| --- | --- | --- |
| Memory | `apps/flutter/lib/features/memory/memory_screen.dart` (`MemoryScreen`, `_MemoryScreenState`, `_LoadedMemory`) | `DaemonClient` injected as `widget.client` |
| Signals | `apps/flutter/lib/features/settings/memory_signals_screen.dart` (`MemorySignalsScreen`) | same client; active card via `settingsGet('cards')` -> `activeCardId`/`active_card_id`, then `cardsGet`/`cardsUpdate` |

## MemoryScreen invariants

1. `_load()` (via `LatestOperation<_LoadedMemory?>` `_loadOperation` in `apps/flutter/lib/core/async/latest_operation.dart`) fetches one bundle atomically: `vaultStatus()` (null result = `vault.status failed` error, nothing else shown as loaded), `stmmList()`, `journalSearch(characterId:, universeId:)` (empty scope text -> null, i.e. unscoped), `retrievalStatus()`, `settingsGet('general')`, `eventLogRecent()`, `echoList(character)`. Apply all fields together in `onResult`; never patch sections from separate awaits.
2. Scope changes: `_scopeChanged` invalidates both `_loadOperation` and `_searchOperation`, immediately clears `_entries`/`_chips`, debounces 300 ms, then `_load()`. Empty scope is explicit unscoped, not active-character fallback. Stale A-scope results showing under C is the regression these guards prevent.
3. Busy is derived: `_busy = _manualBusy > 0 || _loadOperation.isBusy || _searchOperation.isBusy`; manual ops use `_beginManualBusy`/`_endManualBusy`. Do not assign a single bool from one op's completion. All `setState` after awaits go through `_guardedSetState`/`guard(gen, ...)` plus `mounted` checks; dispose cancels timers, disposes operations and every controller.
4. Search: `_onSearchChanged` debounce -> `_search()` -> `_searchOperation` -> `journalSearch(query, characterId:, universeId:)`, reading the field at execution time; results replace `_entries` directly with no `_load()`. Display filtering is `_visibleEntries` (applied live on every build): `_kindFilter` plus a lowercase substring check against `_searchController` text, so kind/query edits apply instantly to already-loaded rows and to a pending search's results without another RPC. Failure surfaces `DaemonClientException.message`, leaving prior coherent results rather than another scope's rows.
5. Scope asymmetry: journal verbs (`journalSearch`, `_append`->`journalAppend`) take both character and universe scope (empty -> null); `echoList(character)` and `_createChip`->`echoUpsert` take character scope only — the universe field never filters chips. Do not pass universe to echo calls.
6. Post-operation flow is per-op, not a universal reload:
   - Reload via `_load()` after success: delete summary/entry/chip (set status, then reload; `false` = "already gone" status, not error), `_append` (sets "Journal entry $id added", clears controller, reloads), `_createChip` (status, clear, reload), `_saveSummary` (status, clear, reload; invalid day / empty content rejected before any RPC), `_rebuild`/`_rebuildToday` (reload first, then set created/updated/skipped/pruned counts from `StmmRebuildResult`), `_ensureYesterday` (reload first, then set "Created yesterday summary" vs "Yesterday summary already exists" from the single `created` bool — no counts), and inline event-log clear (`eventLogClear()` then `_load()`, no confirm dialog and no error handling — a failure is an unhandled async error, not `_error` state).
   - No reload: `_search()` sets `_entries` directly; `_retrievalSearch()` sets `_retrievalResults` + "Retrieval search complete" directly.
   - Deletes are behind confirm dialogs; `_createChip` requires scope character id + non-empty text, payload `{content, type}`; malformed `chipJson` falls back to raw text via `_chipView`.
7. Retrieval has two distinct verbs/modes, do not conflate them: `retrieval.status` returns core availability (`available: core.available()` in `crates/anima-daemon/src/gateway.rs`) and feeds only the "Retrieval available" row (`_retrievalAvailable`); search controls are not gated on it. `retrieval.search` is currently unwired in the daemon (no embeddings backend) and always replies successfully with `{"available": false, "entries": [], "results": []}` — `retrievalSearch()` in `apps/flutter/lib/daemon_client/daemon_client.dart` (`entries` then `results` fallback) returns an empty list, so `_retrievalSearch` succeeds, shows "Retrieval search complete" / "No retrieved memories", and sets no error. Only a thrown `DaemonClientException` (transport/protocol failure from `_callOk`) populates `_error`; an `available: false` reply never does.

## MemorySignalsScreen invariants

These controls edit persisted card settings only. They do not trigger dreaming, journaling, retrieval, or any generation job; the daemon may read `dreamState`, but this screen never runs it.

1. Six `extensions.airi.dreamState` fields of the active card only: `enabled`, `strictAfkGating`, `maxSessionsPerDay` (default 4), `sessionTimeoutMinutes` (60), `minConversationTurns` (4), `journalingThreshold`.
2. Every edit goes through `_patchDreamState(patch)`: re-read via `cardsGet(cardId)`, spread the fresh whole document, replace only the touched `dreamState` key, `cardsUpdate(id:, name: null, document:)`. Saving a stale cached `_card` clobbers sibling/external edits; whole-card writes without spread are bugs.
3. Numeric fields: per-field 150 ms debounce (`_numericDebounces`/`_pendingNumericSaves` keyed by field, so two fields do not cancel each other); parse captured at schedule time; empty/unparsable/`0` -> fallback, then clamp to field min/max. `dispose()` sets `_disposing`, flushes pending saves while controllers are readable, then cancels timers.
4. Save vs refresh are distinct: commit locally + "Dream state updated." after `cardsUpdate` succeeds; `_refreshSaved` failure is only `_syncWarning` ("Saved, but could not refresh..."), never `_error`. Save failure shows sanitized `userSafeConnectionError(e, context: 'dream-state.save')` with no sync warning. Generation counter drops stale `_load` results.

## Failure symptoms -> cause

- Entries/chips from previous character visible after scope edit: missing invalidation/clear in `_scopeChanged`.
- Spinner stuck after one op ends while another runs: single-bool busy instead of derived `_busy`.
- Dream-state edit wipes sibling card keys: patch built from cached `_card` instead of fresh `cardsGet` spread.
- Multi-digit numeric entry saves intermediate values: debounce missing/not per-field.
- "Saved" values revert visually on refresh failure: refresh error written to `_error` instead of `_syncWarning`.

## Verify

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchors: `apps/flutter/test/tdd/w288_memory_screen_tdd_test.dart`, `apps/flutter/test/tdd/w277_memory_signals_screen_tdd_test.dart`.

```bash
cd apps/flutter && flutter test test/memory_screen_test.dart test/memory_signals_screen_test.dart test/memory_ui_test.dart
```

Expect: scope-change/stale-search tests keep chips+entries coherent (`changing scope during journal search keeps chips and entries together`, `repeated scope changes discard stale A search for latest C`); `stmm rebuild today`/`stmm ensure yesterday` invoke client and show status; echo create/delete round-trip; dreamState toggle/numeric patches preserve siblings, clamp out-of-range, survive nested edits, distinguish failed save from failed post-save refresh; journal search/kind-filter/delete/summary-upsert paths in `memory_ui_test.dart`.

Wire types and verb contracts: [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md). Settings catalog hosting: [airi-settings](../airi-settings/SKILL.md). Prompt consumption of memory: [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md).
