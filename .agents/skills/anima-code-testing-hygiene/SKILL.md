---
name: anima-code-testing-hygiene
description: >-
  Design useful Rust regressions for Rune production views, typed runtime operations
  and local stores. Audit legacy behavior, isolate profile and device access, and
  distinguish a named passing assertion from coverage or manual Wayland evidence.
---

# Test a consequence in the local app

Start with the user action in `apps/anima`, the `RuntimeHandle` operation in
`crates/anima-runtime`, and its durable or visible outcome. Follow the ownership
and verification protocol in [AGENTS.md](../../../AGENTS.md). Hand the coordinator
the exact target, input, expected failure and observable success. Report only
results actually observed.

## Choose the narrowest real boundary

- **View or document flow:** `apps/anima/tests/data.rs` exercises `Data`,
  `prepare_import`, `apply_import` and `save_export` from `apps/anima/src/data.rs`.
  Use `ui-test` for production Rune view tests. Keep real parsing, confirmation and
  runtime state. Substitute only the external seam, e.g. a `FileHandleProvider`
  whose read fails after a prefix. Assert safe feedback, no pending confirmation
  and unchanged history, not that a fake returned its own bytes.
- **Authority and durability:** `crates/anima-runtime/tests/transfer.rs` opens
  `Runtime::open(ProfilePaths::preview(...))` in a new `tempfile::tempdir()` per
  profile. Seed before opening, drop setup handles, keep the directory alive
  through `shutdown().await`, and reopen when persistence is the claim. Compare
  actual exported records, identities and values, not just successful calls or
  row counts. Induce a late failure to prove rollback of earlier writes.
- **SQLite behavior:** `crates/anima-store/tests/schema_open.rs` uses disposable
  files and checks unchanged bytes, journal mode and existing data on rejection.
  Use a private `#[cfg(test)]` module for private invariants only. Do not expose
  internals or add a parallel implementation just for an assertion.

Keep IDs, revisions and ordering deterministic. Use explicit completion or
cancellation, not sleeps. Exercise stale results against a *different* operation.
Use synthetic secret markers; check absence in persisted transfers, errors and
projections without printing private payloads. No user profiles, ambient provider
keys, downloads, hardware or live app automation. End-to-end observation is manual
on the operator's own Wayland compositor.

## Decide what to retain

Read the old input **and what the assertion can actually detect**. Rewrite for the
local boundary: a picker cancellation must leave data intact; a transport-frame
shape proves neither cancellation nor import. Do not copy old suites, count tests
as parity, skip a failing case or add coverage-only assertions. Preserve each
meaningful edge case when merging duplicates. Separate transport/toolkit retirement
from missing product behavior. For `docs/rune-test-parity.jsonl`, give the record
owner the exact Cargo package, binary (`test:data`, for example), qualified test
name and distinct coverage of each input. A review is not a passing mapping.

Focused coordinator examples, from the repository root:

```sh
cargo test --locked -p anima-app --features ui-test --test data cancellation_discards_partial_reads_and_late_inspections_cannot_replace_new_review -- --exact
cargo test --locked -p anima-runtime --test transfer sql_failure_after_valid_domains_rolls_back_the_entire_vault -- --exact
```

Require the named case to run, fail for the intended reason before the fix when
reproducing a bug, and pass after it. Zero selected tests, ignored cases and a
compile-only result are not proof. See [verification](../anima-codebase-verification/SKILL.md)
for the migration gates.
