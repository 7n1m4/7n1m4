---
name: anima-chat-pipeline
description: >-
  Build and debug the Rune chat workspace and trace text, image and microphone input through Rust turn admission, provider streaming, cancellation, authoritative snapshots, ACT and speech. Diagnose lost replies, duplicate turns, stale Stop, retry behavior, session navigation, composer drafts, image picks, suggestions, transcript Markdown, copy, reply, forks and generated surfaces. Trace ACT and ACTOR markers through Rune chat, the Rust stream parser and stage routing; distinguish literal user text, hidden assistant tags, split markers, actor scope, expressive cues and non-executable generated content.
---

# One local chat turn

Start with `apps/anima/src/chat/mod.rs` and `crates/anima-runtime/src/chat.rs`. Rune edits and presents; one runtime owns admission, cancellation, persistence and provider context. Follow [AGENTS.md](../../../AGENTS.md).

| Question | Reference |
| --- | --- |
| Did a draft, image, suggestion or transcript become a send? | [Input routes](references/input-routes.md) |
| Where did text, cues or completion go? | [Streaming and hooks](references/streaming-hooks.md) |
| Did Stop interrupt the correct work? | [Cancellation](references/cancellation.md) |

## Trace by identity

1. `send` captures `Submission` and a shared `anima_types::ChatSendRequest`. `RuntimeHandle::send` validates before admission. Do not infer tool consent from a card, stored peer or request flag; `tools_enabled` is refused without local authority.
2. `accept` resolves provider, saved character, profile and scope, reserves one turn per session and persists the ordinary user row. `ChatSendReply` identifies the effective session and assistant message; acceptance does not imply an answer. Never add an empty assistant to the prompt.
3. `generate` waits for capacity or cancellation. `crates/anima-core/src/chat.rs::send_accepted_message_with_attachments` reuses the existing user ID. The producer appends to `TurnBuffer` before notifying the runtime. `Turn::finish` seals one outcome, even on cancellation or provider failure.
4. `apps/anima/src/shell.rs::apply_events` requests fresh state. Match session, assistant ID and revision; replace text from the current `TurnSnapshot`, never reconstruct history from notifications. Speech and stage effects are not history replay.

If the draft survives a refusal, fix the admission cause. If the question was saved but inference failed, use **Try reply again** (`trigger_only`) instead of duplicating it. A missing provider is actionable setup, not a transport outage. The old Flutter pre-ack, socket reconnect and delta sequence logic is comparison evidence only; do not add an internal protocol.

## Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test chat split_tokens_keep_identity_cues_and_persisted_history_across_reopen
cargo test --locked -p anima-runtime --test chat interleaved_sessions_cannot_exchange_text_or_terminal_state
cargo test --locked -p anima-app --features ui-test --test chat provider_failure_is_actionable_without_displaying_upstream_diagnostics_or_resending_user_text
```

See [Rune chat](../anima-chat-pipeline/SKILL.md) for view details and [ACT markers](../anima-chat-pipeline/SKILL.md) for cue grammar.

## Merged from anima-desktop-chatbox

## Rune chat workspace

Start at `apps/anima/src/chat/mod.rs`. `view` composes desktop controls and `body`; `apps/anima/src/adaptive.rs` embeds the same `body` on mobile. The host shares a `State` and a profile-owned `RuntimeHandle`, not a second chat engine. Follow [AGENTS.md](../../../AGENTS.md) before changing ownership or behavior.

| Symptom or task | Start here |
| --- | --- |
| Wrong character, new conversation reopens an old one, late selection, detached window | [Workspace navigation](references/workspace-navigation.md) |
| Like or Bookmark targets the wrong character, reverts, or fires after a switch | [Character flags](../../../apps/anima/src/chat/character_flags.rs) |
| Text disappears, wrong draft, image rejection, Enter or suggestion retry | [Composer](references/composer.md) |
| Duplicate or blank bubble, source copy, code fences, scroll, generated controls | [Transcript rendering](references/transcript-rendering.md) |
| Stop stuck, stale result, provider or generation failure | [Interaction pipelines](../anima-chat-pipeline/SKILL.md) |
| Gesture executes twice or text leaks a marker | [ACT routing](../anima-chat-pipeline/SKILL.md) |

### Ownership checks

- The view owns editing, selection, navigation, cached pages and pending actions. Start at `crates/anima-runtime/src/chat.rs` for generation and `crates/anima-runtime/src/drafts.rs` for editable text persistence. Reuse shared core/store types. Do not open SQLite, load models or call providers from a Rune frame.
- Follow the session ID, stable message ID, request serial and draft version rather than matching labels or repeated text. `switch_session` parks only the outgoing draft. `refresh` coalesces invalidations; `Chat::apply_turn` replaces full snapshots rather than appending broadcasts.
- Like and Bookmark belong to `chat_card_id`, not the stage character. In `chat/character_flags.rs`, follow `bind` across card and session changes. Submit only the selected choice via `set_card_flag` and display the committed pair. In `shell.rs`, coalesce `CardFlagsChanged` with `CardsChanged` for Chat and Library flag reads. A flag change alone must not reset Memory or Story retries. Document changes and resync still require broader refreshes. If an invalidation arrives mid-operation, refresh after the receipt.
- Rune resolves a held press on release. Key the flag group by owner, navigation, action epoch and surface visit so a replacement cannot inherit the press. Keep the composer mounted. In `apps/anima/tests/chat.rs`, exercise Down → replace the conversation or reopen the menu → Up, then a fresh click. Check persisted flags and the draft, including narrow Contacts.
- If a selected label disappears under the pointer, inspect `theme::wrapping_button` on hover and press. Rune’s `hover_fill` and `press_fill` replace the background; `hover` and `press` overlay it. Check rendered contrast, not just the checked state.
- Trace Chat preferences through `settings/chat_preferences.rs` in the app and runtime. Blank text uses the suggestion binding, not Send. Test a pending double-Enter across a settings change, a held key and IME confirmation. Invalid stored shortcuts must not hide history or disable explicit actions. The idle timeout belongs to the admitted turn, not the editor or the queue.
- `chat/provider_hint.rs` distinguishes a missing account or model from an unreadable catalog. Opening settings must preserve the draft. Returning is not consent to send. For a saved question with `MissingProvider` or `Failed`, retry the reply explicitly rather than adding a second question.
- Stop before admission preserves the editable draft. Track the individual submission through admission and cancellation; a late result must not stop or select its replacement. Generated content has no file, tool or navigation authority.
- Compare `apps/flutter/lib/features/chat/chat_screen.dart` only for retained behavior. Do not reproduce its reconnect protocol or infer visual, mobile, accessibility or playback equivalence from a helper test.

### Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat
cargo test --locked -p anima-runtime --test cards -- card_flag_
cargo test --locked -p anima-app --features ui-test --test chat-legacy-f
cargo test --locked -p anima-runtime --test transcript_display
```

