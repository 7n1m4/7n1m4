---
name: anima-data-persistence
description: >-
  Trace profile-owned SQLite writes from Rune actions through RuntimeHandle to anima-store, and manual JSONL and stored-ZIP transfers from Rune Data Management through anima-runtime. Diagnose schema rejection, stale settings, session and memory scope, transactions, rollback safety, inspection, confirmation, secret exclusion, existing-row restore, native document limits and local chat-media extraction.
---


# Local durability and profile ownership

`apps/anima/src/data.rs` owns transient selection and confirmation, not a database.
Follow `apply_import` into `crates/anima-runtime/src/transfer.rs`: `RuntimeHandle`
uses `read` or `write` against the profile's existing services, then publishes
invalidations after successful changes. Core owns import semantics;
`crates/anima-store/src/lib.rs` owns SQLite and the shared stored rows. Keep
blocking work off Rune, never hold the connection across `.await`, and never
start another backend, RPC route or profile writer. Follow [AGENTS.md](../../../AGENTS.md).

## Diagnose in order

1. **Wrong or busy profile:** the host passes `ProfilePaths { data, support, cache }`
   to `Runtime::open`; windows share handles. Desktop preview requires an explicit
   absolute, disposable `--profile` root. The database is `data/airi.sqlite`.
   Respect exclusive `data/anima.lock` and the legacy Linux ownership guard;
   never unlink a lock, open a second writable profile, scan production paths or
   substitute a temporary database on failure. Shutdown drains accepted writes
   before releasing ownership. Mobile durability must not depend on exit.
2. **Open fails:** `Database::open` uses `SQLITE_OPEN_NOFOLLOW`, a five-second
   busy timeout and `PRAGMA user_version`. A negative, future or unreadable
   version must fail **before** WAL or migrations. Valid opens enable WAL and
   foreign keys; `migrate` advances old schemas in a transaction. Consult
   `SCHEMA_VERSION` (15 here, composite provider identity `id, instance_id`).
   Extend migrations for a real storage change, not just a UI rewrite; do not
   edit a shipped migration or reseed on corruption.
3. **Lost or stale edit:** `Database` clones share a mutex-protected connection.
   Compose related changes in one `with_connection` transaction; don't reacquire
   it through another repo while locked. `SettingsRepo::get_with_updated_at` and
   `set_if_unchanged` protect a read-modify-write. Plain `set` rejects older
   timestamps but equal timestamps can overwrite. A failed write isn't a save.
   Check [the data catalog](../../../docs/data-catalog.md) before changing keys.
4. **Missing or leaking memory:** `JournalRepo::search_scoped` uses exact matches
   for supplied filters. `SummaryRepo::list_recent_scoped` also admits NULL global
   rows. Both filter before limiting. `retag_universe` operates on the caller's
   connection; include it in the metadata transaction, preserve journal content
   and timestamps and leave NULL and unrelated universes alone.

## Recovery is not transfer

`crates/anima-runtime/src/profile.rs` validates paths and ownership, checks the
source schema and snapshots SQLite plus `acp.json`, `composer_drafts.json` and
`scenes.json` before migration. Check WAL recovery and missing-file records on
disposable clones against the [adoption requirements](../../../AGENTS.md#14-profile-ownership-and-upgrade-safety).
Distinguish interrupted first use from a lost database. A recorded absence
before creation can permit retry. Once the rollback directory contains a
published image of an existing database, losing both the database and its
pointer is not permission to create an empty profile. See `first_use` cases in
[`tests/profile.rs`](../../../crates/anima-runtime/tests/profile.rs).
A private recovery image can contain credentials; it must
never be offered as a [manual vault export](../anima-data-persistence/SKILL.md).
A successful ZIP import does not establish upgrade safety or migration from a
previously paired device. Flutter and the daemon are comparison sources only.

Focused coordinator checks from the root:

```sh
cargo test --locked -p anima-store --test schema_open --test journal_scoping
cargo test --locked -p anima-runtime --test profile adoption_backup_recovers_wal_and_support_files_into_an_empty_scratch_profile -- --exact
cargo test --locked -p anima-runtime --test transfer session_bytes_ids_metadata_and_durability_are_preserved -- --exact
```

Look for unchanged rejected files, preserved migrated rows, scope isolation and
exact conversation contents after shutdown and reopen.

## Merged from anima-vault-backup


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
- `VAULT_MAX_BYTES` is 780,288 bytes inclusive. `anima-vault` v1 is an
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
replaces inline payloads with `anima-asset://` links and records `scrub_runs`.
Explain before confirmation: chat cannot resolve those local links, later ZIPs
and JSONL omit the extracted files, and importing a backup won't overwrite
existing rows. Show the actual local ZIP location if the backup succeeded,
including when a later rewrite failed. Escape control characters and wrap long
paths. Never show a previous location for a failed, skipped or cancelled backup.
Do not promise atomic media rollback. Private upgrade recovery
is a separate [profile operation](../anima-data-persistence/SKILL.md).

Focused coordinator checks from root:

```sh
cargo test --locked -p anima-app --features ui-test --test data
cargo test --locked -p anima-runtime --test transfer --test transfer-legacy --test transfer-legacy-b
```

Inspect actual restored content, cancellation, failed writes and secret exclusion.
Native picker grants and live platform behavior still need manual observation.
