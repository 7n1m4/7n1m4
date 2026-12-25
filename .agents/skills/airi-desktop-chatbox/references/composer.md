# Compose without losing an edit

Start in `apps/anima/src/chat/mod.rs` (`SavedDraft`, `composer`, `composer_key`, `suggest`, `send`). The text editor, selection, recall, picked images and transient errors belong to the view. Only draft **text** is saved by `crates/anima-runtime/src/drafts.rs`. See [AGENTS.md](../../../../AGENTS.md).

## Draft lifecycle

1. `SavedDraft::observe` compares `TextEdit.text` with the last observed value. `poll` queues a session-keyed update; `queue_save` coalesces pending writes to that key without discarding other sessions. `switch_session` parks the outgoing editor and files before selecting the next draft. The empty key is the pre-session draft.
2. `refresh` restores a pristine editor only. Session generation, request and edit version protect a newer selection or text from a delayed read. Check the actual text too: an edit may precede the next poll.
3. `RuntimeHandle::set_draft` updates shared state; empty text removes one entry. The version-1 `composer_drafts.json` in profile support is atomically written after 200 ms of quiet. A queued update is not a disk commit. `flush_drafts` supplies the durability boundary; `unsaved`, `pending_saves` and `retry_saves` must preserve the latest pending text on failure. Never replace a malformed or future file with defaults.
4. `Submission` pins session, serial, version, text and files. On admission `SavedDraft::accept` clears only unchanged text and submitted files, even when that editor is parked. Refusal keeps it retryable. Trigger-only reply retry must not consume the new draft. Do not confuse an accepted user turn with successful inference.

## Gestures and suggestions

- `crates/anima-runtime/src/composer.rs::EnterPolicy` gives Suggest precedence, supports Ctrl/Meta and a 350 ms inclusive double press, leaves Shift for newline and excludes repeat/IME. An ordinary submit binding means Stop during generation. Reset gesture windows across sends and switches.
- Up/Down use `Recall` at multiline boundaries with no selection. Keep at most 50 accepted sends, deduplicating consecutive identical entries only. Walking past newest clears the editor; Down before recall leaves it untouched.
- `suggest_replies` builds a bounded structured completion from the last six user/assistant rows, not a new chat turn. `parse_producer_response` prefers a structured object and keeps at most two usable choices by default. Choices fill the editor, never send. Retry uses the **original** guidance; clear only nonblank, still-identical guidance at the same edit version. Dismiss, send or switch invalidates late results.
- `pick_images` must reject an invalid batch without losing the existing selection; never redirect a picker completion to another session. See [binary safety](../../airi-binary-safety/SKILL.md). `dictated` edits only a draft; it never submits.

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat suggestion_retry_reuses_guidance_without_erasing_a_replacement_draft
cargo test --locked -p anima-app --features ui-test --test chat switching_sessions_during_a_pending_save_preserves_both_drafts
cargo test --locked -p anima-runtime --test drafts
cargo test --locked -p anima-runtime --test composer
```
