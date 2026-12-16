---
name: airi-acp-integration
description: >-
  Trace/debug ACP agent sessions: stdio client and registry, permission queue and allow/reject answers, streamed prompt updates, stale handles. MCP tool servers use airi-mcp-integration; daemon RPC gating uses airi-daemon-rpc; event delivery uses airi-daemon-events.
---

# ACP Integration

ACP = Agent Client Protocol. The daemon is the client, spawning an external agent binary over stdio JSON-RPC 2.0. Not MCP: `crates/anima-mcp/` talks to MCP tool servers (see `airi-mcp-integration`); ACP sends `mcpServers: []` in `session/new`.

## Anchors

- `crates/anima-acp/src/lib.rs` — implemented vs not-implemented methods; empty `clientCapabilities` (no `fs/*`/`terminal/*`).
- `crates/anima-acp/src/client.rs` — `AcpAgentClient`: `spawn`, `initialize`, `new_session`, `prompt_stream`, `cancel`, `permission_requests`, `answer_permission`.
- `crates/anima-acp/src/registry.rs` — `AcpClientRegistry`, `AcpAgentSpec`: spawn-once live clients by session id; `create_session`, `client_for`, `prompt_stream`, `cancel`, `answer_permission`, `take_permission_events`, `load_session`, `resume_session`, `close_session`, `delete_session`, `set_mode`, `set_config_option`.
- `crates/anima-acp/src/permission.rs` — pure `decide_permission`, `decide_prompt_decision`, `permission_result`.
- `crates/anima-acp/src/types.rs` — `PermissionPolicy`, `PromptDecision`, `PermissionRequest`; `crates/anima-acp/src/error.rs` — `AcpError` (`-32601`→`Unsupported`, `-32002`→`SessionNotFound`).
- `crates/anima-daemon/src/gateway.rs` — `acp_agent_spec`, `prompt_via_stream`, ACP verb block, permission drain thread in `renderer_handlers`.
- `crates/anima-daemon/src/events.rs` — `acp_permission`/`acp_update` publishing `AcpEventData` on `acp.event`.
- `apps/flutter/lib/features/modules/acp_status_screen.dart` — queue UI (`_pendingPermissions`, `_onPermissionEvent`, `_answerPermission`) and session-management section (`_loadSession`, `_resumeSession`, `_closeSession`, `_deleteSession`, `_applyMode`, `_applyConfig`, `_promptSession`).

## Gating and policy default

All ACP verbs except `acp.list_agents` use `gated(...)`/`require_actions`: live `allowActions` check, plus `allowRemoteActions` on a non-loopback bind; disabled verbs stay registered and reply `rpc_actions_disabled`. `acp.list_agents` uses plain ungated `handler` (read-only registry read) and masks secret-shaped argv values for equals (`--token=…`) and two-token (`--token`, `…`) forms via `mask_argv` (shared masker in `anima-core::providers`; exact `${VAR}` values pass through unmasked); it never returns `env`, and the raw `acp.json` registry file is untouched. `acp_agent_spec` defaults `permission_policy` to `auto-all`: only exact `prompt` or `auto-read` select otherwise — unknown/missing means `AutoAll`. Human approval requires explicitly sending `permission_policy: "prompt"` (the Flutter screen does, selector default `prompt`).

## Lifecycle (explicit verified behavior only)

`AcpClientRegistry::create_session` spawns once, `initialize`s (protocol `1`, empty `clientCapabilities`), sends `session/new`; handle stays live. `acp.run` = create + streamed prompt, does not close the agent. `acp.prompt`: absent/empty `sessionId` spawns a new session (needs `command`); a present non-empty id routes via `client_for`, and a stale/unknown id errors typed with no respawn and no fake success. Verified reuse-path detail: when a non-empty `session_id`/`sessionId` is present, only the session id plus prompt (`prompt`/`text`/`content`) are consulted to route to the live registry handle; spawn-only fields (`command`, `args`, `env`, `cwd`, `permission_policy`) are ignored on that path (they feed `acp_agent_spec` only when no session id is present). `acp.cancel` is registry-handle only: missing id errors, unknown id errors typed, payload `command`/`args` ignored — it never respawns. `acp.load_session`/`acp.resume_session` take `session_id` plus optional `cwd`, reply with the `acp_setup_reply` shape (`sessionId`, `updateCount`, `updates`, `modes`, `configOptions`), and republish each replayed update on the existing `acp.event` update path. `acp.close_session`/`acp.delete_session` are handle-only (unknown id errors typed, never respawn) and reply `{ok, sessionId, acknowledged, refusal}` — `acknowledged: false` carries the agent's refusal, it is not an RPC error. `acp.set_mode` takes `session_id` + `mode_id` and replies `{ok, sessionId, modeId}`; `acp.set_config_option` takes `session_id` + `config_id` + `value` (string id, bool toggle, or explicit typed object forwarded verbatim; absent value errors) and replies `{ok, sessionId, configId, configOptions}`. Sole spawn exception: `acp.list_sessions` spawns a throwaway client (`spawn`+`initialize`+`list_sessions`+`close`) to ask the agent directly. Streamed `session/update`s publish as `acp.event` `Update` frames via `prompt_via_stream`; the prompt RPC reply returns only after the turn ends, so a prompt-policy permission arrives as a separate event first.

