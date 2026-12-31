---
name: airi-memory-echo-chips
description: >-
  Trace and maintain manually authored echo chips in the native Rune memory page
  and typed anima-runtime services, including character/universe scope, opaque
  payloads, explicit deletion, and the current lack of automatic synthesis.
---

# Echo chips in the native app

Echo chips are durable, user-authored fragments. The active implementation is a
single Rust process: Rune owns the page state and `anima-runtime` owns the
SQLite operation. There is no `echo.*` transport or client/server boundary.
Follow [AGENTS.md](../../../AGENTS.md) for the native app protocol and scope
rules.

## Source map

- `crates/anima-runtime/src/memory.rs`: `MemoryScope`, `echo_chips`,
  `upsert_echo_chip`, and `delete_echo_chip`. These methods use
  `EchoChipRepo`, validate ownership in the same transaction as an upsert, and
  publish `AppEvent::MemoryChanged` after a successful write.
- `apps/anima/src/memory.rs`: `save_chip`, `chips_view`, `ask_delete`,
  `confirm` for `Confirmation::Delete`, and `memory_row`. `Memory::load` reads chips as part of a
  scope snapshot; the page decodes only the display `content` and `type` keys.
- `apps/anima/tests/memory.rs`: `echo_create_and_confirmed_delete_keep_other_chips_and_universes_intact`
  and `confirmed_deletion_of_the_only_entry_and_chip_restores_their_empty_states`.
- `crates/anima-runtime/tests/memory.rs`: `echo_chips_preserve_opaque_payload_and_scope_and_delete_durably`.
  `memory-legacy.rs`, `memory-legacy-b.rs`, and `memory-legacy-c.rs` contain
  additional scoped and deletion cases.

`crates/anima-core/src/chat.rs` reads chips through `EchoService` when recent
topics are enabled. Unlike the character-wide editor, an unscoped universe in
a chat turn admits only global chips. The ranking input uses the `content`
string when present, otherwise the original payload. Do not add IPC wrappers.

## Behavior and invariants

- A chip requires a non-empty character owner. `MemoryScope::default()` cannot
  list, insert, or delete chips.
- A chip's `chip_json` is stored verbatim. The Rune form creates a compact
  `{content, type}` document, while `chips_view` falls back to raw text for
  malformed or non-string payload fields. Do not normalize vendor fields or
  silently discard opaque data.
- Listing a character with a universe admits that universe and legacy rows with
  a NULL universe. Listing with no universe admits all universes for that
  character. A different character never appears.
- Upsert and delete use an exact `(character_id, universe_id)` owner. Reusing an
  ID from another owner returns `ForeignScope`; deleting it is a harmless false
  miss. `created_at == 0` is stamped by the store, while a positive timestamp
  is retained.
- The page has no automatic producer. `save_chip` is the only native producer
  in this lane and requires non-blank text. Prompt or intrusion consumption is
  not implemented by the Rune memory page.

## Trace a user action

1. `chips_view` renders rows from the current `Snapshot` and creates a delete
   confirmation through `ask_delete`.
2. `save_chip` builds a `StoredEchoChip` from the snapshot scope and calls
   `RuntimeHandle::upsert_echo_chip` through `mutation`.
3. `confirm` checks the confirmation generation. For `Confirmation::Delete`,
   it calls `RuntimeHandle::delete_echo_chip` for `RowKind::Chip` only if the
   source and scope revision still match.
4. Successful mutations refresh the complete snapshot; a false delete reports
   that the record was already removed. Failed writes keep the draft and expose
   the page's user-safe error text.

## Failure checks

- Chips missing after a scope change: inspect `Source::current`, `load`, and
  the exact `MemoryScope`; the page deliberately clears the outgoing snapshot.
- A chip from another universe appears: inspect `EchoChipRepo` visibility and
  the scope passed by `save_chip`; do not filter rows by parsing payload text.
- An opaque payload changed: inspect `StoredEchoChip::chip_json` and the
  upsert transaction before changing the view decoder.
- A chip is reported as unavailable: distinguish `CharacterRequired` from an
  empty list and from a runtime failure; these are different user states.

## Focused checks for the coordinator

Do not run checks in this lane. For a UI change, use
`cargo test --locked -p anima-app --features ui-test --test memory`; for a
runtime change, use `cargo test --locked -p anima-runtime --test memory` and the
specific test names above.

## Related native guides

- [airi-memory-systems](../airi-memory-systems/SKILL.md) for the cross-pillar
  scope and snapshot map.
- [airi-memory-ui-pages](../airi-memory-ui-pages/SKILL.md) for Rune actions and
  stale-result handling.
- [airi-memory-text-journal](../airi-memory-text-journal/SKILL.md) for the
  separate append-only journal.
