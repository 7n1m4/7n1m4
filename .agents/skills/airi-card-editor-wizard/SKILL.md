---
name: airi-card-editor-wizard
description: >-
  Create or edit a character in the Rune library. Trace raw JSON, identity,
  greetings, generation and compaction drafts through CardEditor and the local
  runtime; diagnose rejected saves, lost extensions and edits applied too early.
---

# Character editor

Start in `apps/anima/src/library.rs`: `card_form` renders `CardEditor`,
`CardEditor::open` seeds the controls, `prepare` composes a candidate document,
and `save_card` calls `RuntimeHandle::create_card` or `update_card_if_unchanged` in
`crates/anima-runtime/src/cards.rs`. Follow [AGENTS.md](../../../AGENTS.md)
for ownership and verification. The first-run starter instead goes through
[onboarding](../airi-onboarding-v3/SKILL.md).

## Trace an edit

The Settings editors for Emotion Calibration and The Dream State use
`crates/anima-runtime/src/cards/preferences.rs`, not an unsaved Library draft.
Exercise both a card switch and a competing edit. Saving one field must not
replace unrelated metadata or restore dream chips already consumed by chat.

1. `card-new` opens a draft. `card-save` requires a trimmed listing name and an
   object document. Use the stored row ID for updates, never a JSON `id` or a
   name. Creation and a changed name also set the name on the identity object.
2. Check `identity` / `identity_mut`: a decodable `WrappedCard` targets `data`;
   an arbitrary vendor `data` property on a flat card is not a wrapper. The
   original controls are the comparison baseline. Only **changed** fields
   override the current raw JSON, including deliberate clears. A raw-only edit
   returns the original draft text for an existing card. Changing a form field
   or creating a card instead pretty-prints `serde_json::Value`; retaining a
   vendor key does not prove its large integer stayed exact. Use the
   [source-token comparison](../airi-card-schema/SKILL.md#check-what-the-writer-preserves)
   for that path, not the separate outfit or import witnesses.
3. Preserve the existing system-prompt spelling. Edit the first `greetings`
   entry without replacing later greetings, or `first_mes` when no list exists.
   A malformed list must be repaired, not replaced behind the user's back.
4. `GENERATION_NUMBERS` maps the numeric controls to
   `extensions.airi.generation.known.{maxTokens,temperature,topP,contextWidth}`.
   Reject invalid numbers. Validate `compaction.strategy` with the core
   `AiriCompactionStrategy` (`none`, `prune`, `winnow`, `distill`). Clearing a
   control removes its key, not unrelated options, `minKeepTurns`, vendor data
   or a tool allowlist. `contextWidth` is a document field, not proof that an
   inference backend uses it. Don't reconstruct the document from a typed view.
5. `begin_write` invalidates older list work. Send the opened `StoredCard` as
   the update baseline. A changed stage background or consumed dream can make
   the draft stale; retain it for explicit reconciliation, never replay it
   against the newer row automatically. On success reopen the committed
   `StoredCard`; on failure keep the form editable with `library-error` and no
   stale success message. Refreshing rows, liking a card, selecting an
   [outfit](../airi-modular-outfits-system/SKILL.md) or exporting saved JSON
   must not submit the draft. Import is a separate new-record action.

For format details see [card schema](../airi-card-schema/SKILL.md); for list
and selection see [card library](../airi-card-manager-hub/SKILL.md).
`apps/flutter/lib/features/cards/cards_screen.dart` is comparison evidence
for field coverage, not an implementation target or a save protocol.

## Focused coordinator check

```sh
cargo test --locked -p anima-app --features ui-test --test library
```

Exercise a wrapped card with vendor fields, an invalid number followed by a
corrected save, and an independent raw change. Inspect the reopened document
by ID, not just the status label.
