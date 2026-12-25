---
name: airi-daemon-rpc
description: >-
  Replace a historical daemon RPC with a typed Rust runtime operation and a
  real Rune action. Trace local admission, authorization, cancellation,
  sensitive projections, persistence and safe error recovery without IPC.
---

# Trace the operation, not the envelope

Use the [agent protocol](../../../AGENTS.md) and [architecture contract](../../../ARCHITECTURE.md). Start at the control in `apps/anima/src`, then `State::task` or `runtime_handle` in `apps/anima/src/shell.rs`. Follow the actual `RuntimeHandle` method in `crates/anima-runtime/src` to its core/store owner and back to visible success or error. One profile supplies shared Rust types to every window. Do not add actions by string, a request enum, JSON routing, transport IDs or a second client model.

## Retain the behavior

- `crates/anima-runtime/src/lib.rs`: `acquire` counts accepted operations and rejects closed admission. `read` moves blocking work off the UI thread; `write` also serializes mutations. Do not hold a lock across an await or queue Stop behind writes or inference. A weak handle does not prolong profile ownership.
- `settings.rs`: only sealed `PublicSection` types go through `settings`, `saved_settings` or `update`. Preserve unknown stored fields, validate edits, use the dedicated masked integration/provider projections, and never echo credentials. Explicit user consent, destructive confirmation and tool allowlists still apply locally. A read that probes a remote service is not a passive inspection.
- `chat.rs`: `send` accepts a turn; that is not completion. Keep session and message identity, observe the authoritative turn and terminal outcome, and cancel only the matching work. `sessions.rs` binds typed history cursors to profile and session. A missing row and a failed read are different results.
- Map `RuntimeError::{Closed,Worker,Store}` and domain errors to bounded, actionable feedback. Never interpolate raw errors, paths or credentials. Keep editable input, clear busy state only for the current operation, and retry the edited request, not an old payload. Check durable results through a fresh read or reopen.

## Comparison boundary

For a retained case, identify the Flutter feature's actual caller, then `apps/flutter/lib/daemon_client/daemon_client.dart` → `crates/anima-daemon/src/gateway.rs` (`renderer_handlers`, `gated`, `require_actions`) → `crates/anima-daemon/src/core.rs`. Inspect validation inside closures as well as the backend. `crates/anima-channel/src/wire.rs` and `dispatch.rs` describe the coexistence protocol only. Preserve its authentication, sensitive-read gates and remote action restrictions while it exists. Pending IDs, codec shape and gateway-only errors are not native features; a registered verb is not evidence of a usable Rune flow.

Coordinator: `cargo test --locked -p anima-runtime --test transport-legacy-b --test transport-legacy-e` covers safe failures, typed updates, malformed values, bounded pages and tool refusal. Pair this with the owning feature's view target; e.g. `cargo test --locked -p anima-app --features ui-test --test shell` for launch/retry. Transport fixture counts cannot prove migration.
