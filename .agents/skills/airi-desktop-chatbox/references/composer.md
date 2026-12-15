# Composer: draft and context ownership

## Ownership split

- Draft and send state: `apps/flutter/lib/features/chat/chat_composer_controller.dart`, `ChatComposerController`. Owns `input`, `attachments`, `isComposing`/`canStop`, `error`, sent-text recall (in-memory only, max 50).
- Draft persistence: `apps/flutter/lib/features/chat/composer_draft_store.dart`, `ComposerDraftStore`. Client-local only; never sent to the daemon, no daemon verb, no cross-window channel.
- Context settings: daemon-owned. Controller only mirrors `settingsGet('chat')`, `settingsGet('chat-provider')`, `settingsGet('cards')`, and `cardsGet(id)`; it never writes selection back.
- Transcript, token reconciliation, GenUI rehydration: the chat view, not the composer. Cancel/speech semantics: [interaction pipelines](../../airi-interaction-pipelines/SKILL.md); prompt assembly in daemon: [prompt builder](../../airi-prompt-builder-engine/SKILL.md); dispatch: [LLM gateway](../../airi-llm-dispatch-gateway/SKILL.md).

## Draft rules

1. Key is session id; empty key `''` holds text typed before a session exists (`_draftKey`).
2. Listener `_onDraftChanged` writes every edit; `_restoring` suppresses it during controller writes (restore, session switch, failure restore) so they are not filed as new drafts.
3. `sessionId` setter parks outgoing text under the old key before clearing, then `restoreDraft()` for the new session. Never let the listener file old text under the incoming session.
4. `restoreDraft()` never overwrites typed text: bails if disposed, `_sending`, field non-empty, draft empty, or session changed during `ready()`.
5. Store: one shared process-wide instance unless `storageDirectory` injected (tests). File `composer_drafts.json`, atomic `.tmp` + rename, 200ms coalesced writes (`persistDelay`), `flush()` on dispose. Missing platform channel degrades to memory.
6. Writes before load finishes go to `_pending` and replay after disk read, so a clear cannot be revived from file. Empty text in `write()` removes the entry: that is how a committed send clears a draft.
7. Symptom: draft appears in wrong session after switch, or reappears after send. Check `_restoring`, parked write in `sessionId` setter, and the pinned `draftKey` in `handleSend()`.

## Context rules

- `loadContextSettings()` loads `chat` settings into `contextSettings`; `sendMode` mirrors daemon setting, falling back to `'enter'` for missing/unknown values (`validSendModes`: `enter`, `ctrl-enter`, `double-enter`). Generation guard `_settingsGeneration` and `_sendSerial` drop stale loads after a send starts.
- `_refreshActiveSelection()` mirrors daemon-owned `activeProvider`/`activeModel` from `settingsGet('chat-provider')`; failures keep the last mirror and the daemon still resolves on send. Empty provider/model means automatic/default.
- `_refreshPersona(serial)` runs per send before dispatch: reads `settingsGet('cards')` for `activeCardId`, fetches `cardsGet(id)` only when the id changed (`_personaCardId` cache), derives sections via `personaFromCardDocument()` (card-owned sections only; tool allowlist gates `image_journal`/`text_journal`/`bash` in `extensions.airi.generation.known.allowedTools`).
- No-id, no-card, or read failure clears persona to `null`: legacy text-only `chat.send` payload, no `persona` field. A card yielding no sections still caches its id so it is not re-read every send.
- Provider/model are never sent by the composer: `chatSend` carries session, content, `genUi`, `persona`, attachments only. The daemon reads its own `chat-provider` selection at send time, so the mirror (`activeProvider`/`activeModel`) is display/state only; a stale mirror cannot put a stale provider on the wire. Symptom: wrong provider used after switching. Check daemon selection (`settingsGet('chat-provider')`), not the composer mirror.
- Persona cache: `_personaCardId` stays non-null even when `_persona` is null (card yielded no sections), so that card is not re-read every send. It invalidates only when `settingsGet('cards')` returns a different id; no-id and card-read failures clear both fields. Symptom: stale persona after card switch. Check `_ownsPreparation(serial)` gating on the per-send `settingsGet('cards')` read and the `_personaCardId` comparison.

## Send, attachments, Stop

