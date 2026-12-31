# Live2D DSL Interpreter & Dating Sim — Architecture

> **Historical design:** The Rust DSL in `crates/anima-core/src/live2d_dsl/` retired in w7387. See [Live2D rendering and DSL history](../.agents/skills/airi-character-rendering/SKILL.md#live2d-and-the-retired-dsl) for the current boundary.

Architecture-level pointer. The capability is a generic, stateful Live2D DSL virtual machine
that runs the interactive "special sauce" scripting embedded in third-party Live2D manifests
(visual-novel branching, RPG affinity gating, dynamic dialogue menus) plus the single-window
"Dating Sim Blend" staging vision (generative background + Live2D character + subtitles +
choices in one canvas).

Source of truth for all technical detail — VarFloats schema, choice overlay UX, command
grammar, intimacy gating, delta ticking, test-model corpus — now lives in
`crates/anima-core/src/live2d_dsl/` (former Rust port, `bdbf489a`; RETIRED w7387), with the host bridge and
`change_cos` port in `crates/anima-core/src/live2d_dsl/ports.rs` (RETIRED w7387).

Historical status: VM, parser, heap, selector and host adapter are implemented; the
multi-`.moc3` `change_cos` hot-swap remains deferred (see `ports.rs`).

## Relevant Skills

- [airi-character-rendering](../.agents/skills/airi-character-rendering/SKILL.md) — native rendering, Cubism licensing and retired DSL behavior.
