---
name: airi-acting-cue-act-tokens
description: >-
  Trace ACT and ACTOR markers through Rune chat, the Rust stream parser and
  stage routing. Distinguish literal user text, hidden assistant tags, split
  markers, actor scope, expressive cues and non-executable generated content.
---

# ACT markers in local chat

Start at `apps/anima/src/chat/mod.rs` for a bubble problem, or at `crates/anima-runtime/src/chat.rs` for a missing or repeated gesture. Follow [AGENTS.md](../../../AGENTS.md) for scope, decisions and verification.

## Keep three uses of text separate

1. **Display.** The bubble projects its source once: assistant text goes through `crates/anima-runtime/src/display.rs::strip_markers`, which removes multiline `<|...|>` and `|}` closures and older plain-`>` ACT/ACTOR/DELAY/STICKER/`llm_*` forms; it is deliberately broader than execution and incomplete text stays visible. User-authored markers are literal. Source-action eligibility is decided before preview repair. `message_preview` takes that projected `Cow` and only balances or truncates the already-projected Markdown. Copy and Reply use `message_source`, which intentionally resolves and revalidates the source on activation, excludes ineligible sources (blank, whitespace-only, BOM-only and assistant marker-only messages), and never adds synthetic Markdown closers.
2. **Source.** `TurnSnapshot.text` and `StoredMessage.content` keep the original answer. Only a complete assistant turn may reach `apps/anima/src/chat/surfaces.rs::render`. Never rewrite the buffer for display, feed pasted text to the cue parser, or infer authority from JSON fields.
3. **Live effect.** Core appends to `TurnBuffer` before `Turn::produced` feeds one parser per turn and emits `AppEvent::Cue` with session and message IDs. `Turn::finish` flushes incomplete input and actor scope. A snapshot refresh, history load or fork must not perform those effects again.

## Diagnose a missing cue

- `crates/anima-core/src/acting.rs::CueParser::feed` buffers at most 1,024 bytes of an open marker. Test a split inside the opener, quoted value and terminator. An oversized or incomplete marker must not leak into another turn.
- `<|ACTOR:hero|>` scopes later ACT markers. `actor=` overrides one marker; otherwise the actor is `default`. `parse_act_body_for_actor` accepts short fields and JSON objects, including nested named cues. `aura` maps to VFX. Tags start with an ASCII letter and contain at most 32 letters, digits, `_` or `-`. Arbitrary `call` fields never become commands.
- Intensity is finite and clamped to 0–1. Explicit milliseconds take precedence and cap at 60,000; seconds outside 0–60 are ignored. Do not normalize authored case indiscriminately: JSON motion/VFX names can be case-sensitive.
- `apps/anima/src/shell.rs::apply_events` checks session/character ownership. `apps/anima/src/stage/mod.rs::accept_cue` checks visibility, actor and playable tag; `cue` schedules expiry and sends only emotion to the player’s facial channel. A parsed motion or VFX is not proof that a particular model plays it.

`apps/flutter/lib/legacy/chat/chat_message_display.dart` is a display comparison only. No event topic or daemon parser belongs in the native path.

## Focused coordinator checks

```sh
cargo test --locked -p anima-runtime --test acting
cargo test --locked -p anima-runtime --test chat split_tokens_keep_identity_cues_and_persisted_history_across_reopen
cargo test --locked -p anima-app --features ui-test --test chat-legacy-d
```

Use [transcript rendering](../airi-desktop-chatbox/references/transcript-rendering.md) for Markdown and [character rendering](../airi-character-rendering/SKILL.md) for model capabilities.
