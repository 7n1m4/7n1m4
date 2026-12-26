# Clippy summary: anima-store + anima-core (--all-targets)

Command: `cargo clippy --locked -p anima-store -p anima-core --all-targets`

Result: finished cleanly (`Finished dev [optimized + debuginfo] target(s)`), no errors.

## Warnings

| Crate | Target | Warning | Count |
|-------|--------|---------|-------|
| anima-store | lib | `clippy::manual_range_contains` — `crates/anima-store/src/lib.rs:70` `if current < 0 || current > SCHEMA_VERSION` | 1 |
| anima-core | lib | `clippy::derivable_impls` — `crates/anima-core/src/settings.rs:1211` `impl Default for RequiredText` | 1 |
| anima-core | lib | `clippy::derivable_impls` — `crates/anima-core/src/settings.rs:1225` `impl Default for StoredVoiceProfileId` | 1 |

All target variants (lib, lib test) dedupe to the same warnings; no additional targets produced warnings.

## Suggested fixes

- `anima-store/src/lib.rs:70`: replace `current < 0 || current > SCHEMA_VERSION` with `!(0..=SCHEMA_VERSION).contains(&current)`.
- `anima-core/src/settings.rs:1211`: `#[derive(Default)]` on `RequiredText(String)`.
- `anima-core/src/settings.rs:1225`: `#[derive(Default)]` on `StoredVoiceProfileId(String)`.

## Verdict

No errors; 3 distinct lint warnings across the two crates, all non-blocking style suggestions.
