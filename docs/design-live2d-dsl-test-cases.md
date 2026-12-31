# Live2D DSL Test Cases — Architecture

> **Historical cases:** The DSL test harness retired in w7387. The rendering checks below cover the native stage, not the deleted interpreter.

Architecture-level pointer. This document covered the technical hand-off for verifying the
Live2D DSL: downloading/packaging stateful Steam Workshop models (`.lpk`), the per-model DSL
feature matrix, and the interpreter/state-machine verification checklist.

Former source of truth was the Rust port at `crates/anima-core/src/live2d_dsl/tests_harness.rs` (RETIRED w7387).
(mirrors of the deleted TS harness/Vitest suites, `bdbf489a`) and the in-module tests under
`crates/anima-core/src/live2d_dsl/` (former Rust port, RETIRED w7387).

Historical status: single-MOC parsing, intimacy mapping and conditional branching are
implemented and tested; `change_cos` verification waits on the ingestion fix.

## Relevant Skills

- [airi-character-rendering](../.agents/skills/airi-character-rendering/SKILL.md) — native rendering, Cubism licensing and retired DSL behavior.
