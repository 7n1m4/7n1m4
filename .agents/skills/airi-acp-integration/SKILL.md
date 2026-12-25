---
name: airi-acp-integration
description: >-
  Trace Rune ACP agent starts, local session handles, prompt cancellation and
  one-time permission cards through anima-runtime to an external stdio agent.
  Distinguish saved launch settings from consent and missing lifecycle actions.
---

# ACP agents in Rune

Start in `apps/anima/src/integrations.rs` (`Page::Acp`, `acp_view`, `permissions_view`) and follow the direct `RuntimeHandle` calls in `crates/anima-runtime/src/integrations.rs`. ACP is an optional third-party program, not an Anima service. For tool servers use [MCP](../airi-mcp-integration/SKILL.md). Follow [AGENTS.md](../../../AGENTS.md) for ownership and checks.

## Start, prompt, stop

1. `refresh` reads `acp_peers`, `acp_sessions` and `acp_permissions` without launching anything. The profile's `data/acp.json` has an `agents` object. A missing file is empty; a malformed registry is a storage error. Non-object and commandless rows are not runnable agents. `save_acp` patches one entry atomically, preserves omitted private fields and writes `permissionPolicy: prompt`.
2. Only the local Start confirmation calls `confirm_integration_start` and then `acp_start`. `StartConsent` is single-use, valid for 30 seconds and bound to the profile, kind, name and revision. Edits and stops revoke it. Android/iOS cannot start stdio agents. Never print commands, environment, agent IDs or peer errors to diagnose a failed start.
3. `run_acp` sets `PermissionPolicy::Prompt` before `initialize` and `new_session`. `crates/anima-acp/src/client.rs` advertises neither filesystem nor terminal capabilities and passes an empty MCP list. The UI receives an app-issued `AcpSessionView.id`, not the external session ID. `prompt_session` → `acp_prompt` uses that live handle only: blank input is invalid, a busy session cannot overlap prompts, and stale handles must not respawn.
4. `prompt_acp` collects agent text chunks, scrubs private values and returns the final text to the requesting session only. `acp_cancel` interrupts the caller; dropping an unfinished `PromptTurn` also cancels its generation. Do not submit a replacement while the worker drains. Pending and late permissions are denied until the remote turn ends; without a terminal response the worker retires the session after two seconds. `acp_stop` waits for worker teardown. Removing the saved peer is a distinct confirmed action, not deletion of the agent's history.

## A prompt appears stuck

- `AgentHandle::drain_permissions` matches the remote session and active prompt. `PermissionInbox` holds at most eight requests per agent, with local opaque IDs. Check the 60-second permission deadline separately from the 300-second prompt deadline. A racing late answer must leave the request ID for `expire` to reject; the external agent may be waiting for that denial.
- `poll` reads snapshots while a prompt or card is outstanding. `PermissionQueue::replace` deduplicates IDs and preserves in-flight cards. `answer_permission` fences stale reads and completions per request. Show the owning peer/session and scrubbed title or name, never `rawInput`. Expiry removes the card with an explanation; one failed answer must not block another card.
- `acp_answer` accepts only `AllowOnce` or `Reject`. Match the first exact `allow_once` with a usable ID; no permanent, positional, automatic or session grant. `crates/anima-acp/src/permission.rs` maps rejection to `reject_once` or protocol cancellation. A saved policy is not authority.

**Comparison gap:** `apps/flutter/lib/features/modules/acp_status_screen.dart` has `_onUpdateEvent` (newest 20), `_listSessions`, load/resume, close/delete acknowledgement and refusal, mode and config actions. `AcpAgentClient` has those lifecycle methods, but Rune's `acp_sessions` lists only live local handles and `AgentCommand` carries prompts/answers, not these operations or recent-update history. Do not claim parity or route through the old gateway.

Coordinator checks with disposable profiles and test-owned agents only:

- `cargo test --locked -p anima-app --features ui-test --test integrations stale_agent_session`
- `cargo test --locked -p anima-runtime --test integrations-legacy-b acp_`
- `cargo test --locked -p anima-runtime --lib integrations::tests`