## Permission queue and answer

Under `prompt`, `session/request_permission` enqueues a `PermissionRequest` with an opaque registry id and the agent stays blocked. The one-time `take_permission_events()` drain thread in `renderer_handlers` forwards each request to `publisher.acp_permission` → `acp.event` kind `permission`. `AcpStatusScreen._onPermissionEvent` appends to `_pendingPermissions` (deduped by `requestId`, empty ids dropped); `_pendingPermissionCard` disables Allow buttons unless an `allow_once` option is offered. `_answerPermission` → `DaemonClient.acpAnswerPermission` → `acp.answer_permission {request_id, decision}`; gateway accepts `allow_once|allow`, `allow_session|allow-session`, `reject|reject_once|deny`, maps to `PromptDecision`, registry resolves the pending request. On `ok` Flutter removes the card; on an RPC error containing `no pending permission request` it treats the card as already answered/timed out and removes it without an error banner.

Invariants (do not weaken): human AllowOnce/AllowSession select exactly `allow_once`; Reject selects exactly `reject_once` (`decide_prompt_decision`); missing single-use option or empty options → protocol `cancelled`; never pick `allow_always`/`reject_always`/first/last by position. `auto-read` allows read-like only (`kind == read` or title contains `read`, case-insensitive, `is_read_tool`) via `allow_once`, else `reject_once`/`cancelled`. `auto-all` alone may take first `allow_*` (else first option). `prompt` with full/gone queue fails closed (`reject_once` or `cancelled`), never hangs silently. `AllowSession` is a client-side per-session allowlist approximation, not a protocol grant.

## Flutter screen calls (actual, separate)

`AcpStatusScreen` calls: `acpListAgents`, `acpListSessions`, `acpRun` (passes `permissionPolicy`), `acpCreateSession` (same), `acpCancel`, subscription `onAcpPermission`, `acpAnswerPermission`, and the session-management wrappers `acpLoadSession`, `acpResumeSession`, `acpCloseSession`, `acpDeleteSession`, `acpSetMode`, `acpSetConfigOption` (all under the gated `acp.*` verbs; the screen sends no `cwd` for load/resume). Delete is behind an `AlertDialog` confirmation (nothing is sent on Cancel); close/delete refusals (`acknowledged == false`) are shown with the returned `refusal` text; lifecycle actions are disabled while disconnected or while any lifecycle request is in flight, and empty session/mode/config inputs plus non-boolean boolean-config values are rejected locally before any RPC. The screen now also calls `acpPrompt` (via `_promptSession`): the "Prompt session" button prompts the current session using the existing `_sessionId` + `_prompt` with no `command` sent, with its own busy/error/result state, disabled while prompting, while a lifecycle action is in flight, or while disconnected. Fresh "Run" still uses `acpRun`. The `acpPrompt` wrapper supports both reuse (optional `sessionId` → snake_case `session_id`, `command` omitted) and legacy spawn (optional `command`), and throws `ArgumentError` locally when both are absent.

## Verification (cwd noted)

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test -p anima-acp --test stdio_mock` for registry/policy, `flutter test test/acp_permission_queue_test.dart` for the queue UI) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- `cargo test -p anima-acp --test stdio_mock` (repo root) — mock-agent stdio tests; policy unit tests are module tests in `crates/anima-acp/src/permission.rs`.
- `cargo test -p anima-daemon acp` (repo root) — verb contracts + WS permission roundtrip in `gateway.rs` tests.
- `flutter test test/acp_permission_queue_test.dart test/e2e_acp_answer_permission_test.dart test/acp_lifecycle_screen_test.dart test/e2e_acp_lifecycle_test.dart test/e2e_acp_prompt_test.dart` (cwd `apps/flutter`).
- Shared wire/golden checks for `AcpEventData`/verb payload changes: `cargo test -p anima-channel --test golden_fixtures` (repo root) and `flutter test test/golden_fixtures_test.dart` (cwd `apps/flutter`). Change Rust publisher/handlers and Dart decoders together; run both sides.
