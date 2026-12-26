---
name: airi-mcp-integration
description: >-
  Configure and debug Rune MCP servers through anima-runtime: write-only peer
  edits, explicit start consent, HTTPS and loopback rules, discovery and
  confirmed tool calls. Separate saved servers from model authority and ACP.
---

# User-run MCP tools

`apps/anima/src/integrations.rs` owns the Rune editor, dialogs and tool browser. `crates/anima-runtime/src/integrations.rs` owns the profile's configuration, workers and typed results. Only external MCP servers speak MCP; there is no Anima transport to provision. Follow [AGENTS.md](../../../AGENTS.md); for agent permissions use [ACP](../airi-acp-integration/SKILL.md).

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
