# Live2D DSL Interpreter & Dating Sim — Architecture

> **wave58 rewrite pointer:** Live home: Rust VM (`crates/anima-core/src/live2d_dsl/`). This pointer doc's dating-sim blend vision maps to the Flutter dating screen (`apps/flutter/lib/features/dating_sim/dating_screen.dart`).

Architecture-level pointer. The capability is a generic, stateful Live2D DSL virtual machine
that runs the interactive "special sauce" scripting embedded in third-party Live2D manifests
(visual-novel branching, RPG affinity gating, dynamic dialogue menus) plus the single-window
"Dating Sim Blend" staging vision (generative background + Live2D character + subtitles +
choices in one canvas).

Source of truth for all technical detail — VarFloats schema, choice overlay UX, command
grammar, intimacy gating, delta ticking, test-model corpus — now lives in
`crates/anima-core/src/live2d_dsl/` (Rust port, `bdbf489a`), with the host bridge and
`change_cos` port in `crates/anima-core/src/live2d_dsl/ports.rs`.

Historical status: VM, parser, heap, selector and host adapter are implemented; the
multi-`.moc3` `change_cos` hot-swap remains deferred (see `ports.rs`).

## Relevant Skills

- [[airi-live2d-dsl-interpreter]]
