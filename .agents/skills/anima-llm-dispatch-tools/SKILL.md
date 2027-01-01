---
name: anima-llm-dispatch-tools
description: >-
  Trace and change in-process Rune chat dispatch: exact provider selection, bounded streaming turns, structured completion, cancellation and explicit tool permission, plus model-tool advertisement, local permission gates, hosted search and bounded execution in the Rust runtime/core. Legacy gateway and wire behavior is comparison material only; distinguish real callable tools from card instructions, registry metadata and retired legacy transport.
---

# In-process LLM dispatch

The native application has one typed runtime, not a daemon/client protocol. Start
at `crates/anima-runtime/src/chat.rs`:

- `RuntimeHandle::send` validates a `ChatSendRequest`, rejects
  `tools_enabled`, persists ordinary user turns and a pending assistant row, and returns a
  stable session/message identity before generation.
- `accept` captures the card/persona and calls
  `crate::providers::selection(&services.core)`. A named `provider:instance`
  selection is exact; a missing or disabled row is stale and does not fall back
  to a sibling. An empty active model uses the selected row's configured model.
- `generate` calls `ChatService::send_accepted_message_with_attachments` with
  the selected `ProviderConfig`, model, cancellation flag, attachments and
  persona. `Turn::produced` publishes ordered invalidations and
  `Turn::finish` seals one terminal outcome after durable metadata is written.
  Stop is generation-fenced; it cannot finish a newer turn.
- `RuntimeHandle::turn` and `subscribe_turn` expose the authoritative snapshot;
  a view must refresh the snapshot after lag or resume instead of replaying
  deltas.

`crates/anima-core/src/chat.rs` remains the shared inference implementation
while the migration is in progress. Its `send_accepted_message_with_attachments`
path owns provider client construction, streaming, structured tool rounds and
hosted search. `crates/anima-llm/src/registry.rs` and `crates/anima-llm/src/lib.rs`
are the adapter registry and `ChatProvider`/`build_client` boundary. Do not put
selection policy, credentials or a second client registry in the Rune view.

## One-shot and structured completion

`crates/anima-core/src/chat.rs::ChatService::complete` is bounded and stateless:
it does not create a session, persist messages, accept client credentials, or
run model tools. `crates/anima-runtime/src/composer.rs::producer_request` builds
the producer's plain system/user messages and JSON schema with no provider or
model hint; `RuntimeHandle::suggest_replies` resolves the saved selection,
reads only the last six user/assistant rows, and returns safe parsed
`Suggestion`s. Keep provider identity and API keys inside the runtime.

When changing dispatch, preserve these invariants:

- active stored selection wins over ambient or row-order guesses; a stale
  exact selection returns a value-free missing-provider outcome;
- provider errors, credentials, endpoint text and model-owned diagnostics never
  reach `TurnSnapshot`, Rune accessibility text, logs or persisted metadata;
- stop targets the session and matching assistant id. A produced prefix can
  remain durable; an empty cancelled or failed row is removed. A trigger-only
  turn is not an ordinary new user message;
- `complete` clamps temperature to 0–2 and tokens to 1–8192 (default 1024),
  bounds the timeout to 1 ms–120 s (default 30 s), and requires a JSON object
  for structured output. Never expose unparsed provider text on failure;
- model tool use needs a separate explicit local permission surface. A request
  flag or card field is not authority.

The former `crates/anima-daemon/src/gateway.rs` actions and
`crates/anima-channel/src/wire.rs` envelopes are historical comparison only.
Do not add a local RPC, WebSocket, D-Bus verb, transport fallback or a second
selection implementation. See [`../../../AGENTS.md`](../../../AGENTS.md) and
[`anima-provider-system`](../anima-provider-system/SKILL.md) for
registry boundaries.

## Focused checks

Coordinator-owned examples (run from the repository root, after a behavior
change has a red test):

```text
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test composer
cargo test --locked -p anima-app --features ui-test --test providers
```

For provider registration or wire-adapter behavior, inspect the tests in
`crates/anima-llm/tests/` as comparison coverage; they do not authorize moving
transport code into the Rune app.

## Merged from anima-tool-registry-builtin-tools

## Tool authority and registration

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

### Card and parser boundaries

`crates/anima-runtime/src/chat.rs::card_persona` consults the card's
`generation.known.allowed_tools` to decide whether journal/sandbox **prompt
instructions** are included. `image_journal`, `text_journal` and `bash` strings
are not registered executors. An allowlist is a restriction, never a grant.

`crates/anima-core/src/tool_bridge.rs` is a historical pure/test-only argument
parser. `parse_bridge_arguments` is gated by `#[cfg(test)]`; it is not a
production registry, caller or transport. Keep executable argument parsing and
spec matching at the actual runtime/core tool boundary. Do not add a generic
JSON command bus, hidden IPC, daemon verb or Flutter fallback.

### Focused checks

```text
cargo test --locked -p anima-runtime --test chat persisted_peers_cards_and_user_text_cannot_authorize_model_tools
cargo test --locked -p anima-runtime --test integrations-legacy-d mcp_stdio_call_rejects_unknown_tool_and_non_object_arguments
cargo test --locked -p anima-runtime --test integrations stale_session_and_permission_identifiers_never_spawn_or_echo_secrets
```

Use temporary profiles and injected peers; live E2E is manual only. Legacy
`crates/anima-daemon/src/gateway.rs`/Flutter actions are comparison and
retirement evidence, not an implementation direction. Follow
[`../../../AGENTS.md`](../../../AGENTS.md),
[`anima-llm-dispatch-tools`](../anima-llm-dispatch-tools/SKILL.md) and
[`anima-mcp-acp-integration`](../anima-mcp-acp-integration/SKILL.md).

