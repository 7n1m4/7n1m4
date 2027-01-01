---
name: anima-card-manager-hub
description: >-
  Debug the Rune character library, keyset pagination, selection, file and
  pasted imports, saved JSON export, local flags and confirmed deletion.
  Trace library.rs actions into the profile-owned Rust card service.
---

# Character library

`apps/anima/src/library.rs` owns `Screen::Cards` controls, selection and
unsaved edits. `crates/anima-runtime/src/cards.rs` owns typed operations on
`StoredCard` and `CardMetadata`. Use the shared runtime handle, not an extra
store or a client transport. Follow [AGENTS.md](../../../AGENTS.md).

## Match the symptom to the action

- **Missing or repeated rows:** `refresh` requests `cards_page(PAGE, None)`;
  `load_more` passes `CardPage::next` unchanged. `scan_cards` sorts by descending
  `(updated_at, rowid)` and looks one row ahead. Never substitute a count for a
  `CardCursor`. The search filters **loaded** names and IDs, not unseen pages.
  Keep old rows on a read error and ignore replies from an old `list_revision`.
- **Wrong character after switching:** `edit_card` reads the record and flags
  for one stable ID. `reset_editor`, `begin` and `finish` use `request` to
  fence old detail, picker and mutation callbacks. A completed import can add a
  row without taking over the next editor. List refresh must not discard edits.
- **Like or Bookmark changed the other flag:** `set_metadata` calls
  `set_card_flag` with only the requested choice. Apply both returned values
  to the matching editor. Neither flag writes the card document. `card-chat`
  starts a conversation; `card-activate` separately saves
  `CardsSettings.active_card_id` after checking the record.
- **Detached Chat changed a flag but the editor looks unchanged:** check
  `AppEvent::CardFlagsChanged` from either flag setter. The event carries no
  values. Coalesce it with `CardsChanged` for a metadata read; also refresh
  on resync and re-entry. Refresh the flags,
  not the draft. An invalidation during open or write still needs a fresh read;
  a late read, held press or document Save must not restore an older value.
  Change Bookmark in the detached conversation with an unsaved description
  open in Cards. The checkbox should update without navigating or reloading.
- **Deletion:** require `library-delete-confirm` for the captured ID. Runtime
  `delete_card` removes the record and flags together; `false` means already
  gone. Clearing the matching stage selection is a separate settings write;
  report its failure distinctly. Cancelling keeps the editor and conversations.

## Import and export boundaries

`pick_card_import` uses a Rune file handle. `read_card` caps card files at
8 MiB and rejects empty, oversized and inconsistent reads. Pass original PNG
bytes to `CardImport::Png`; UTF-8 JSON files and `card-import-json` use
`CardImport::from_json_input` for a bare object or a `card` envelope. A valid
flat card may itself have a vendor `card` object;
keep the root in that case. Do not add an internal base64 envelope. `import_card`
creates a new ID; show `CardImportOutcome::Renamed` if a collision changed the
name.

A file import adds the new row and opens it only if no editor is open. Keep
an open editor even when clean or blank: Save still belongs to that editor.
Explicit `card-import-json` in the editor instead opens the newly imported card.
Neither completion may take over a newer selection.

`pick_export` prepares the selected card’s saved JSON **before** the
save picker opens. On failure, keep the unsaved draft and skip the picker.
Use `CardExport::save` for a path or `CardExport::into_bytes` for a handle.
The snapshot never includes unsaved edits or library flags.

See [editor](../anima-card-schema-editor/SKILL.md),
[schema](../anima-card-schema-editor/SKILL.md) and
[outfits](../anima-modular-outfits-system/SKILL.md). Compare the old
`apps/flutter/lib/features/cards/cards_screen.dart` for user intent only.

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test library
cargo test --locked -p anima-runtime --test cards
```

In `library`, use `library_flag_updates_preserve_a_newer_sibling_and_reconcile_both_controls`,
`successful_file_import_preserves_the_open_character_draft` and
`file_import_keeps_clean_and_blank_editors_until_explicit_json_import`.

Include a late file read after changing selection and a tied-timestamp page
boundary with an intervening insert. Verify actual record IDs and persisted
flags rather than button presence.