- `handleSend()`: refuses while `_sending`, empty text with no valid attachments, or disconnected (`_client.snapshot.isConnected`). Pins `draftKey`, `sendSessionId`, `sendGeneration`, `sendSerial` before any await. Note the mismatch: the composer allows empty text when attachments exist, but the gateway rejects ordinary sends with blank content even with images (`crates/anima-daemon/src/gateway.rs` `chat.send`: `content.trim().is_empty() && !trigger_only` -> `"empty content"`), so an image-only send acks nothing and `_fail` restores the draft.
- Order: `_refreshActiveSelection()` then `_refreshPersona()` (both gated by `_ownsPreparation`), then commit: clear field (or clear pinned draft if session switched), fire `onMessageCommitted` only if generation unchanged, then `chatSend(sessionId, content: text, genUi: true, persona, attachments)`.
- Failure (`_fail`): restores draft text and files it under the pinned key, never under the session now on screen; attachments stay queued. Successful ack binds `_activeTurnId` and `_flushEarlyFrames(mid)`; attachments clear only after ack.
- Attachments: `_buildAttachmentPayload()` refuses (no truncation, draft intact) non-image/no-bytes, non-allowlisted MIME, >4 files, >128KiB each, >384KiB total, filename >256 UTF-8 bytes, URL >2048 UTF-8 bytes. Matches daemon bounds in `crates/anima-daemon/src/gateway.rs` (`CHAT_ATTACHMENT_MAX_COUNT`=4, `CHAT_ATTACHMENT_MAX_BYTES`=128KiB, `CHAT_ATTACHMENT_MAX_TOTAL_BYTES`=3x, `CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES`=256, `CHAT_ATTACHMENT_MAX_URL_BYTES`=2048, `validate_chat_attachments`). Composer always sends `url` (non-null `ChatComposerAttachment.url`); gateway treats `url`/`fileName` as optional (`is_some_and` length checks), so a missing URL passes daemon validation but is not producible from the composer. `fileName` is omitted from the payload when null.
- Stop: `stopGeneration()` calls `chat.cancel` on `_activeSendSessionId` (pinned, survives session switch); during `_preparing` it just invalidates the send. Serial check after the await prevents a late cancel ack unlocking a newer turn. `finishTurn({turnId})` only releases the lock for the owning turn.

## Producer v1 suggestions (plain mode)

- Generator: `producer_suggestions.dart`. System template is the verbatim Vue
  `DEFAULT_SYSTEM_PROMPT_TEMPLATE`; `compileProducerPrompt` substitutes
  `{count}`/`{characterName}`/`{guidance}`/`{lengthRule}` in Vue order.
  History sanitize order is exact: `<|ACT:[^>]*|>` → space, `<|[^>]+|>` →
  space, `[...]` → space, `\r` → space, collapse `\s+`, trim. Plain build is
  system + one user message over the last 6 user/assistant entries
  (`User` / character-name speakers). Defaults are constants: count=2,
  contextDepth=6, shortReplies=true. No settings section, no cache-aligned
  mode.
- Wire: `DaemonClient.llmComplete` with structured schema (required
  `options[{title,message}]`), `responseFormat: 'json'`, `timeoutMs: 30000`.
  Flutter sends no `providerId`/`model` hints and never pre-blocks on the
  `activeProvider`/`activeModel` mirror — the daemon resolves from its own
  `chat-provider` settings; failures show the fixed safe error and keep the
  draft. Character name resolves best-effort from
  `settingsGet('cards')` (`activeCardId`/`active_card_id`) + `cardsGet(id)`
  (top-level `name` or `data.name`), falling back to `Companion`.
- Response: structured `json` map preferred, `jsonDecode(text)` fallback only
  when `json` is null/non-map; invalid/blank options skipped, trimmed, capped
  at count; empty result throws the fixed `ProducerException`.
- Triggers (manual only): `ChatComposerController.suggestMode` mirrors
  `sendMode` (valid `enter|ctrl-enter|double-enter|disabled`, default
  `double-enter`). `_handleComposerKey` checks suggest before send: Shift+Enter
  is always newline, IME-composing Enter and `KeyRepeatEvent` are ignored;
  `enter` consumes plain Enter, `ctrl-enter` consumes Ctrl/Meta+Enter,
  `double-enter` consumes the second plain Enter within 350 ms (first Enter
  records the suggest timestamp and falls through to send handling).
  Keyboard suggest with an empty draft is a consumed no-op. The wand button
  (`chat-producer-button`, `Icons.auto_awesome`) toggles: panel visible →
  dismiss; otherwise generate (empty draft generates without guidance).
- Panel state (`ChatScreenState._producer*`): loading/choices/error above the
  composer; choice tap fills the draft (never auto-sends) and the panel stays
  until send/dismiss. The draft is untouched while generating and cleared on
  success only when it was the non-empty guidance source and still matches
  the request snapshot. Retry reuses the last guidance with fresh
  transcript/name. `_producerGeneration` + session-id guard drop late
  completions; send start and session switch (`_resetTranscript`) clear the
  panel and invalidate in-flight requests. A suggest trigger resets the send
  double-Enter timestamp; a send start resets the suggest timestamp.
  Deferred by design: cache-aligned mode, guidance modal, TTS, auto-suggest,
  auto-send, per-card template editor.

## Verification

From `apps/flutter`: `flutter test test/chat_composer_context_test.dart` passes, covering context-settings load, persona cache/selection flip, image attachment wire within bounds, and audio/oversized refusal with draft intact. Producer coverage: `flutter test test/producer_suggestions_test.dart test/chat_producer_test.dart` (prompt compile, sanitize, message build, parse/cap, character fallback; keyboard modes at 349/351 ms, wand payload without provider hints, draft preservation, retry/dismiss/send/session clearing).

Manual invariants: type draft, switch session and back (draft per session); toggle provider/card then send (persona on the `chat.send` payload reflects the new card; provider/model are daemon-resolved, never sent by the composer); image-only send (expect daemon `"empty content"` rejection and draft restore); fail a send (text restored under original session); Stop during preparation and during streaming, then resend (no stale lock, no duplicated bubble).
