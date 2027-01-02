# Anima Documentation — Start Here

This directory is the engineering record of Anima. When a doc here contradicts the code,
the code wins and the doc gets fixed. 

### But wait, are you a robot? Something is broken? Like, seriously, who even reads vibe coded app /docs ? Just ask some damn robot to fix whatever is broken and go chat with me when it works :3 

## Here is something to distract you from reading that boring slop ahead! :3 

<img width="1086" height="1448" alt="image" src="https://github.com/user-attachments/assets/228fe8b2-af14-48f1-a87a-a1b4070f5e19" />

Still here? Ok I guess you're really a robot.. :c Go ahead!

## Canonical documents

- [Migration contract](../AGENTS.md#12-repository-and-dependency-direction) — the single-process Rust/Rune architecture and cutover gates.
- [Feature checklist](./feature-parity-checklist.md) — the behavior ledger; separates native evidence from the historical Flutter baseline.
- [Data catalog](./data-catalog.md) — persisted storage keys and ownership.
- [Rosetta Stone](./rosetta-stone.md) — concept-to-code map and known failure modes.
- [Skill catalog](./project-specialized-skills.md) — domain skills under `.agents/skills/`.
- [Operator guidelines](../AGENTS.md) — operating rules, validation and direct delegation.
- [Open Avatar Stage](./design-vrm-only-build.md) — the VRM, Inochi2D and Tachie formats and their attribution.

## Rules for contributors

1. Follow the actual screen action through the typed operation into the domain owner. Preserve cancellation, consent, scope and failure recovery. Share existing Rust types, not protocol envelopes.
2. Consult the [skill catalog](./project-specialized-skills.md), the [direct delegation protocol](../AGENTS.md#11-direct-delegation) and the [wave cycle skill](../.agents/skills/anima-wave-parity/SKILL.md).
3. Update the [persistence inventory](./data-catalog.md) for stored-key changes.

## Scoped verification

Use named runtime and view targets from the repository root. See [AGENTS.md §8](../AGENTS.md#8-proportional-validation) and the [verification guide](../.agents/skills/anima-codebase-verification/SKILL.md). Keep fixture evidence separate from manual device checks.

Only for legacy wire changes, Rust and Flutter share serde JSON fixtures in `crates/anima-channel/fixtures/golden/`. Run all three checks.

| Working directory | Command |
| --- | --- |
| Repository root | `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` |
| Repository root | `cargo test -p anima-channel --locked --test golden_fixtures` |
| `apps/flutter` | `flutter test test/golden_fixtures_test.dart` |

## Skill catalog and code owners

- Runtime and view guides start at the [Rune and runtime skill catalog](./project-specialized-skills.md)
  and the [live skill map](./rosetta-stone.md#rune-and-runtime-skill-map).
- Per-feature technical detail lives beside the code it documents, and domain procedures live in `.agents/skills/*/SKILL.md`.
- The [native ledger](./rune-test-parity.jsonl) records individual behaviors and their status.
- `docs/content/en` holds user-facing guides for the external docs site (Flutter About links out via url_launcher; there is no in-app docs viewer).