Use the named test filters in the references for individual changes. Runtime and headless view assertions do not prove native presentation; live review is manual on the user's Wayland compositor.


## Merged from anima-acting-cue-act-tokens

## ACT markers in local chat

Start at `apps/anima/src/chat/mod.rs` for a bubble problem, or at `crates/anima-runtime/src/chat.rs` for a missing or repeated gesture. Follow [AGENTS.md](../../../AGENTS.md) for scope, decisions and verification.

### Keep three uses of text separate

1. **Display.** The bubble projects its source once: assistant text goes through `crates/anima-runtime/src/display.rs::strip_markers`, which removes multiline `<|...|>` and `|}` closures and older plain-`>` ACT/ACTOR/DELAY/STICKER/`llm_*` forms; it is deliberately broader than execution and incomplete text stays visible. User-authored markers are literal. Source-action eligibility is decided before preview repair. `message_preview` takes that projected `Cow` and only balances or truncates the already-projected Markdown. Copy and Reply use `message_source`, which intentionally resolves and revalidates the source on activation, excludes ineligible sources (blank, whitespace-only, BOM-only and assistant marker-only messages), and never adds synthetic Markdown closers.
2. **Source.** `TurnSnapshot.text` and `StoredMessage.content` keep the original answer. Only a complete assistant turn may reach `apps/anima/src/chat/surfaces.rs::render`. Never rewrite the buffer for display, feed pasted text to the cue parser, or infer authority from JSON fields.
3. **Live effect.** Core appends to `TurnBuffer` before `Turn::produced` feeds one parser per turn and emits `AppEvent::Cue` with session and message IDs. `Turn::finish` flushes incomplete input and actor scope. A snapshot refresh, history load or fork must not perform those effects again.

### Diagnose a missing cue

- `crates/anima-core/src/acting.rs::CueParser::feed` buffers at most 1,024 bytes of an open marker. Test a split inside the opener, quoted value and terminator. An oversized or incomplete marker must not leak into another turn.
- `<|ACTOR:hero|>` scopes later ACT markers. `actor=` overrides one marker; otherwise the actor is `default`. `parse_act_body_for_actor` accepts short fields and JSON objects, including nested named cues. `aura` maps to VFX. Tags start with an ASCII letter and contain at most 32 letters, digits, `_` or `-`. Arbitrary `call` fields never become commands.
- Intensity is finite and clamped to 0–1. Explicit milliseconds take precedence and cap at 60,000; seconds outside 0–60 are ignored. Do not normalize authored case indiscriminately: JSON motion/VFX names can be case-sensitive.
- `apps/anima/src/shell.rs::apply_events` checks session/character ownership. `apps/anima/src/stage/mod.rs::accept_cue` checks visibility, actor and playable tag; `cue` schedules expiry and sends only emotion to the player’s facial channel. A parsed motion or VFX is not proof that a particular model plays it.

`apps/flutter/lib/legacy/chat/chat_message_display.dart` is a display comparison only. No event topic or daemon parser belongs in the native path.

### Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test acting
cargo test --locked -p anima-runtime --test chat split_tokens_keep_identity_cues_and_persisted_history_across_reopen
cargo test --locked -p anima-app --features ui-test --test chat-legacy-d
```

Use [transcript rendering](../anima-chat-pipeline/references/transcript-rendering.md) for Markdown and [character rendering](../anima-stage-rendering/SKILL.md) for model capabilities.

