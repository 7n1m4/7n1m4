---
name: airi-data-persistence
description: >-
  Trace profile-owned SQLite writes from Rune actions through RuntimeHandle to
  anima-store. Diagnose schema rejection, stale settings, session and memory
  scope, transactions and rollback safety. For manual ZIPs use airi-vault-backup.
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
disposable clones against the [adoption requirements](../../../ARCHITECTURE.md).
Distinguish interrupted first use from a lost database. A recorded absence
before creation can permit retry. Once the rollback directory contains a
published image of an existing database, losing both the database and its
pointer is not permission to create an empty profile. See `first_use` cases in
[`tests/profile.rs`](../../../crates/anima-runtime/tests/profile.rs).
A private recovery image can contain credentials; it must
never be offered as a [manual vault export](../airi-vault-backup/SKILL.md).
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
