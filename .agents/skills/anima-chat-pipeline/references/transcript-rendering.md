# Transcript rendering and source fidelity

`apps/anima/src/chat/mod.rs` owns Rune's `history`, `history_row`, `bubble`, `message_content` and `message_source`. Follow [AGENTS.md](../../../../AGENTS.md). Trace a single message ID from storage to its rendered and copied forms.

## What gets displayed

- `StoredMessage.content` and `TurnSnapshot.text` are raw. Prefer the matching live snapshot in the existing row; add a standalone live row only when it has text and its ID is not in history. Do not match by content or append the entire snapshot to a previous string.
- In `crates/anima-runtime/src/display.rs`, `message_preview` builds display from the bubble's one projected `Cow`: assistant markers were stripped once, user text stays literal, and source-action eligibility is decided before preview repair. It only balances or truncates; an empty projected preview, including a marker-only assistant message, shows an ellipsis. Do not add link launch, remote image loading or interactive task handlers to untrusted Markdown.
- Fence repair normalizes CRLF/CR for display. Match quote depth and delimiter kind, require a long enough closer with empty info. Bound previews to 2,000 lines or 256 × 1,024 UTF-16 units, at most 256 synthetic closers. Truncation must be visible and Unicode-safe.
- `chat-copy-{id}` uses Rune `Tx::copy` on `message_source`. Copy and Reply use the raw unbalanced source, never adding synthetic closers, ellipses or truncation, and revalidate eligibility on activation. Image-only or whitespace-only messages, and assistant messages containing only markers, expose neither action; swiping left leaves the draft and focus unchanged. Check the headless clipboard request, not the system clipboard.

## Generated surfaces

`completed` requires a complete assistant snapshot or stored `turnOutcome: complete`. In-progress, failed, cancelled and unsealed legacy rows never instantiate controls. `apps/anima/src/chat/surfaces.rs::render` consumes raw text before cleanup. `Turn::parse`, `validate_component` and `Budget` bound the no-asset catalog. Invalid or unsupported surfaces fall back to readable Markdown atomically. Never turn a button definition, image URI, Markdown link or `airi-asset://` string into a capability. For saved user images, trace the explicit preview from session, message ID, original attachment index and history revision. Read only bounded stored image data; a name, path or URL grants no access.

## Scroll and paging

`chat-history-{session}` keys scroll state; `virtual_rows` uses message IDs. `older` reads one `HistoryCursor` page; `prepend` drops overlap, `merge_latest` updates the newest suffix. `on_scroll_tail_gap_if(48.0, …)` controls `stick_bottom`; `chat-latest` explicitly returns to the tail. Inspect anchor stability during prepend plus concurrent growth manually; row counts alone do not prove it.

```sh
cargo test --locked -p anima-app --features ui-test --test chat copying_source_keeps_user_markers_and_omits_assistant_markers_and_rendered_fence_repairs
cargo test --locked -p anima-app --features ui-test --test chat more_than_sixty_four_deltas_and_repeated_refreshes_show_one_complete_tail_without_markers
cargo test --locked -p anima-runtime --test transcript_display
```
