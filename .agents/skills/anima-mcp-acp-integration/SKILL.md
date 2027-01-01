---
name: anima-mcp-acp-integration
description: >-
  Configure and debug Rune MCP servers through anima-runtime (write-only peer edits, explicit start consent, HTTPS and loopback rules, discovery, confirmed tool calls) and trace Rune ACP agent starts, local session handles, prompt cancellation and one-time permission cards to an external stdio agent. Separate saved servers and launch settings from model authority, consent and missing lifecycle actions.
---

# User-run MCP tools

`apps/anima/src/integrations.rs` owns the Rune editor, dialogs and tool browser. `crates/anima-runtime/src/integrations.rs` owns the profile's configuration, workers and typed results. Only external MCP servers speak MCP; there is no Anima transport to provision. Follow [AGENTS.md](../../../AGENTS.md); for agent permissions use [ACP](../anima-mcp-acp-integration/SKILL.md).

## Follow one server

1. **Save, not start.** `peer_list` → `PeerForm::prepare` → `save_mcp` patches one name in `settings/mcp`, decoded with `McpServerSettings` from `crates/anima-core/src/settings.rs`. Add must not overwrite a listed name. Edit keeps the exact saved key. `mcp_peers` returns `PeerView`, never launch material. `enabled` means eligible, not running. Distinguish a failed read from an empty list.
2. **Keep private fields private.** The secure editor starts blank. `take_secret` treats blank or masked text as `SecretUpdate::Keep`; replacement and explicit removal are `Set` and `Clear`. Omitted argv, environment and header collections preserve stored values; explicit empty collections clear them. Arguments are one per line, assignments split at the first `=`. Never rehydrate credentials, log peer errors or copy private config into a model prompt.
3. **Validate before use.** `validate_mcp_target` checks both `save_mcp` and `mcp_start`. Stdio needs a command. Web services require HTTPS except HTTP on `localhost`, `127.0.0.1` or `[::1]` for a user-run local server. An old insecure entry stays readable for repair; never rewrite it or silently start it. `crates/anima-mcp/src/http.rs` disables redirects, validates headers and gives the static bearer token precedence over a custom Authorization header.
4. **Confirm locally.** `request_start` opens a dialog; only `confirm` mints the single-use 30-second `StartConsent` for that profile, peer, revision and generation. `run_mcp` initializes one client on a blocking worker. `McpClient::open` uses `spawn_with_cwd` (not available on Android/iOS) or `connect_with_auth_and_headers`. An absent binary, denied connection or unsupported request is not a successful start. `mcp_stop` awaits teardown; edits invalidate old starts.
5. **Discover, then confirm each call.** `discover_tools` → `mcp_tools` populates the running peer's tool map. `prepare_tool` requires JSON object arguments; `Confirmation::Call` → `mcp_call` accepts only a discovered name. Check `ToolBrowser.generation` on late results. `Sensitive` scrubs configured values from text and structured output before display. `McpCallView.is_error` means a tool refusal, distinct from transport failure. Do not treat discovery as permission to call.
   `PeerView.discovered_tools` counts admitted names from the latest manual Browse in this session, not the server’s advertised inventory. Unknown differs from zero. A malformed list may yield no usable names; a stopped or replaced session cannot supply a count. Setup reads these results without starting a peer.

## Scope and checks

`crates/anima-runtime/src/chat.rs` rejects `tools_enabled` without local model-tool authority. A saved server, card allowlist or interactive start does not authorize model calls. The external client uses bare names, not chat's `server::tool` convention.

`apps/flutter/lib/features/modules/mcp_config_screen.dart` is the comparison for `_loadRegistry`, `_test` and dialog behavior. `crates/anima-mcp/src/registry.rs::list_registry_servers` exists, but Rune has no typed public-registry search or dedicated one-shot test operation. Browsing a started peer is not registry search. Do not add a gateway fallback.

Coordinator checks (no installed server or network needed):

