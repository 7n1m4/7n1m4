---
name: airi-memory-echo-chips
description: >-
  Implement/debug Echo Chips: daemon echo.upsert/echo.list/echo.delete CRUD,
  opaque chip_json, character/universe-scoped storage, manual Flutter create/
  delete, and opt-in grounding consumption. Automatic synthesis unconfirmed;
  pillar map uses airi-memory-systems.
---

# Memory — Echo Chips

Short fragments stored by the Rust daemon, shown in Flutter, and (only when
the active card opts in) fed into chat grounding. Daemon owns storage; Flutter
is display + manual entry only.

## Boundaries

- **Store:** `crates/anima-store/src/lib.rs` — `EchoChipRepo`, `StoredEchoChip`
  over SQLite `echo_chips` (`id`, `character_id`, `chip_json`, `created_at`,
  nullable `universe_id`).
- **Gateway:** `crates/anima-daemon/src/gateway.rs` registers `echo.upsert`,
  `echo.list`, `echo.delete`, calling `EchoChipRepo` directly so
  `universe_id`/`created_at` survive.
- **Core facade:** `crates/anima-core/src/memory/echo.rs` — `EchoService` /
  `EchoChip` (`list`/`upsert`/`delete`); used by grounding, not `echo.*`.
- **Consumption:** `crates/anima-core/src/chat.rs` → `score_recent_topics` in
  `crates/anima-core/src/recent_topics.rs`.
- **UI:** `apps/flutter/lib/features/memory/memory_screen.dart`
  (`MemoryScreen`, `_createChip`, `_deleteChip`, `_chipView`) via
  `apps/flutter/lib/daemon_client/daemon_client.dart` (`EchoChipInfo`,
  `echoUpsert`/`echoList`/`echoDelete`).
- Peers: [airi-memory-systems](../airi-memory-systems/SKILL.md),
  [airi-prompt-builder-engine](../airi-prompt-builder-engine/SKILL.md).

## Invariants

- `chip_json` is opaque end-to-end (stored verbatim, `EchoChipInfo` unparsed);
  only display/grounding decode it. Manual payload: `{"content","type"}`
  with type `mood`|`flavor`|`journal_candidate`.
- `echo.upsert`/`echo.delete` require non-empty `id` (`missing id` error);
  upsert also requires `character_id` (`missing character_id`); both gated.
- `created_at: 0` = stamp now (`insert_chip`); absent/empty `universe_id` = global.
- `echo.list` accepts optional `universe_id`/`universeId`;
  `list_by_character_scoped` admits matching + NULL rows, all rows when no
  scope, ordered `created_at desc`. Flutter `echoList(characterId)` sends
  **character only** (no universe) — UI listing is broader than grounding.
- Grounding requires opt-in: chips feed topics only inside
  `grounding_topics_enabled()` in `chat.rs` (card extension
  `grounding_topics_enabled` / `extensions.airi.groundingTopicsEnabled`,
  default `false`). No opt-in = chips never reach the prompt.
- Inside the gate: no-universe scope admits only global chips; a scope admits
  global or matching. Phrases come from parsed `content`, else raw payload;
  blanks dropped; any store error degrades to no chips (never fails prompt).
- Flutter: `_echoChipRow` skips malformed rows; `_chipView` falls back to raw
  `chip_json` typed `flavor`; manual ids are `flutter-chip-<microseconds>`.

## Synthesis status

Automatic synthesis is **unconfirmed** in the current tree: no evidence-window
collector or chip generator found in `crates/anima-core/src/memory/`, the
daemon, or Flutter. The evidenced producer is manual creation only
(`MemoryScreen._createChip`). Treat any automatic pipeline as new work.

## Symptoms

- Chips exist but absent from prompt: card has not opted in
  (`grounding_topics_enabled` false/absent), or `character_id`/`universe_id`
  scope mismatch (see above).
- Empty Flutter list: scope field differs from stored `character_id`, or rows
  were skipped as malformed by `_echoChipRow`.

## Verification (unexecuted)

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchor: `apps/flutter/test/tdd/w288_memory_screen_tdd_test.dart` (chip paths in `memory_screen_test.dart`).

- `cargo test -p anima-core --locked memory::echo` (cwd: repo root) —
  `upsert_list_delete` passes.
- `cargo test -p anima-core --locked build_system_prompt_feeds_echo_chips_into_recent_topics`;
  `..._echo_chips_scoped_to_session_universe` (`crates/anima-core/src/chat.rs`).
- `flutter test test/memory_screen_test.dart` (cwd: `apps/flutter/`) —
  `echo chips list, manual create and delete round-trip` shows `Echo chip added`.
