# Transcript rendering: markup and scroll

## Sources

- `apps/flutter/lib/features/chat/chat_screen.dart` — `ChatScreen`/`ChatScreenState`: transcript list, `_messages`, `_scrollController`, `_loadOlderHistory()`, `_followBottomIfPinned(bool)`, `_onScroll()`.
- `apps/flutter/lib/features/chat/chat_message_display.dart` — `stripMarkers(String)`: display-time removal of `<|...|>` blocks and legacy ACT-family tags.
- `apps/flutter/lib/features/chat/chat_fence_balancer.dart` — `balanceChatCodeFences(String)`: display-only repair of unterminated Markdown code fences.
- `apps/flutter/test/chat_markdown_test.dart` — Markdown/fence/clipboard rendering behavior.
- `apps/flutter/test/chat_scroll_pinning_test.dart` — older-history prepend and live-tail scroll pinning.

## Markup pipeline (per bubble, in `ChatScreenState.build` itemBuilder)

1. Assistant text: `stripMarkers(m.text)` first; user text is passed through verbatim.
2. Both sides: `balanceChatCodeFences(...)` on the display string only.
3. Rendered with `MarkdownBody(data: displayed.isEmpty ? '…' : displayed, extensionSet: md.ExtensionSet.gitHubFlavored, imageBuilder: (_, __, alt) => Text(alt ?? ''))`.
4. Copy-source button writes `m.isUser ? m.text : stripMarkers(m.text)` — never the fence-balanced display string.

## Invariants

- `m.text` (raw accumulated turn) is never mutated by display cleanup: `_finishGenUiTurn`/GenUI rehydration sees the full raw turn. `stripMarkers` and `balanceChatCodeFences` are display-only.
- Synthetic fence closers inserted by `balanceChatCodeFences` must not leak into clipboard/storage: copy uses the un-balanced source (marker-stripped for assistant).
- Assistant Markdown is untrusted: `imageBuilder` must keep returning alt text only; never fetch remote images (IP leak/tracking) from model output.
- Empty-after-cleanup assistant text renders `…`, not a blank bubble.
- `balanceChatCodeFences` is pure/stateless (no Flutter/clock): normalizes `\r\n`/`\r`, closes unterminated fences right after their opener (same char, >= length, empty info, same blockquote depth), and clamps >2000 lines / >256 KiB to a bounded preview ending in `… (truncated)`. A single trailing newline is a terminator, not a content line.
- Marker grammar/hydration belongs to `airi-acting-cue-act-tokens`; streaming/frame reconciliation belongs to `airi-interaction-pipelines`. This file covers only what the bubble does with the resulting text.

## Scroll behavior

- Bottom-follow: `_isAtBottom` is sampled by `_onScroll()` (within `_bottomSlop` = 16.0 of `maxScrollExtent`) *before* the append/rebuild mutates geometry. `_followBottomIfPinned(pinned)` post-frame `jumpTo(maxScrollExtent)` only if still pinned; a user scroll away before the callback cancels the follow. Re-deriving pin state after growth is a bug: grown content makes everything look unpinned.
- Older-history prepend (`_loadOlderHistory()`): capture `oldExtent`/`oldOffset` before `setState` prepends the older page (oldest-first, ahead of existing); post-frame, `jumpTo(oldOffset + delta)` where `delta = maxScrollExtent - oldExtent`, so rows under the user's eyes do not shift.
- Prepend must stay correct while a live delta grows the tail during the in-flight page fetch: compensate by geometry delta, not by counting prepended rows/heights.
- Overlapping older pages (first row already shown) must not duplicate rows or jump the anchor.

## Symptoms -> first checks

- Prose after an unclosed ``` fence renders as code: check `balanceChatCodeFences` closer logic in `apps/flutter/lib/features/chat/chat_fence_balancer.dart` (`_closes`, `_parseFence`), not the MarkdownBody extension set.
- Raw `<|...|>` markers visible in a bubble: display path skipped `stripMarkers` (assistant only) — check the `displayed` computation; do not strip user text.
- Copied text contains a fence closer the model never wrote: clipboard path used `displayed` instead of the raw/stripMarkers source.
- View jumps to bottom while user is reading history: pin sampled after rebuild, or `_onScroll` listener not updating `_isAtBottom` before `_followBottomIfPinned`.
- View jumps after "Load older messages": prepend compensation missing/wrong sign — compare `oldOffset + delta` against measured extent growth.
- Remote image loads from assistant text: `imageBuilder` was replaced; restore alt-text-only rendering.

## Verification

From `apps/flutter`:

```
flutter test test/chat_markdown_test.dart test/chat_scroll_pinning_test.dart
```

Expected: all tests pass, including unterminated-fence balancing, marker stripping, copy-source fidelity, prepend anchor retention, and overlapping-page + live-tail pinning. These tests inject fakes (`apps/flutter/test/support/fakes.dart`); no daemon or network needed.
