---
name: airi-mcp-integration
description: >-
  Configure/debug daemon MCP (Model Context Protocol): anima-mcp stdio/HTTP clients, registry discovery, mcp.config/status/tools verbs, masked secrets, server::tool names, Flutter McpConfigScreen. Built-in/model tool registration uses airi-tool-registry-builtin-tools; ACP agents use airi-acp-integration.
---

# AIRI MCP Integration

## Trace

1. **Transport crate** — `crates/anima-mcp/src/lib.rs` exports `McpStdioClient::spawn` (child process, newline JSON-RPC, reader thread) and `McpHttpClient::connect` / `connect_with_auth` (streamable HTTP: JSON or SSE response, `Mcp-Session-Id` capture/resend, static bearer only). Shared: `initialize()` (protocol `2024-11-05`, then `notifications/initialized`), `tools_list()`, `tools_call()`; parsing in `crates/anima-mcp/src/jsonrpc.rs`, types in `crates/anima-mcp/src/types.rs` (`McpToolDescriptor`, `McpToolResult`, `TOOL_NAME_SEPARATOR = "::"`), errors in `crates/anima-mcp/src/error.rs` (`McpError`, 5s `DEFAULT_REQUEST_TIMEOUT` unless caller sets one). No OAuth, SSE resume, redirects, or server-initiated HTTP requests.
2. **Registry** — `list_registry_servers` in `crates/anima-mcp/src/registry.rs` (plus `DEFAULT_REGISTRY_BASE_URL`, `RegistryEntry`): blocking fetch of official registry, query/limit filtering.
3. **Config shape** — `McpServerSettings` / `McpSettings` in `crates/anima-core/src/settings.rs`, section `settings/mcp`, keyed by server name. Flat fully-defaulted: `transport` (`stdio` default, or `http`), `command`/`args`/`env`/`cwd`, `url`/`headers`, `token`, `enabled` (default true).
4. **Daemon verbs** — `renderer_handlers` in `crates/anima-daemon/src/gateway.rs` via `build_mcp_client` (`url` from `url`/`endpoint`/`server_url`; token from `bearer_token`/`token`/`auth_token`; stdio `command`/`cmd` + `args` + `parse_env`):
   - `mcp.config.get` (ungated read) and `mcp.status` (ungated): `CoreService::mcp_config_get` / `mcp_status` in `crates/anima-daemon/src/core.rs`. Masked config (`mask_mcp_config`/`mask_mcp_value`: `env`, `headers`, `token`, secret-shaped args -> `********`); status is enabled server names only, sorted. Distinct from `settings.get` with `section: "mcp"`: that generic verb is action-gated via `settings_section_requires_actions("mcp")` in `crates/anima-daemon/src/core.rs` (secret-bearing projection table) checked at `crates/anima-daemon/src/gateway.rs:1359`, then routes to the same masked `mcp_config_get` projection. Same masked payload, different gate.
   - `mcp.config.set`, `mcp.tools_list`, `mcp.tools_call`, `mcp.test`, `mcp.list_servers`: action-gated (`gated(...)` trust gate; reads above are not). `mcp.config.set` never echoes config (replies `{ok:true}`). `mcp.tools_call` is the registered name; tool from `tool`/`name`/`tool_name`, args from `arguments`/`args`. One-shot client per call: initialize -> list/call -> `close()`, under 30s `MCP_ACP_DEADLINE` via `with_mcp_acp_deadline`; each client timeout is `bounded_client_timeout` (payload `timeout` seconds, default 5s, capped at deadline remaining minus 3s margin). `mcp.test` returns count only (`toolCount`) with fixed error strings (never echoes command/URL).
