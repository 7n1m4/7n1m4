---
name: airi-desktop-chatbox
description: >-
  Build and debug the Rune chat workspace, shared mobile conversation, session
  navigation, composer drafts, image picks, suggestions, transcript Markdown,
  copy, reply, forks and generated surfaces. Use airi-interaction-pipelines
  for Rust turn admission, cancellation and snapshot recovery.
---

# Rune chat workspace

Start at `apps/anima/src/chat/mod.rs`. `view` composes desktop controls and `body`; `apps/anima/src/adaptive.rs` embeds the same `body` on mobile. The host shares a `State` and a profile-owned `RuntimeHandle`, not a second chat engine. Follow [AGENTS.md](../../../AGENTS.md) before changing ownership or behavior.

| Symptom or task | Start here |
| --- | --- |
| Wrong character, new conversation reopens an old one, late selection, detached window | [Workspace navigation](references/workspace-navigation.md) |
| Like or Bookmark targets the wrong character, reverts, or fires after a switch | [Character flags](../../../apps/anima/src/chat/character_flags.rs) |
| Text disappears, wrong draft, image rejection, Enter or suggestion retry | [Composer](references/composer.md) |
| Duplicate or blank bubble, source copy, code fences, scroll, generated controls | [Transcript rendering](references/transcript-rendering.md) |
| Stop stuck, stale result, provider or generation failure | [Interaction pipelines](../airi-interaction-pipelines/SKILL.md) |
| Gesture executes twice or text leaks a marker | [ACT routing](../airi-acting-cue-act-tokens/SKILL.md) |

## Ownership checks

- The view owns editing, selection, navigation, cached pages and pending actions. Start at `crates/anima-runtime/src/chat.rs` for generation and `crates/anima-runtime/src/drafts.rs` for editable text persistence. Reuse shared core/store types. Do not open SQLite, load models or call providers from a Rune frame.
- Follow the session ID, stable message ID, request serial and draft version rather than matching labels or repeated text. `switch_session` parks only the outgoing draft. `refresh` coalesces invalidations; `Chat::apply_turn` replaces full snapshots rather than appending broadcasts.
- Like and Bookmark belong to `chat_card_id`, not the stage character. In `chat/character_flags.rs`, follow `bind` across card and session changes. Submit only the selected choice via `set_card_flag` and display the committed pair. In `shell.rs`, coalesce `CardFlagsChanged` with `CardsChanged` for Chat and Library flag reads. A flag change alone must not reset Memory or Story retries. Document changes and resync still require broader refreshes. If an invalidation arrives mid-operation, refresh after the receipt.
- Rune resolves a held press on release. Key the flag group by owner, navigation, action epoch and surface visit so a replacement cannot inherit the press. Keep the composer mounted. In `apps/anima/tests/chat.rs`, exercise Down → replace the conversation or reopen the menu → Up, then a fresh click. Check persisted flags and the draft, including narrow Contacts.
- If a selected label disappears under the pointer, inspect `theme::wrapping_button` on hover and press. Rune’s `hover_fill` and `press_fill` replace the background; `hover` and `press` overlay it. Check rendered contrast, not just the checked state.
- Trace Chat preferences through `settings/chat_preferences.rs` in the app and runtime. Blank text uses the suggestion binding, not Send. Test a pending double-Enter across a settings change, a held key and IME confirmation. Invalid stored shortcuts must not hide history or disable explicit actions. The idle timeout belongs to the admitted turn, not the editor or the queue.
- `chat/provider_hint.rs` distinguishes a missing account or model from an unreadable catalog. Opening settings must preserve the draft. Returning is not consent to send. For a saved question with `MissingProvider` or `Failed`, retry the reply explicitly rather than adding a second question.
- Stop before admission preserves the editable draft. Track the individual submission through admission and cancellation; a late result must not stop or select its replacement. Generated content has no file, tool or navigation authority.
- Compare `apps/flutter/lib/features/chat/chat_screen.dart` only for retained behavior. Do not reproduce its reconnect protocol or infer visual, mobile, accessibility or playback equivalence from a helper test.

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat
cargo test --locked -p anima-runtime --test cards -- card_flag_
cargo test --locked -p anima-app --features ui-test --test chat-legacy-f
cargo test --locked -p anima-runtime --test transcript_display
```

Use the named test filters in the references for individual changes. Runtime and headless view assertions do not prove native presentation; live review is manual on the user's Wayland compositor.
