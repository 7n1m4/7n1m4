---
name: airi-llm-dispatch-gateway
description: >-
  Trace/debug daemon LLM dispatch: distinguish llm.complete one-shot from
  chat.send streaming turns, provider-selection precedence, tool loops,
  structured JSON, timeouts, credential rejection. Prompt assembly uses
  airi-prompt-builder-engine; provider rows use airi-provider-core-registry.
---

# AIRI LLM Dispatch Gateway

Daemon `crates/anima-core/src/chat.rs` (`ChatService`) owns dispatch and
credential storage; Flutter may hold typed credentials transiently in a
settings form but never persists or sends them on chat/completion calls.
Wire types: `crates/anima-channel/src/wire.rs`. Gateway handlers:
`"chat.send"` / `"llm.complete"` arms in `crates/anima-daemon/src/gateway.rs`.

## Chat turn — `chat.send` (streaming, persisted, tool-capable)

- Gateway validates attachments/content, rejects daemon-owned `system`/`a2ui`
  keys (`chat.send: ... is daemon-owned`), creates session + per-turn cancel
  flag via `register_cancel`, then **before spawning** reads provider rows
  (`core.provider_rows()`) and `chat-provider` settings. It spawns the turn
  on bounded `chat_runtime()` (`CHAT_TURNS` semaphore) and only then returns
  the `ChatSendReply` ack — so early deltas can arrive before the ack.
- Selection is daemon-owned: client provider fields on `chat.send` are
  ignored. Inside the spawn, `resolve_provider_selection(env, rows,
  selection.active_provider, selection.active_model)` resolves the pair
  (empty selection → env / first-enabled); then
  `svc.send_message_with_attachments(...)` → `send_message_inner` → `run_stream`.
  A pump task relays only this session's `ChatEvent::Delta` as `token.delta`
  (zero-based indices); `MessageDone` becomes the terminal `complete` delta.
- Inside `send_message_inner`, card `generation.provider`/`model` overrides
  the resolved pair; config is never forwarded across providers.
- `run_stream_inner`: `resolve_client` → `stream_completion` loop. Tools only
  when `tools_enabled`; specs from `collect_tool_specs()` (`tool_bridge.rs`)
  or `tools_override`; capped at `MAX_TOOL_ROUNDS` (8).
- No resolution: user turn persisted (attachments kept), terminal `error`
  delta with ack's message id. On `Err`: pump stopped, terminal `error` marker.
- Cancel: `stream_completion` polls `STOP_POLL_INTERVAL`; cancelled round
  returns `Ok(None)`, in-flight partial text discarded. Completed-round
  content is kept, then non-empty content is persisted via `persist_assistant`
  *and emits `MessageDone`* even for stopped turns (source wins over the
  `chat.rs` module doc claiming otherwise); empty content persists nothing.

## One-shot completion — `llm.complete` (bounded, stateless, no tools)

- Entry: `ChatService::complete`; gateway validates ≤64 messages, ≤256 KiB,
  roles system/user/assistant, schema object ≤16 KiB, `responseFormat`
  text|json. No session/persona/grounding/tools/images/persistence.
- Selection precedence: explicit `providerId`/`model` hints > `chat-provider`
  settings (missing provider; model only if still empty) >
  `resolve_provider(env, rows)` first-enabled. Matched row supplies config;
  `model` defaults to `resolved_config.model`. Empty → `no provider configured`.
- Client credentials (`apiKey`/`baseUrl` twins) rejected:
  `llm.complete: client-supplied credentials are not accepted`.
- Daemon bounds: `max_tokens` 1024 clamped 1..=8192, `temperature` 0..2
  (non-finite dropped), timeout 30 s clamped ≤120 s (zero → 1 ms), reply ≤256 KiB.
- Structured mode (`json` or `schema`): appends one-object instruction,
  parses via `parse_json_object`; failure errors without leaking raw text.
  Timeout: `llm.complete: completion timed out after {timeout:?}`.
- First feature caller: Producer v1 suggestions
  (`apps/flutter/lib/features/chat/producer_suggestions.dart`) — plain-mode
  system+user messages, structured `options[{title,message}]` schema,
  `responseFormat: 'json'`, 30 s timeout, and no `providerId`/`model` hints
  (daemon `chat-provider` settings resolve the pair). Chat UI owns trigger
  state; see [chatbox composer](../airi-desktop-chatbox/references/composer.md).

## Provider clients

`crates/anima-llm/src/lib.rs`/`registry.rs`; wires `client_openai.rs`,
`client_anthropic.rs`, `client_gemini.rs`; SSE `sse.rs`. `llama-cpp-local`
intercepted in `resolve_provider` before registry (see
`airi-local-inference-engines`; rows: `airi-provider-core-registry`).

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-llm --test mock_provider` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From repo root: `cargo test -p anima-llm --test mock_provider` — spin-up mock
server asserting streamed deltas, finish reasons, `[DONE]`, model parsing.
From `apps/flutter`: `flutter test test/e2e_llm_complete_test.dart` — real
`DaemonClient` `llm.complete` roundtrip over `ScriptedTransport`, expecting
text + resolved provider/model echoes.
