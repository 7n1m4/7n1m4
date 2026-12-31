---
name: airi-memory-chat-sessions
description: >-
  Trace Rune conversation selection, saved-message search, creation, forks, deletion, titles, scope
  changes and manual JSONL transfer through Rust RuntimeHandle. Diagnose
  stale history, cursor misuse, orphaned selection and cross-session data loss.
---

# Profile-local conversations

`apps/anima/src/library.rs::session_form` owns management actions. `apps/anima/src/chat/mod.rs` owns in-chat actions; `apps/anima/src/shell.rs::open_session` joins selection to chat. Follow [AGENTS.md](../../../AGENTS.md). Use the typed methods in `crates/anima-runtime/src/sessions.rs` and the store's `StoredSession` / `StoredMessage` directly. Never put repository handles in views.

## Follow a user action

- **List or open.** `sessions_page` orders by descending update time and rowid. `history_page` returns a chronological suffix, breaking timestamp ties by insertion rowid. `PageSize` defaults to 50 and allows 1–200. Cursors belong to the runtime, and history cursors also to one session. Do not turn them into offsets or share them across profiles.
- **Search saved messages.** Trace `apps/anima/src/library/search.rs` to `crates/anima-runtime/src/sessions/search.rs::search_session_messages`. Keep the title/ID filter separate. Stage fallback can choose a speaker, not assign history: require explicit `characterId` membership. Match literal user text and assistant text without hidden markers. Treat a truncated scan, even with zero hits, as incomplete. Discard stale reads and held presses after query, recipient or history changes.
- **Make active.** `activate_session(Some(id))` checks existence before updating just `settings/chat.activeSessionId`. `active_session` treats orphan and blank IDs as absent; explicit recovery via `activate_session(None)` prefers a valid saved choice, then the busiest session, then update time and insertion order. An ordinary read must not choose a replacement. Opening a conversation and remembering it are distinct operations. An imported blank ID must not alias New chat. Do not trim or normalize a nonblank ID when addressing it.
- **New chat.** Start with the current chat recipient, which can differ from the stage character. Without a recipient, open Cards without creating a session or changing the selection or draft. Keep Create conversation available independently.
- **Create or fork.** `create_session_with_metadata` validates the metadata object and scope keys. `fork_session` copies title, metadata and ordered rows atomically with new identities. `ForkPoint::Prefix(0)` copies no rows; `ThroughMessage(id)` includes the chosen source message, even with tied timestamps or a paged view. The library opens the fork's editor; the chat action opens the new conversation. Never copy a source draft into the fork.
- **Rename in chat.** Trace Classic and Contacts through `chat/session_row.rs`. Bind Save to the exact row and revision from `sessions_with_revision` via `session_title_target`. `rename_session_if_unchanged` rejects a replaced conversation, changed recipient or competing title. Keep the active conversation and its draft intact.
- **Other title changes.** Library uses `rename_session`. Manual `auto_title_session` uses the first user message, then assistant fallback, up to 40 Unicode scalar values. After the first reply, Core uses `update_title_if_unchanged` to apply a provider-generated title only if the stored title still matches the placeholder read before the request.
- **Retag.** `set_session_character` and `set_session_universe` preserve unrelated metadata and history. Reject malformed metadata or blank/overlong scope IDs. Changing a previous universe retags its associated artifacts transactionally; surface this consequence before saving. Do not retag unscoped data by accident.
- **Delete.** Confirm the destructive action. `delete_session` cancels active work and reports `Busy` until terminal. A successful delete cascades to messages and forgets the live reply. `false` means already absent, not newly deleted; remove stale UI rows without claiming a deletion. Failure must leave the source intact.

## Manual transfer and recovery

In Conversations, `library.rs::pick_session_import` calls `data::prepare_import`. `SessionImport::Review` shows the size and warns about replacing history. Cancel or Back discards the selection. Only `confirm_import` passes the reviewed bytes to `data::apply_import` for JSONL parsing and import; never reopen the path.

`crates/anima-runtime/src/transfer.rs` exposes `export_session`, `save_session` and `import_session`. `crates/anima-core/src/sessions.rs` bounds exports at 8 MiB, never a prefix. `import_jsonl` applies a new/newer revision atomically; identical, older and divergent equal revisions report `Duplicate`, `Older` and `Conflict`. Only `Applied` indicates replacement. Do not log the document or add automatic sync.

For a lost draft inspect [composer ownership](../airi-desktop-chatbox/references/composer.md); for an unfinished turn inspect [cancellation](../airi-interaction-pipelines/references/cancellation.md). `apps/flutter/lib/features/sessions/sessions_screen.dart` is a comparison for visible states, not a routing dependency.

## Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test sessions forks_preserve_exact_message_prefixes_metadata_and_source_identity
cargo test --locked -p anima-runtime --test sessions activation_heals_missing_choices_without_clobbering_settings_or_valid_selection
cargo test --locked -p anima-runtime --test sessions failed_universe_retag_rolls_back_session_and_all_artifact_changes
cargo test --locked -p anima-app --features ui-test --test chat chat_forks_open_the_selected_prefix_or_whole_conversation_and_keep_the_source_draft
cargo test --locked -p anima-app --features ui-test --test library saved_message_search_
cargo test --locked -p anima-runtime --test sessions session_message_search_
```
