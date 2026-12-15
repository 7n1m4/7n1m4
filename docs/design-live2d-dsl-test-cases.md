# Live2D DSL Test Cases — Architecture

> **wave58 rewrite pointer (superseded w7387):** former live home `crates/anima-core/src/live2d_dsl/tests_harness.rs` RETIRED w7387; validate with `cargo test --workspace --locked`.

Architecture-level pointer. This document covered the technical hand-off for verifying the
Live2D DSL: downloading/packaging stateful Steam Workshop models (`.lpk`), the per-model DSL
feature matrix, and the interpreter/state-machine verification checklist.

Former source of truth was the Rust port at `crates/anima-core/src/live2d_dsl/tests_harness.rs` (RETIRED w7387).
(mirrors of the deleted TS harness/Vitest suites, `bdbf489a`) and the in-module tests under
`crates/anima-core/src/live2d_dsl/` (former Rust port, RETIRED w7387).

Historical status: single-MOC parsing, intimacy mapping and conditional branching are
implemented and tested; `change_cos` verification waits on the ingestion fix.

## Relevant Skills

- [[airi-live2d-dsl-interpreter]]
