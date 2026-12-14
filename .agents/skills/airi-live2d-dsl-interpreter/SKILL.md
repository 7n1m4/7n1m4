---
name: airi-live2d-dsl-interpreter
description: >-
  Parse/debug/execute Rust Live2D DSL in crates/anima-core/src/live2d_dsl/: capture_dsl_groups, command_parser, DslVirtualMachine, ReactiveVarStore VarFloat guards/mutations, selector gates, start_mtn/change_cos/clear_exp commands via Live2dPorts. Renderer playback and card outfits use airi-character-rendering and airi-modular-outfits-system.
---

# Live2D DSL Interpreter (Rust core)

## Ownership boundary

- This skill: manifest capture, command parsing, entry selection, `VarFloat` evaluation, dispatch through `Live2dPorts`, choice suspension, `NextMtn` chaining.
- Not this skill: Cubism/model rendering, `.moc3` loading, motion/expression playback, costume file swapping. The VM only emits port callbacks; a host renderer must implement them. No Flutter/daemon caller of `DslVirtualMachine` was found in the surveyed tree (no Flutter gate consumes `has_pending_choices`/`Live2dPorts`), so treat renderer/Flutter wiring as separate/unconfirmed until a host sets `Live2dPorts`.
- Saved card outfit selection is metadata; `change_cos` execution is an active VM command. Card-level selection uses `airi-modular-outfits-system`; display rendering uses `airi-character-rendering`.

## Source map (`crates/anima-core/src/live2d_dsl/`)

- `mod.rs` — modules: `capture`, `command_parser`, `interpreter`, `ports`, `selector`, `template`, `types`, `var_store`; `test_support`/`tests_harness` are `#[cfg(test)]`.
- `types.rs` — `VarFloat` (`ty: 1` guard, `ty: 2` mutation; `VarFloat::condition`/`mutation`), `IntimacyBounds`, `TimeLimitBounds`, `DslChoice`, `DslEntry`, `DslMotionGroup`, `ResolvedChoice`, `MotionRef`, `DslCommand` (each variant carries trimmed `raw`).
- `capture.rs` — `capture_dsl_groups`: prune DSL groups from a `.model3.json` manifest value. Empty `VarFloats: []`/`Choices: []` do not count as payload.
- `command_parser.rs` — pure parser, no I/O: `parse_motion_ref`, `parse_command_chain`. Grammar `Group[#lane][:item]`, split on first `:` then first `#`; verbs case-insensitive; unknown verbs become `DslCommand::Noop`.
- `var_store.rs` — `ReactiveVarStore`: name->`f64` heap; absent var reads as 0. `evaluate_condition`, `execute_mutation`, `execute_mutation_with_random`, `apply_all`/`apply_all_with_random`, `touch`. Supports codes such as `equal 1`, `assign rand(20,25)`, `add 15`.
- `selector.rs` — `SelectionContext`, `filter_eligible_entries`, `weighted_pick`.
- `template.rs` — `interpolate` for `{$...}` tags in text/choices.
- `ports.rs` — `Live2dPorts` (all fields optional `Arc<dyn Fn(..)+Send+Sync>`; absent = no-op), `IntimacyStore`, `PendingChoices`, `TextEvent`, `SoundOptions`, `CostumeFn`/`CostumeSwap`, `default_random` (SplitMix64, `[0,1)`).
- `interpreter.rs` — `DslVirtualMachine`, `DEFAULT_MAX_HOPS = 64`.
- `test_support.rs` — recorders (`vf1`/`vf2`, recorded `start_mtn` targets, `costume_swaps`/`costume_will_swap`) for harness tests.

## Commands (`DslCommand::kind()` strings)

- `start_mtn <target>` -> `StartMtn { target: MotionRef, raw }`; also dispatches the target group when held.
- `clear_exp` -> `ClearExp`; `change_cos <path>` or `change_cos 2`/`#2` -> `ChangeCos { model_file, index, raw }`.
- `motions enable|disable <target>` -> `Motions`; `mouse_tracking`, `eye_blink`, `stop_sound`, `replace_tex` similarly map to matching `Live2dPorts` callbacks.
- Command chains are `;`-delimited, e.g. `start_mtn B40 ; clear_exp ; change_cos model1.json`. Preserve order; unknown verbs stay as `Noop` rather than failing the chain.

## Execution flow (`DslVirtualMachine`)

1. Construct with `DslVirtualMachine::new(ports)`; optionally `set_language`, `set_max_hops`.
2. `load_groups(groups)` replaces groups, heap preserved. `add_groups(&groups)` merges and `touch`es every trimmed non-empty `VarFloat` name so declared vars appear at 0.
3. Dispatch a group: selector filters by guards (Type 1 `VarFloat` evaluated against heap, which touches names), then intimacy gate, then time gate, then weighted pick. Entries without positive weight join only the uniform fallback when no pool entry is weighted.
4. Mutations (Type 2) apply atomically; parse `command` chain, run through ports; then bound sound/expression; write back `IntimacyBounds.bonus` to `IntimacyStore` on success.
5. `Choices`: entry suspends as `PendingChoices` (visible via `has_pending_choices`) and returns immediately, skipping `post_command` and its own `NextMtn` (that path runs only when there is no menu). `select_choice(index)` `take()`s the pending menu first, so it is consumed even for an out-of-range index (safe `None`); a valid pick dispatches the chosen choice's `next_mtn` directly, never the presenting entry's `post_command`.
6. `change_cos`: calls `ports.change_costume(model_file, index)` and its pre-swap hook; heap and intimacy survive the swap by contract. The VM does not load the new model. Path (`model1.json`, no index) and index (`change_cos 2`, empty `model_file`) forms are pinned by `h32_h46_change_cos_forms` in `tests_harness.rs`.

## Invariants and pitfalls

- `TimeLimitBounds.sustain` never gates; `month` gates the quarter `[month, month+2]`.
- Intimacy `min`/`max` are inclusive; absent bound = open. No `IntimacyStore` port means intimacy reads 0.
- Entry order is positional for `Next:<index>`; language-tagged variants match `set_language`.
- Do not assume a declared var exists in the heap until `load_groups`/`add_groups` touches it; absent reads 0 but may not appear in snapshots.
- Port absence is silent no-op, not an error: a motion/expression/sound that "does nothing" usually means the host left that `Live2dPorts` field unset.

## Symptoms -> first check

- Group never picked: guard/intimacy/time gate in `selector.rs`, or weight-only fallback rules above.
- `Bonus`/intimacy var leaked into heap: check harness expectation; bonus writes to `IntimacyStore`, not `ReactiveVarStore`.
- `change_cos` fired but model unchanged: host `change_costume` port unset or renderer does not implement model swap (out of scope here).
- Manifest DSL ignored: `capture_dsl_groups` payload check; empty `VarFloats`/`Choices` lists do not qualify.

## Verify

Run from repo root:

```bash
cargo test -p anima-core live2d_dsl --locked
```

Expected outcome: `command_parser`, `var_store`, `selector`, `capture`, and `tests_harness` inline tests pass, including `start_mtn Sound#1:011501_051_01_01` lane parsing, `h32_h46_change_cos_forms`, and `vm_select_choice_out_of_range_noop` (menu consumed on invalid index).
