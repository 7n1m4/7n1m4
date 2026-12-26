# Clippy audit — daemon group

Scope: `cargo clippy --locked -p anima-daemon -p anima-channel -p anima-mcp -p anima-acp -p anima-a11y -p anima-mmd --all-targets`

## Result

- Exit code: 0 (no errors).
- Warnings: 4 (pre-existing style suggestions; none in anima-daemon, anima-mcp, anima-acp, anima-a11y, or anima-mmd).

### Warnings

| Crate | File:line | Kind | Suggestion |
|-------|-----------|------|------------|
| anima-store | crates/anima-store/src/lib.rs:70 | `clippy::manual_range_contains` | `current < 0 \|\| current > SCHEMA_VERSION` → `!(0..=SCHEMA_VERSION).contains(&current)` |
| anima-channel | crates/anima-channel/src/media.rs:15 | `clippy::manual_div_ceil` | `((decoded_bytes + 2) / 3) * 4` → `decoded_bytes.div_ceil(3)` |
| anima-core | crates/anima-core/src/settings.rs:1211 | `clippy::derivable_impls` | manual `impl Default for RequiredText` → `#[derive(Default)]` |
| anima-core | crates/anima-core/src/settings.rs:1225 | `clippy::derivable_impls` | manual `impl Default for StoredVoiceProfileId` → `#[derive(Default)]` |

## Top kinds

1. `derivable_impls` — 2 occurrences (anima-core settings.rs)
2. `manual_range_contains` — 1 occurrence (anima-store lib.rs:70)
3. `manual_div_ceil` — 1 occurrence (anima-channel media.rs:15)

No action needed on any of these unless a fix pass is separately requested.

{"status":"done","warnings":4,"top_kinds":["derivable_impls","manual_range_contains","manual_div_ceil"]}