5. **Chat tool bridge** — `crates/anima-core/src/chat.rs`: `ToolClient`/`ToolClientGuard` wrap both transports; enabled `settings/mcp` servers contribute `ToolSpec`s named `server::tool` (`tool_spec_for`); `split_tool_name` splits on first `::` (bare name = no server). Results rendered by `tool_result_text` (text blocks joined, structured appended as JSON, `tool error:` prefix). `crates/anima-core/src/tool_bridge.rs` is argument parsing only (`parse_bridge_arguments`) — no registry, verb, or MCP caller. Gate: tools are advertised/executed only when the turn sets `toolsEnabled` (`ChatSendRequest.tools_enabled`, default `false` at `crates/anima-daemon/src/gateway.rs:1818`); current Flutter `chatSend` in `apps/flutter/lib/daemon_client/daemon_client.dart:998` omits `toolsEnabled`, so MCP configuration alone does not advertise tools in chat today.
6. **Config editor** — `apps/flutter/lib/features/modules/mcp_config_screen.dart` (`McpConfigScreen`): daemon-only state via `mcp.config.get` + `mcp.status`; registry tab via `mcp.list_servers`; `_McpToolsDialog` via `mcp.tools_list` (transport target from masked config); `_McpEditDialog` writes `mcp.config.set`, secret fields write-only (blank = omitted from patch, never wipes stored credential).

## Invariants / pitfalls

- **Trust gate**: `require_actions` in `crates/anima-daemon/src/gateway.rs` re-reads `config.json` per call, fail-closed. `allowActions` must be literal JSON `true` (missing/wrong-type/invalid JSON denies). Loopback bind (`is_loopback_hostname`) needs no second flag; non-loopback bind additionally requires literal `allowRemoteActions: true`. Denial is `rpc_actions_disabled`; this is separate from `authToken` connection auth. Writes/executions (`mcp.config.set`, `mcp.tools_list`, `mcp.tools_call`, `mcp.test`, `mcp.list_servers`) are gated; `mcp.config.get`/`mcp.status` stay readable and secret-free (unlike `settings.get` section `mcp`, which is gated — see Trace 4). Do not add ungated mutating verbs.
- **Masking is daemon-side**: `settings.get` for section `mcp` also masks. Flutter renders masked view as-is; echoing `********` back is accepted (stored secret preserved — see `mcp_config_patch_preserves_stored_secrets` in `crates/anima-daemon/src/core.rs` tests). Never log/echo `env`/`headers`/`token`; HTTP client scrubs token from errors, `mcp.test` maps errors to fixed strings.
- **Daemon WS RPC, not D-Bus**: verbs ride the gateway WebSocket (`crates/anima-channel` wire, `apps/flutter/lib/daemon_client/`); `mcp.status` skips disabled servers. One-shot per call in gateway verbs (no persistent registry); chat path opens a fresh `ToolClientGuard` in `crates/anima-core/src/chat.rs` per server listing (`initialize_and_list`) and per tool execution (`initialize_and_call`), closed on guard drop.
- **MCP != ACP**: ACP spawns agent processes with sessions/permissions (`crates/anima-acp/`, `airi-acp-integration`); MCP is tool servers within a turn. Shared deadline helper name is not shared lifecycle.
- **Bare vs qualified names**: wire tool names inside `anima-mcp` are bare; `server::tool` qualification exists only at the LLM `ToolSpec` layer in `chat.rs`. Empty server/tool around `::` falls back to bare name.

## Verify

- Rust transports/registry, scoped per test target (cwd repo root): `cargo test -p anima-mcp --locked --test http_mock`, `--test http_auth`, `--test registry_mock`, `--test stdio_mock` — expect each target pass.
- Daemon wiring/secrets/gates: `cargo test -p anima-daemon --locked mcp_` (cwd repo root) — expect `mcp_config_verbs_round_trip_without_echoing_secrets`, `mcp_writes_are_action_gated_but_reads_are_not`, `mcp_config_patch_preserves_stored_secrets` pass (masked `********`, no secret echo, gate code `rpc_actions_disabled`).
- Flutter editor: `flutter test test/mcp_config_edit_test.dart test/e2e_mcp_tools_list_test.dart test/e2e_mcp_list_servers_test.dart` (cwd `apps/flutter`) — expect edit-save/cancel/reload-once and tools/registry listing pass.
- Shared wire checks: `cargo test -p anima-channel --test golden_fixtures` (cwd repo root) and `flutter test test/golden_fixtures_test.dart` (cwd `apps/flutter`) — expect both pass on the shared golden JSON. Wire changes: change Rust verb payload and Flutter consumer together; operation tests above plus both golden checks must pass on the new shape.

## Peers

- `airi-tool-registry-builtin-tools`: built-in tool surfaces and `tool_bridge` marker handling.
- `airi-acp-integration`: ACP agent spawn/sessions/permissions.
- `airi-daemon-rpc`, `airi-gateway-websocket-protocol`: gateway dispatch, gating, transport.
