# Docs prose — current conventions

Prose only. Rules come from `docs/README.md` and `ARCHITECTURE.md`; when a
doc contradicts the code, the code wins and the doc is fixed in the same
change (`docs/README.md`). `ARCHITECTURE.md` is normative and says so itself.

## Where prose lives

- `docs/` holds architecture, decisions, and history — not per-feature
  technical reference (docs/README.md, "Migrated to code docs"). Feature
  detail lives beside its code, e.g. `crates/anima-core/src/memory/README.md`.
- `docs/content/en/docs/manual/` holds short user-facing stubs linking out
  to the code-colocated source of truth. Model them on
  `docs/content/en/docs/manual/memory.md`,
  `docs/content/en/docs/manual/proactivity.md`, and
  `docs/content/en/docs/manual/vision.md`: frontmatter `title`/`description`,
  one paragraph naming the owning crate and Flutter feature directory, then
  links. Do not restate the subsystem model in the stub.
- `docs/design-flutter-godot-pivot.md` is the **active** Flutter-first
  contract (its filename is historical; Godot rows inside it are the
  historical record). The Rust daemon in `crates/anima-daemon` is the single
  source of truth and Flutter in `apps/flutter` is the sole active renderer.
  Write present-tense prose only about these two; a deleted surface may be
  named only as history.

## Style rules

- About 20 words per procedural sentence, 25 descriptive; one command per
  step, condition before command.
- Modals, one meaning each: `can` ability, `will` future, `must` requirement.
  Expand an acronym on first use.
- Never rewrite code identifiers, paths, key names, verb names
  (`chat.send`, `settings.get`), or error strings to "simplify" prose.
  Backtick every path and symbol.
- State shipped vs gap in place. Name the ledger
  (`docs/feature-parity-checklist.md`) for parity status; never claim parity
  without a passing assertion.
- Release notes: `You can now…` for additions, `Previously… We fixed this
  so…` for fixes. Group Users → Developers → Contributors → Upgrade notes;
  commit SHAs in footnotes, not bullets.
- Security wording is factual: secrets, tokens, and credentials are masked
  in read projections (`ARCHITECTURE.md` §4). Never write that one is
  logged or echoed, and never reproduce a real token in a doc.
- Licensing is fact, not style: new `crates/**` and `apps/flutter/**` code
  is GPL-3.0-or-later (`ARCHITECTURE.md` §1). Link there and to `LICENSES/`
  instead of paraphrasing obligations.

## Boundaries

- Whether a capability shipped: `crates/**` source wins over any doc.
- Translation mechanics (Flutter `.arb`, generated localizations):
  `airi-i18n-localization`. This file covers wording only.
- Doc organization and prefixes (`arch-*`, `design-*`, `decision-*`,
  `proposal-*`, `archive/`): `docs/README.md`.

## Verification (for the reader; not run by this guide's author)

From the repo root, before committing a doc edit that names the memory stub's
target:

```sh
test -f crates/anima-core/src/memory/README.md && echo ok
```

Expected: `ok`. A missing file or a prose claim the source contradicts is a
failed edit, not a wording choice.
