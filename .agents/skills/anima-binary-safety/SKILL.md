---
name: anima-binary-safety
description: >-
  Protect bytes in Rune file pickers, local Rust chat and vision, card imports,
  vault ZIPs, media scrub and model caches. Diagnose truncation, duplicate
  encoding, malformed input, unsafe paths and authority leaks at file boundaries.
---

# Preserve bytes in the local app

Follow [AGENTS.md](../../../AGENTS.md). Keep bytes decoded between `apps/anima` and `crates/anima-runtime`. Use shared `anima_types` values, not a media envelope. Encode only where an existing file format or external provider requires it. Never log a document, audio sample, image, credential or encoded payload.

## Chat and vision

1. `apps/anima/src/chat/mod.rs::pick_images` pins the originating session. Explicit MIME wins; infer a case-insensitive extension only when absent. Read at most the per-file limit plus one byte so oversized input is rejected rather than silently truncated. Preview decoding is bounded and off the UI thread; a thumbnail is not the payload.
2. `crates/anima-types/src/media.rs` owns `AttachmentDescriptor.data: Arc<[u8]>`, `validate_chat_attachments` and `ChatSendRequest::validate`. Accept PNG/JPEG/WebP/GIF, at most four images, 128 KiB each, 384 KiB combined. Count filename/URL limits in UTF-8 **bytes** (256/2,048). `SavedDraft::add_files` validates the existing selection plus the new batch before replacing anything. `VisionDescribeRequest` separately requires nonempty input and permits up to 384 KiB.
3. `crates/anima-runtime/src/chat.rs::accept` normalizes MIME before storage and forwarding. `crates/anima-core/src/attachments.rs::persisted_metadata` preserves the legacy camelCase storage shape using padded standard base64: `[1,2,3,4]` becomes `AQIDBA==`. `crates/anima-core/src/chat.rs` describes images separately for grounding; a trigger-only retry must not resubmit them. Compare the original and decoded stored bytes in a disposable profile, not the encoded length.

## Files, archives and assets

- `apps/anima/src/library.rs::read_card` checks both advertised and actual lengths. Keep `CardImport::Png` binary; only JSON goes through UTF-8 parsing. A changed, empty or partially read file must not replace a saved record.
- `crates/anima-runtime/src/transfer.rs` bounds JSONL and vault bytes separately. `inspect_vault` checks manifest and actual members, rejects credential domains and duplicate/unsupported entries. Pass the same profile-bound `VaultImport` to `apply_vault` only after consent. Never include private rollback data. `scrub_media` can write a backup before extraction; a rewritten `airi-asset://` reference is neither portable image data nor permission to open a local file.
- `apps/anima/src/stage/mod.rs::resolve_asset` resolves local files in place. URL-backed models require an existing regular file under the profile's `model-cache`; `cache_key` is an identity mapping, not proof of authenticity. Surface an unavailable model rather than fetching it silently. Do not grant generated Markdown access to that cache.

Flutter picker encodings are historical comparison evidence, not a native transport. See [composer](../anima-chat-pipeline/references/composer.md) and [vault operations](../anima-data-persistence/SKILL.md).

## Focused coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat-legacy-f rejected_picked_images_keep_the_draft_and_existing_selection
cargo test --locked -p anima-runtime --test chat decoded_attachment_limits_reject_before_creating_any_state
cargo test --locked -p anima-runtime --test chat accepted_attachments_use_fail_soft_vision_and_trigger_only_keeps_user_count
```
