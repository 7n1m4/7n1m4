---
name: airi-tool-registry-builtin-tools
description: >-
  Trace model-tool advertisement, local permission gates, hosted search and
  bounded execution in the Rust runtime/core; distinguish real callable tools
  from card instructions, registry metadata and retired legacy transport.
---

# Tool authority and registration

The Rune application is one local Rust process. Start at
`crates/anima-runtime/src/chat.rs::RuntimeHandle::submit`: a `ChatSendRequest`
with `tools_enabled` and no reviewed `ToolGrant` is rejected with
`TurnError::PermissionRequired`. Only `send_for_character_with_tools` admits
tools, and only the `server::tool` names that grant lists reach
`send_accepted_message_with_attachments`' allowlist. A request boolean, saved
peer, card field, generated widget or model output is not local execution
authority. Do not widen that guard to make a legacy tool appear.

`apps/anima/src/chat/tools.rs` owns the per-turn Rune control: tools start off,
the switch discovers tools of peers explicitly started in Integrations, and a
checked set is sent once. Revoking the switch, switching conversation or the
send itself clears the grant; nothing is persisted.

The shared inference implementation remains in `crates/anima-core/src/chat.rs`:

- `collect_tool_specs` is the catalog/advertisement seam for explicitly enabled
  MCP servers; qualified names use the shared `server::tool` spelling;
- the turn's allowlist intersects that catalog: a reviewed name no enabled
  server advertises fails the turn instead of quietly narrowing it;
- `run_tool_call` checks advertised specs before dispatch and rejects unknown
  names rather than forwarding arbitrary model text;
- `MAX_TOOL_ROUNDS` bounds the tool loop and cancellation remains active;
- hosted search is provider-executed, separate from MCP execution.
  `server_web_search_enabled`, `is_openrouter_provider` and
  `web_search_tool_allowed` must all agree; hosted calls must not be routed to a
  local executor.

`crates/anima-runtime/src/provider_tools.rs::ProviderCapabilities::tools`
reports adapter ability only. It never grants a model a tool, starts a server,
or substitutes for a user confirmation. `crates/anima-runtime/src/integrations.rs`
owns explicit external MCP/ACP program lifetimes: `mcp_start` consumes a
single-use `StartConsent`; `mcp_tools` and `mcp_call` operate only on a running
peer. `apps/anima/src/integrations.rs::prepare_tool` requires an object-shaped
argument draft and a `Confirmation::Call` before the typed `mcp_call` action.
This manual browser is not a model-tool permission path.

## Card and parser boundaries

`crates/anima-runtime/src/chat.rs::card_persona` consults the card's
`generation.known.allowed_tools` to decide whether journal/sandbox **prompt
instructions** are included. `image_journal`, `text_journal` and `bash` strings
are not registered executors. An allowlist is a restriction, never a grant.

`crates/anima-core/src/tool_bridge.rs` is a historical pure/test-only argument
parser. `parse_bridge_arguments` is gated by `#[cfg(test)]`; it is not a
production registry, caller or transport. Keep executable argument parsing and
spec matching at the actual runtime/core tool boundary. Do not add a generic
JSON command bus, hidden IPC, daemon verb or Flutter fallback.

## Focused checks

```text
cargo test --locked -p anima-runtime --test chat persisted_peers_cards_and_user_text_cannot_authorize_model_tools
cargo test --locked -p anima-runtime --test integrations-legacy-d mcp_stdio_call_rejects_unknown_tool_and_non_object_arguments
cargo test --locked -p anima-runtime --test integrations stale_session_and_permission_identifiers_never_spawn_or_echo_secrets
```

Use temporary profiles and injected peers; live E2E is manual only. Legacy
`crates/anima-daemon/src/gateway.rs`/Flutter actions are comparison and
retirement evidence, not an implementation direction. Follow
[`../../../AGENTS.md`](../../../AGENTS.md),
[`airi-llm-dispatch-gateway`](../airi-llm-dispatch-gateway/SKILL.md) and
[`airi-mcp-integration`](../airi-mcp-integration/SKILL.md).
