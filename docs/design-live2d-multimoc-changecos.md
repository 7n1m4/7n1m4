# Multi-MOC Packages & ChangeCos Hot-Swapping — Architecture

> **Historical design:** The Rust DSL in `crates/anima-core/src/live2d_dsl/` retired in w7387. See [Live2D rendering and DSL history](../.agents/skills/airi-character-rendering/SKILL.md#live2d-and-the-retired-dsl) for the current boundary.

Architecture-level pointer. This covered the multi-`.moc3` package problem: stateful VTuber
packs drive `ChangeCos` from motion groups, but ingestion assumed one `.moc3` per card and the
WebGL runtime had no registry to swap geometry into.

Source of truth for the upstream-vs-fork ingestion comparison, the in-memory MOC3 VRAM
hot-swap pipeline (why disk re-ingestion is an anti-pattern), the multi-costume import modal
UX and the phased roadmap now lives in
`packages/stage-ui-live2d/src/runtime/README.md` §Multi-MOC packages.

Historical status: Phase 2 (single-MOC intimacy `Bonus`, motion enable/disable, VM reactivity)
is the current focus; Phase 3 (`MultiMocRegistry`, WebGL hot-swap bridge, import modal) is
unbuilt.

## Relevant Skills

- [airi-character-rendering](../.agents/skills/airi-character-rendering/SKILL.md) — native rendering, Cubism licensing and retired DSL behavior.
- [[airi-modular-outfits-system]]
