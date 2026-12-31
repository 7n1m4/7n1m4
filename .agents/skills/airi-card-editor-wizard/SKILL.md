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
2. Identify the wrapper from the original source. Without a spec, vendor
   `data` stays flat. Repair a malformed declared payload or duplicate keys on
   an edited path before applying form changes. A raw-only save of an existing
   card retains the draft text. Compare controls with their opened values and
   use `CardFormEdits::apply` on the current raw draft for changed fields only
   (also the name on create). Verify with the
   [source-token comparison](../airi-card-schema/SKILL.md#check-what-the-writer-preserves).
3. Use a string `systemPrompt` even when empty; otherwise use `system_prompt`.
   Preserve the inactive key. Only absent `greetings` uses `first_mes`. An
   empty list opens blank and accepts a first entry. Repair a malformed list
   or first slot before editing it. Replacing the first greeting keeps the tail.
4. **Use generation overrides** edits the draft until Save or Create. A missing
   `extensions.airi.generation.enabled` opens Off. Editing numbers never turns
   it on. Turning it off keeps the numbers editable and saves `false` when the
   card opened On. If the checkbox is untouched or returned to its opening
   state, leave `CardFormEdits::generation_enabled` unset. The raw JSON then
   decides the flag, even when another form field changes. Import JSON creates
   a separate card from the raw document, not the form controls.
5. `GENERATION_NUMBERS` maps the numeric controls to
   `extensions.airi.generation.known.{maxTokens,temperature,topP,contextWidth}`.
   With overrides On, Chat requests use valid saved values for Maximum tokens
   (a positive whole `u32`), Temperature and Top P. Off leaves those options
   to the normal chat settings. Check the outgoing request in
   `crates/anima-runtime/tests/chat.rs`: the profile still selects the account
   and model, and the checkbox grants no tool access. Saving `contextWidth`
   does not establish that an inference backend uses it.
   Reject invalid numbers. Validate `compaction.strategy` with the core
   `AiriCompactionStrategy` (`none`, `prune`, `winnow`, `distill`). Clearing a
   control removes its key, not unrelated options, `minKeepTurns`, vendor data
   or a tool allowlist. Don't reconstruct the document from a typed view.
6. `begin_write` invalidates older list work. Send the opened `StoredCard` as
   the update baseline. A changed stage background or consumed dream can make
   the draft stale; retain it for explicit reconciliation, never replay it
   against the newer row automatically. On success reopen the committed
   `StoredCard`; on failure keep the form editable with `library-error` and no
   stale success message. Refreshing rows, liking a card, selecting an
   [outfit](../airi-modular-outfits-system/SKILL.md) or exporting saved JSON
   must not submit the draft.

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
