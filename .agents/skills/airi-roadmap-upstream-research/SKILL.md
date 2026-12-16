---
name: airi-roadmap-upstream-research
description: >-
  Review roadmap/RFCs, verify proposed versus shipped features, compare forks, plan selective upstream ports. Upstream read-only inspection/fetch/comparison permitted per AGENTS.md §5 unless the task forbids it; never push/rebase/merge upstream without explicit current authorization.
---

# Roadmap & Upstream Research

Research first, port deliberately. `crates/anima-daemon` owns state/business logic;
`apps/flutter` is the sole desktop/mobile renderer (`ARCHITECTURE.md` §1–2,
`docs/README.md`). Judge candidates against that shape and current source.

## Upstream policy (AGENTS.md §5, preserved exactly)

- Upstream (`dasilva333/airi`) **MAY be inspected, fetched, and compared against**
  for mergeability/alignment — read-only: `git fetch upstream`,
  `git show upstream/<branch>:<path>`, `gh` API reads,
  `git diff upstream/main...HEAD` — **unless the task forbids it**.
- Never push to, rebase onto, or merge from `upstream` without explicit **current**
  user authorization; those are write/history operations, not reference reads.
- Enumerate remotes with `git remote -v` (repo root); cite real remotes/refs only.
- Keep all gateway trust gates. **Do not start `airi-3cp` (opt-in remote sync)
  unless the user explicitly says otherwise** (AGENTS.md §0).

## Local sources — read first

- `ARCHITECTURE.md` — normative: one state owner, Flutter-only renderer, licensing
  (MIT for Anima code, original terms for upstream code),
  gateway trust gates, wire invariants. Code wins over a conflicting doc.
- `docs/README.md` — architecture map and `docs/` organization.
- `docs/feature-parity-checklist.md` — sole live parity ledger (Flutter column).
  Blank Flutter cell = not implemented; `partial`/`gap`/`stub` ≠ shipped.
- `docs/content/en/docs/chronicles/roadmap.md` — pending-items catalog; some
  entries are already `[COMPLETED]`. Verify in source before calling unbuilt.
- `docs/proposal-*.md` / `docs/design-*.md` / `docs/decision-*.md` — design intent,
  not shipped code; verify against source before planning.

## Procedure

1. **Triage locally.** Read the roadmap/parity row, then confirm presence/absence in
   `crates/anima-core/src/`, `crates/anima-daemon/src/gateway.rs` (`renderer_handlers`),
   `crates/anima-channel/src/wire.rs`, `apps/flutter/lib/`. A parity row with no live
   caller is a gap — name the missing link, do not report it shipped.
2. **Trace a concrete chain before claiming parity; keep each proof scoped.**
   Example — settings: parity row → typed sections in
   `crates/anima-core/src/settings.rs` → `settings.get`/`settings.set` handlers in
   `crates/anima-daemon/src/gateway.rs` →
   `settingsGet`/`settingsSet` defined in
   `apps/flutter/lib/daemon_client/daemon_client.dart` → production caller
   `_SettingsSection` rows in `apps/flutter/lib/features/settings/settings_screen.dart`
   (`settingsGet(section.key)`, `settingsSet(section.key, updated)`).
   Scoped proofs (neither alone is end-to-end parity):
   - Flutter behavior only: `apps/flutter/test/settings_catalog_test.dart` +
     `apps/flutter/test/settings_search_test.dart` (cwd `apps/flutter`,
     `flutter test test/settings_catalog_test.dart test/settings_search_test.dart`).
   - Daemon behavior only: `settings_roundtrip_via_rpc` in
     `crates/anima-daemon/src/gateway.rs` (also `general_settings_roundtrip_via_rpc`).
3. **Classify fit** against the daemon+Flutter shape (single state owner in Rust,
   Flutter sole renderer, gateway trust gates kept). State conflicts and tradeoffs
   plainly as findings for the user to decide; port narrowly, no bundled refactor.
4. **Licensing on any port.** Preserve upstream licenses, headers and attribution
   (`LICENSE`, `LICENSES/`). Use `SPDX-License-Identifier: MIT` for new Anima
   code. Never relicense upstream code or strip notices.
5. **Wire changes** (only if implementation follows): regenerate fixtures with
   `cargo run -p anima-channel --example export-golden-fixtures --locked` (repo root),
   commit fixtures with the wire change, never hand-edit them.

## Pitfalls

- Treating a roadmap entry or proposal as unbuilt/shipped without checking source.
- Claiming parity from a doc row alone — parity needs the traced chain + test above.
- Research silently becoming implementation or a broad refactor.
- Citing paths that do not exist in the current tree; resolve every path from source.

## Verification (for the reader implementing a landed capability)

Research/packaging-style inspection needs no fake runtime tests; any authorized code/tooling change follows [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) Red→Green TDD.

- New daemon capability must add/update its row in
  `docs/feature-parity-checklist.md` in the same change.
- Repo root: `cargo test --workspace --locked` passes for touched crates.
  Cwd `apps/flutter`: `flutter analyze` + `flutter test` pass on changed files.
- Wire changes additionally need all three exact checks (AGENTS.md §8):
  `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check`
  (repo root), `cargo test -p anima-channel --locked --test golden_fixtures`
  (repo root), `flutter test test/golden_fixtures_test.dart` (cwd `apps/flutter`) —
  drift check clean, both codecs pass.

## Neighbors

- Docs upkeep: [airi-docs-site-maintenance](../airi-docs-site-maintenance/SKILL.md)
- Check selection: [airi-codebase-verification](../airi-codebase-verification/SKILL.md)
- Release decisions: [airi-release-packaging-deploy](../airi-release-packaging-deploy/SKILL.md)
