---
name: airi-vault-backup
description: >-
  Trace manual JSONL and stored-ZIP transfers from Rune Data Management through
  anima-runtime. Diagnose inspection, confirmation, secret exclusion, existing-row
  restore, native document limits and local chat-media extraction.
---

# Manual transfers in one profile

Start at `apps/anima/src/data.rs` → `crates/anima-runtime/src/transfer.rs` →
`crates/anima-core/src/sessions.rs` or `crates/anima-core/src/vault.rs`.
Follow [AGENTS.md](../../../AGENTS.md). The old Flutter Data screen is an
interaction reference only. Use direct typed calls and document bytes, not a
base64 relay, remote sync, automatic discovery or a second profile writer.

## Trace the user's decision

1. `Data::begin_import` tracks the operation. `read_document` reads a Rune
   `FileHandle` off the UI thread. Reject a wrong extension, empty input,
   overstated or stale length and oversize data. Unknown length is supported:
   stop at the limit plus one byte. Do not assume a filesystem path.
2. `prepare_import` checks UTF-8 for JSONL or calls `inspect_vault` for ZIP.
   Review counts, never raw companion names, credentials or contents. Cancellation
   discards the pending bytes; a late read cannot replace another selection.
   `confirm_import` consumes the review once. `apply_vault` also binds the
   inspection to its destination profile; it must not reopen a changed file.
3. JSONL uses `JSONL_MAX_BYTES` (`sessions::EXPORT_MAX_BYTES`, 8 MiB serialized).
   `import_jsonl` reports applied, duplicate, older or conflict with the actual
   revision. A newer snapshot replaces that conversation; the other outcomes
   keep the local one. Never turn a conflict into success or a fresh reload.
4. `save_export` collects after destination selection. Desktop `save_session`
   and `save_vault` protect live profile roots and atomically replace the chosen
   file. Pathless handles require a complete write and flush; failure may leave
   an incomplete document. A cancelled picker or failed write isn't a backup.
   Local preflight reports Session and Archive picker cancellation distinctly,
   while explicit Cancel ends an active read separately. Reject zero or partial
   input and enforce the byte limit before inspection or confirmation; valid
   JSONL structure is parsed at confirmation, and a refused save never becomes
   a successful backup.
   In the conversation library keep the chosen session ID, not its title or
   the active session. Sanitize the suggested filename, not that ID. Distinguish
   a valid header with no messages from an invalid record; the latter must
   not open a writer or damage an existing destination.

A Rune picker belongs to the window runtime, not the Data page. A positive
answer may already be queued when the user leaves. Invalidate unconfirmed
operations on navigation and coordinated shutdown, not just when the window
loses visibility to a system dialog. Keep confirmed writes alive until they
finish. Test returning to Data after a late answer separately from cancelling
an already visible review.

## ZIP is not a whole-profile restore

- `ArchiveSelection` offers Characters, Chat sessions and Memory in that order.
  Reject empty or unknown selections. `vault_status` excludes provider totals;
  chat counts and `VaultStatus.rows` are distinct. An unavailable overview is
  not zero storage and must not erase the session list.
- `VAULT_MAX_BYTES` is 780,288 bytes inclusive. `airi-vault` v1 is an
  **unencrypted**, stored ZIP. Validate flags, declared domains, provider counts
  and actual member names, not just `includes_secrets`. A positive provider
  count alone blocks the import before a confirmation token can be issued.
  An omitted or zero count cannot authorize `providers/`, private rollback
  images or arbitrary files. Non-secret settings can accompany a selection;
  core sanitizes nested config and MCP arguments on export and restore. User
  messages and card text remain private content even without provider keys.
- `commit_archive` uses one transaction and `INSERT OR IGNORE`: existing rows
  win. Report inserted and skipped chats/messages separately. Memory includes
  summaries, journals, embeddings and echo chips. SQLite character rows can be
  applied while raw `characters/cards/` files remain `not_applied`. Never imply
  a raw-file restore or use an archive to overwrite the current database.

## Extracting inline images

`RuntimeHandle::scrub_media` requires `ScrubDecision::Backup`, `WithoutBackup`
or `Cancel`. Backup collects chats and memory with sanitized settings into
`data/scrub-backups/` **before** rewriting; failure must not silently switch to
no backup. Core `scrub_session_media_after_backup` writes `data/scrubbed/` files,
replaces inline payloads with `airi-asset://` links and records `scrub_runs`.
Explain before confirmation: chat cannot resolve those local links, later ZIPs
and JSONL omit the extracted files, and importing a backup won't overwrite
existing rows. Show the actual local ZIP location if the backup succeeded,
including when a later rewrite failed. Escape control characters and wrap long
paths. Never show a previous location for a failed, skipped or cancelled backup.
Do not promise atomic media rollback. Private upgrade recovery
is a separate [profile operation](../airi-data-persistence/SKILL.md).

Focused coordinator checks from root:

```sh
cargo test --locked -p anima-app --features ui-test --test data
cargo test --locked -p anima-runtime --test transfer --test transfer-legacy --test transfer-legacy-b
```

Inspect actual restored content, cancellation, failed writes and secret exclusion.
Native picker grants and live platform behavior still need manual observation.
