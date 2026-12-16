---
name: airi-tool-registry-builtin-tools
description: >-
  Trace/debug daemon tool availability, built-in tool registration, MCP server
  tools in a chat turn, allowedTools gates, missing tools, tool-call loops.
  MCP config/transports use airi-mcp-integration; daemon verbs use
  airi-daemon-rpc; LLM dispatch use airi-llm-dispatch-gateway.
---

# AIRI Tool Registry & Builtin Tools

Rust daemon owns tool collection/execution; Flutter is sole renderer, sends no tool specs.

## Registered surfaces

- MCP chat tools: `collect_tool_specs` in `crates/anima-core/src/chat.rs` — enabled `settings/mcp` servers, `initialize_and_list`, qualified `server::tool` by `tool_spec_for` (`anima_mcp::TOOL_NAME_SEPARATOR`). Daemon-side only.
- Hosted search: `OPENROUTER_WEB_SEARCH_TOOL`/`openrouter_web_search_spec()` in `crates/anima-core/src/chat.rs` — provider-executed spec.
- `crates/anima-core/src/tool_bridge.rs` (`parse_bridge_arguments` retired in w7423, `#[cfg(test)]`-gated; prod parses via `parse_tool_arguments` in `chat.rs`): argument-string parsing seam only, no registry/caller. The former marker-recognition surface retired. Live recovery is `drain_tool_calls` in `chat.rs` (JSON-object calls when finish=`tool_calls` but no structured calls).
- Card-name strings are not tools: `text_journal`/`image_journal` appear in Flutter `allows()` instructions (`apps/flutter/lib/features/chat/chat_composer_controller.dart`) and a `chat.rs` test ACL; neither registers a callable spec.

## Turn flow and gates

1. `DaemonClient.chatSend` (`apps/flutter/lib/daemon_client/daemon_client.dart`) sends `sessionId/content/genUi/persona/attachments` only — never `toolsEnabled`.
2. `chat.send` (`crates/anima-daemon/src/gateway.rs`) reads `ChatSendRequest.tools_enabled` (`crates/anima-channel/src/wire.rs`), default `false`.
3. `TurnOptions.tools_enabled`: enabled+no override → `collect_tool_specs()`; disabled → empty specs. Internal `tools_override` is not a Flutter surface.
4. Loop: `WaitingOnTool`; `run_tool_call` matches advertised spec (unknown → `"tool error: unknown tool ..."` tool-text reply, never reaches a server); `split_tool_name` unqualifies; `MAX_TOOL_ROUNDS = 8`; cancel honoured.
5. Hosted search is independent of `toolsEnabled` (comment+code: advertised "even on a tools-disabled turn"): gates are `server_web_search_enabled` (`settings/model-favorites`), `is_openrouter_provider`, `web_search_tool_allowed()`. Returned hosted calls are stripped before `run_tool_call`.

## Card ACL

- Field: `extensions.airi.generation.known.allowedTools` (`allowed_tools`, `crates/anima-core/src/cards.rs`).
- Daemon: `web_search_tool_allowed()` requires `web_search` or `mcp_web_search`; absent/no allowlist → hosted search off. No per-tool filtering of MCP specs.
- Flutter: `allows()` in `chat_composer_controller.dart` gates `image_journal`/`text_journal` persona instructions (no allowlist or listed) and `bash` sandbox instruction (listed only). Instructions, not tools.

## MCP verbs (gates explicit)

Gateway `crates/anima-daemon/src/gateway.rs` registers `mcp.list_servers`, `mcp.tools_list`, `mcp.tools_call`, `mcp.config.get`, `mcp.config.set`, `mcp.status`, `mcp.test`.
`gated()` wraps mutating/executing verbs with per-call `require_actions()`: literal `true` for `"allowActions"` in `config.json` (fail-closed; missing/wrong type/invalid JSON refused), plus literal `true` for `"allowRemoteActions"` on non-loopback binds. `authToken` still gates the connection separately. `tools_list/tools_call/list_servers/test/config.set` are gated; `config.get`/`status` are plain `handler()`. Replies secret-free; `config.set` never echoes config.
Consumer: `apps/flutter/lib/features/modules/mcp_config_screen.dart`. `crates/anima-mcp/src/lib.rs`: one server per client, bare wire names; qualification lives in `chat.rs`.

## Pitfalls

- Configured MCP server advertises nothing until a caller sends `toolsEnabled: true`; Flutter does not, so no-tools-in-chat is expected. Do not "fix" by expecting text-emitted recovery to advertise specs.
- Hosted search works with `toolsEnabled` absent; do not gate it behind the MCP loop.
- Unknown/failed tool results are tool-text replies for model self-correction, not stream errors.
- MCP ≠ ACP: `crates/anima-acp/` agents register no MCP tools and vice versa.

## Verification

**Red→Green TDD:** any tool-registry bug fix or behavior change starts with the smallest failing scoped test (`cargo test -p anima-core --lib tools_enabled_flag_controls_tool_advertisement` red → minimal fix → same green; Dart anchor `apps/flutter/test/tdd/w197_mcp_config_screen_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- Cwd repo root: `cargo test -p anima-core --lib tools_enabled_flag_controls_tool_advertisement` — opt-in advertisement (single filter; other chat tests: `tools_are_not_advertised_by_default`, `tool_loop_stops_at_the_round_cap`, `hosted_call_is_not_routed_to_tool_executor`).
- Cwd repo root, both sides for wire changes: `cargo test -p anima-channel --test golden_fixtures` and cwd `apps/flutter`: `flutter test test/golden_fixtures_test.dart`.
- Cwd `apps/flutter`: `flutter test test/mcp_config_edit_test.dart test/e2e_mcp_tools_list_test.dart`.

## Peers

`airi-mcp-integration`, `airi-daemon-rpc`, `airi-llm-dispatch-gateway`, `airi-interaction-pipelines`, `airi-acp-integration`.