- `cargo test --locked -p anima-app --features ui-test --test integrations`
- `cargo test --locked -p anima-runtime --test integrations-legacy-b mcp_`
- `cargo test --locked -p anima-runtime --test chat persisted_peers_cards_and_user_text_cannot_authorize_model_tools`

## Merged from anima-acp-integration

## ACP agents in Rune

Start in `apps/anima/src/integrations.rs` (`Page::Acp`, `acp_view`, `permissions_view`) and follow the direct `RuntimeHandle` calls in `crates/anima-runtime/src/integrations.rs`. ACP is an optional third-party program, not an Anima service. For tool servers use [MCP](../anima-mcp-acp-integration/SKILL.md). Follow [AGENTS.md](../../../AGENTS.md) for ownership and checks.

### Start, prompt, stop

1. `refresh` reads `acp_peers`, `acp_sessions` and `acp_permissions` without launching anything. The profile's `data/acp.json` has an `agents` object. A missing file is empty; a malformed registry is a storage error. Non-object and commandless rows are not runnable agents. `save_acp` patches one entry atomically, preserves omitted private fields and writes `permissionPolicy: prompt`.
2. Only the local Start confirmation calls `confirm_integration_start` and then `acp_start`. `StartConsent` is single-use, valid for 30 seconds and bound to the profile, kind, name and revision. Edits and stops revoke it. Android/iOS cannot start stdio agents. Never print commands, environment, agent IDs or peer errors to diagnose a failed start.
3. `run_acp` sets `PermissionPolicy::Prompt` before `initialize` and `new_session`. `crates/anima-acp/src/client.rs` advertises neither filesystem nor terminal capabilities and passes an empty MCP list. The UI receives an app-issued `AcpSessionView.id`, not the external session ID. `prompt_session` → `acp_prompt` uses that live handle only: blank input is invalid, a busy session cannot overlap prompts, and stale handles must not respawn.
4. `prompt_acp` collects agent text chunks, scrubs private values and returns the final text to the requesting session only. `acp_cancel` interrupts the caller; dropping an unfinished `PromptTurn` also cancels its generation. Do not submit a replacement while the worker drains. Pending and late permissions are denied until the remote turn ends; without a terminal response the worker retires the session after two seconds. `acp_stop` waits for worker teardown. Removing the saved peer is a distinct confirmed action, not deletion of the agent's history.

### A prompt appears stuck

- `AgentHandle::drain_permissions` matches the remote session and active prompt. `PermissionInbox` holds at most eight requests per agent, with local opaque IDs. Check the 60-second permission deadline separately from the 300-second prompt deadline. A racing late answer must leave the request ID for `expire` to reject; the external agent may be waiting for that denial.
- `poll` reads snapshots while a prompt or card is outstanding. `PermissionQueue::replace` deduplicates IDs and preserves in-flight cards. `answer_permission` fences stale reads and completions per request. Show the owning peer/session and scrubbed title or name, never `rawInput`. Expiry removes the card with an explanation; one failed answer must not block another card.
- `acp_answer` accepts only `AllowOnce` or `Reject`. Match the first exact `allow_once` with a usable ID; no permanent, positional, automatic or session grant. `crates/anima-acp/src/permission.rs` maps rejection to `reject_once` or protocol cancellation. A saved policy is not authority.

**Comparison gap:** `apps/flutter/lib/features/modules/acp_status_screen.dart` has `_onUpdateEvent` (newest 20), `_listSessions`, load/resume, close/delete acknowledgement and refusal, mode and config actions. `AcpAgentClient` has those lifecycle methods, but Rune's `acp_sessions` lists only live local handles and `AgentCommand` carries prompts/answers, not these operations or recent-update history. Do not claim parity or route through the old gateway.

Coordinator checks with disposable profiles and test-owned agents only:

- `cargo test --locked -p anima-app --features ui-test --test integrations stale_agent_session`
- `cargo test --locked -p anima-runtime --test integrations-legacy-b acp_`
- `cargo test --locked -p anima-runtime --lib integrations::tests`

