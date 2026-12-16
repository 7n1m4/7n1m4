---
name: airi-desktop-chatbox
description: >-
  Build/debug Flutter chat workspace: navigation shell and tabs, composer
  drafts and attachments, transcript bubbles, streaming deltas, reconnect
  reconciliation, markdown and display markers. Input routing uses
  airi-interaction-pipelines; ACT marker grammar uses
  airi-acting-cue-act-tokens.
---

# Desktop Chatbox (Flutter)

Own the Flutter chat surface. Rust daemon owns state/business logic;
Flutter renders and calls it over the daemon client.

Read only the reference matching the change:

| Task | Reference |
| --- | --- |
| Workspace routes, tabs, shell, activation refresh | [Workspace navigation](references/workspace-navigation.md) |
| Drafts, send/stop, attachments, composer context | [Composer](references/composer.md) |
| Bubbles, markers, markdown, streaming, reconnect | [Transcript rendering](references/transcript-rendering.md) |

## Ownership

- Chat screen: `apps/flutter/lib/features/chat/chat_screen.dart`
  (`ChatScreen`, `ChatScreenState`, `_ChatMessage`).
- Composer: `apps/flutter/lib/features/chat/chat_composer_controller.dart`
  (`ChatComposerController`, `ChatComposerAttachment`);
  drafts in `apps/flutter/lib/features/chat/composer_draft_store.dart`
  (`ComposerDraftStore`).
- Producer v1 suggestions:
  `apps/flutter/lib/features/chat/producer_suggestions.dart`
  (`ProducerChoice`, `compileProducerPrompt`, `buildProducerMessages`,
  `parseProducerChoices`, `generateProducerSuggestions`); panel state and
  triggers live in `ChatScreenState` (`_producer*`, `_handleComposerKey`).
- Display cleanup: `apps/flutter/lib/features/chat/chat_message_display.dart`
  (`stripMarkers`); archetype bubble style from `chat_archetype_style.dart`.
- Navigation shell: `apps/flutter/lib/navigation/navigation_shell.dart`
  (`NavigationShell`) - thin, seven destinations, no business logic; its
  `_loadCards` drains all `cards.list` pages (bounded `cardsListPage(limit: 200, cursor: nextCursor)` loop, `_cardReadGeneration` checked after every page) so persisted `activeCardId`/selection resolves against the full library, with page failure surfacing `_cardError`.
- Send/cancel/stream routing: [interaction pipelines](../airi-interaction-pipelines/SKILL.md).
- ACT/emotion marker grammar: [acting cue tokens](../airi-acting-cue-act-tokens/SKILL.md).

## Invariants

- Streaming lives in `ChatScreenState._onEvent`, not a feed controller:
  dedupe by bus `seq` + per-turn `index` in `_acceptTokenFrame`; frames
  before the `chat.send` ack binds their `message_id` are buffered via
  `_composer.bufferEarlyFrame` and replayed at apply time.
- Reconnect reconciliation is `_reconcileReconnectedTurn`: after regain,
  it re-reads `chat.history` (`chatHistoryPage`), pairs by row order
  (last user row must equal the sent text), and matches the following
  assistant row by its `id`.
- One open bubble per `message_id`: the open turn survives a socket drop;
  a later delta with the same id appends to it, a new id starts a new bubble.
- Finalized ids are remembered (`_finalizedMessageIds`); a history row id
  equal to the streamed id makes late replays drop before opening a bubble.
- `stripMarkers` is display-only: never mutate the raw accumulated turn,
  GenUI parsing needs it intact.
- Drafts are session-scoped via `ComposerDraftStore`; switching session
  must not leak another session's draft or attachments.
- Style keys come from session/persona, never message text or sender name.
- Chat character dropdown (`_loadContext` in `chat_screen.dart`) drains all
  `cards.list` pages (`cardsListPage(limit: 200, cursor: nextCursor)` while
  `truncated && nextCursor != null && items.isNotEmpty`, `_contextReadGeneration`
  checked between pages) so it exposes the full library, not the default-50
  first page; `sessionsList` stays concurrent and a page failure surfaces
  `_contextError`.

## Symptoms → first check

- Duplicate assistant bubbles after reconnect: open turn cleared on
  status change, or `_reconcileReconnectedTurn` appending instead of
  replacing the partial bubble.
- Lost final delta never appears: history read failed or last-user-row
  text mismatch in `_reconcileReconnectedTurn`.
- Turn wrongly closed on reconnect: history page empty/unreadable -
  reconciliation must leave a live turn open (Stop icon stays).
- Leaked `<|...|>` markers or literal `**`: `chat_message_display.dart`
  display path not applied, or fence balancing broke markdown parsing.
- Prose after an unterminated code fence swallowed: fence balancer in
  `chat_fence_balancer.dart` / markdown extension set.
- Draft in wrong session: `composer_draft_store.dart` keying.
- Stale tab content: `navigation_shell.dart` activation handler.
- Suggestion offered on a plain Enter that should have sent (or vice versa):
  suggest is checked before send in `_handleComposerKey`; the send and
  suggest double-Enter timestamps reset each other on trigger/send.
- Stale suggestion panel after send/session switch: `_producerGeneration`
  must be bumped by `_clearProducerPanel` on both paths; a late completion
  is dropped by generation + session-id guard.

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`flutter test test/chat_reconnect_stream_test.dart` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter`:

```bash
flutter test test/chat_reconnect_stream_test.dart test/chat_markdown_test.dart
flutter test test/producer_suggestions_test.dart test/chat_producer_test.dart test/chat_send_mode_test.dart test/chat_composer_context_test.dart
```

Expected: all pass. Reconnect behavior pinned there: a lost final delta
is reconciled from `chat.history` on reconnect (partial `Hello` replaced
by persisted `Hello world`, exactly one bubble, send icon restored);
same-id history merges only once across two reconnects; unreadable or
assistant-less history leaves the live turn open; a post-reconnect delta
with the same id appends to the open bubble while a new id starts its own.
Markdown behavior pinned there: `**bold**` renders bold with no literal
`**`; `<|ACTOR|>` plus markdown stream hides the marker, keeps GenUI
surface; stray/unterminated fences (including CRLF, blockquoted, and
backtick-in-info) keep trailing prose visible as a paragraph.
