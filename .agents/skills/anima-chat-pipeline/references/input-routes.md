# Input routes into local chat

Begin in `apps/anima/src/chat/mod.rs`. Ask which explicit action the user took before inspecting the provider. Follow [AGENTS.md](../../../../AGENTS.md).

| Action | Native route | Expected effect |
| --- | --- | --- |
| Type, paste, recall, select suggestion or Reply | `TextEdit` → `poll` → `RuntimeHandle::set_draft` | Edit one session's draft, never submit implicitly. |
| Suggest | `suggest` → `crates/anima-runtime/src/composer.rs::suggest_replies` | One structured completion; no transcript insertion, tool permission or automatic send. |
| Dictate | `apps/anima/src/voice.rs::listen` → explicit mic permission → whole-utterance transcription → `finish_dictation` → `chat::dictated` | Edit only the unchanged target draft. The user reviews and sends it separately. |
| Add images | `pick_images` → `SavedDraft::add_files` | Validate decoded images and the combined selection for the originating draft. |
| Send | `composer_key` or `send` button → `send(s, false)` → `RuntimeHandle::send` | Save one user row; start an independently cancellable reply. |
| Try reply again | `chat-retry-reply` → `send(s, true)` | Reuse history without another user row or fresh image description. Leave the current draft intact. |

## Check the handoff

- Require a selected chat character and usable runtime. A blank ordinary request with no attachments is invalid; `crates/anima-types/src/media.rs::ChatSendRequest::validate` permits an image-only request. Do not copy an older gateway's blank-text rule.
- `Submission` pins the session and edit version before asynchronous work. A new chat creates a session tagged with its character. An admitted send clears only the submitted draft content; a failed admission leaves text and files available under their original key.
- Stop only draft-owned capture/permission on a real send or session switch. A stale voice ticket, changed session or changed draft cannot write into the new editor. Never start capture on loading the screen or automatically submit a final transcript.
- `crates/anima-runtime/src/chat.rs::accept` derives persona from the session character before falling back to the active card for unscoped sessions. Provider settings are resolved in the runtime, not a UI mirror. Keep credentials and private prompt contents out of diagnostics.

## Coordinator checks

```sh
cargo test --locked -p anima-app --features ui-test --test chat picker_cancel_and_invalid_image_preserve_draft_then_attachment_stays_with_its_session
cargo test --locked -p anima-runtime --test chat session_character_pins_persona_acting_acl_and_grounding_at_acceptance
cargo test --locked -p anima-runtime --test chat accepted_attachments_use_fail_soft_vision_and_trigger_only_keeps_user_count
```

See [composer behavior](../../anima-chat-pipeline/references/composer.md), [binary bounds](../../anima-binary-safety/SKILL.md) and [audio](../../anima-voice-pipeline/SKILL.md).
