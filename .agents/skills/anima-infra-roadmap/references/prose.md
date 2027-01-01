# Writing about the native app

Use [AGENTS.md](../../../../AGENTS.md) for ownership and
[the migration contract](../../../../AGENTS.md#12-repository-and-dependency-direction). Verify
present-tense claims against the current action, runtime method and actual result.
An architecture requirement, a successful build and an observed experience are
three different claims.

## Prefer user outcomes

- Start with the action and consequence. Put the condition before the step. Use
  one instruction per sentence and one command per step. Keep visible labels exact.
- Say **“Choose archive to import, review the counts, then choose Import this
  document.”** Explain that existing rows are kept. Don't imply the ZIP replaces
  a profile, restores credentials, or carries every media file. Check labels in
  `apps/anima/src/data.rs` and restore behavior in `crates/anima-core/src/vault.rs`.
- Name the limitation where it matters. “Staged an unsigned iOS preview” does not
  mean “installed on iPhone.” “Runs in process” does not mean all providers work
  offline. A missing optional engine is unavailable, not a working substitute.
- For an error, explain what changed, what stayed safe and what the user can try.
  Do not promise rollback unless the failing path actually rolls back. Never
  include real keys, profile paths, private text, signing material or raw logs.

## Keep references honest

- Use `apps/anima` for Rune interaction, `crates/anima-runtime` for operations,
  and core/store for durable semantics. Label Flutter and daemon examples as
  historical comparisons, not setup requirements. Don't turn a planned cutover
  into a shipped claim; consult the [parity record](../../../../docs/feature-parity-checklist.md).
- Backtick exact paths, flags, persisted names, identifiers and quoted diagnostics.
  Don't normalize casing or rewrite error strings as if they were literal. Prefer
  relative links resolved from the containing document, not from the repo root.
- Distinguish a manifest constraint from a locked resolution. Use “requires” for
  a prerequisite, “can” for a verified capability and “planned” for unbuilt work.
- For changes affecting redistribution, link to [LICENSE](../../../../LICENSE),
  [third-party terms](../../../../LICENSES/) and [notices](../../../../THIRD_PARTY_NOTICES.md).
  Preserve upstream attribution. Never edit a copied license to simplify prose.

Review links and examples against their sources. Prose edits do not justify an
app launch or new tests. Route executable changes through the coordinator using
[verification](../../anima-codebase-verification/SKILL.md).
