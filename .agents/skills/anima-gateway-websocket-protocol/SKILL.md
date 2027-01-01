---
name: anima-gateway-websocket-protocol
description: >-
  Map a legacy daemon RPC to a typed RuntimeHandle operation and Rune action.
  Separate WebSocket trust gates, discovery and pairing from local profile
  errors, authorization, cancellation and external provider traffic.
---

# Migrate a gateway action without its transport

Follow the [agent protocol](../../../AGENTS.md) and [architecture contract](../../../AGENTS.md#18-legacy-clientserver-protocol-anima-channel). The Rust/Rune app has no Anima endpoint. `apps/anima/src/lib.rs` constructs the native app and executor. `apps/anima/src/shell.rs` opens a local `Runtime`, subscribes before the initial snapshot and uses shared handles. A missing desktop `--profile`, a busy lock or a corrupt database is a startup issue, not an unavailable gateway.

## Classify the old symptom

| Historical behavior | Local investigation |
| --- | --- |
| Connect, pair, discover, rotate token, rebind, heartbeat | Transport only. Do not recreate an endpoint, D-Bus service, token, forwarded launch, reconnect loop or fallback. Never inspect installed server-channel secrets. |
| A second process wants the same data | `crates/anima-runtime/src/profile.rs`: isolated `ProfilePaths`, stable `anima.lock`, Linux PID guard and `OpenError::InUse`. Keep Retry and Quit; no second writer or silent alternate profile. |
| Connection or health failure | `State::open`, `Snapshot::read` and `status` expose bounded profile errors. Verify retry reaches the intended persisted state. A readable profile does not imply that providers, devices or tools are available. |
| Lost updates, stale status, interrupted action | `RuntimeHandle::subscribe` and `State::apply_events` use typed invalidations. Reread on lag/resume. Keep explicit consent, masked reads, validation and cancellation in each typed service. |
| Network dependency | Trace the actual endpoint and initiator. An explicitly selected external provider or integration is not an internal WebSocket. Preserve outbound TLS verification, scopes and permission prompts; networking is not required to open the app. |

## Trace a retained RPC

1. Recover the actual Flutter caller → `apps/flutter/lib/daemon_client/daemon_client.dart`
   → `crates/anima-daemon/src/gateway.rs` (`renderer_handlers`, `gated`,
   `require_actions`) → `crates/anima-daemon/src/core.rs`. Inspect validation
   inside handler closures too. `crates/anima-channel/src/wire.rs` and
   `dispatch.rs` describe legacy codecs and dispatch. A registered verb is not
   a usable action; pending IDs and gateway-only errors are not Rune features.
2. Start at the Rune control, follow `State::task` or `runtime_handle` in
   `apps/anima/src/shell.rs` to the owning `RuntimeHandle` method and core/store
   operation. Use shared Rust types, not string dispatch, a request enum, JSON
   routing or a second client model. In `crates/anima-runtime/src/lib.rs`,
   `acquire` counts accepted operations and rejects closing owners. A weak
   handle alone does not keep the profile open. `read` runs on a blocking
   worker; `write` also serializes mutations. Keep locks out of awaits and
   Stop independent of queued writes and inference.
3. Preserve authority at the owning service. In runtime `settings.rs`, only
   sealed `PublicSection` types use `settings`, `saved_settings` or `update`.
   Validate edits, retain unknown fields and use dedicated masked provider and
   integration projections. Remote probes are not passive reads. Preserve
   explicit consent, destructive confirmation and tool allowlists locally.
4. Trace the outcome back to the same view request. In runtime `chat.rs`,
   `send` admits a turn, not its completion. Match session and message identity
   before cancellation or accepting a terminal result. In `sessions.rs`, keep
   cursors bound to profile and session. For lag or stale snapshots see
   [runtime events](../anima-daemon-events/SKILL.md).
5. Distinguish absence from failed reads. Map `RuntimeError::{Closed,Worker,Store}`
   and domain failures to actionable feedback without raw errors, paths or
   credentials. Preserve the draft, clear busy state only for the current
   request and retry the edited input. Confirm persistence by reread or reopen.

## Coexistence reference only

- `apps/flutter/lib/features/connections/connections_screen.dart` and `connection/linux_gateway_discovery.dart` describe the old form and read-only D-Bus lookup. Discovery discarded the token; private control replies are not exportable data.
- `crates/anima-channel/src/session.rs` authenticates before events/RPC and discards pre-auth events. `crates/anima-daemon/src/gateway.rs` separates transport trust from `require_actions`: loopback by default, TLS required beyond loopback, no wildcard bind, action opt-in plus remote opt-in when applicable. `apps/flutter/lib/daemon_client/direct_websocket_transport.dart` handles the private CA. Do not relax any of these gates while the old host remains.
- A missing listener is intentional for the native app. Removing the old implementation requires separate evidence for all retained user actions, packages, profile upgrade/rollback and the absence of legacy host dependencies. A successful local test alone does not authorize cutover.

## Focused coordinator checks

- Startup: `cargo test --locked -p anima-runtime --test profile --test runtime-legacy` for ownership, storage refusal and persistence; `cargo test --locked -p anima-app --features ui-test --test shell` for visible failure and retry. See [app entry](../anima-app-entry-wiring/SKILL.md) for the launch path.
- Retained actions: select the relevant cases in `cargo test --locked -p anima-runtime --test transport-legacy-b --test transport-legacy-e` for safe failures, typed updates, malformed values, bounded pages or tool refusal. Pair with the owning Rune view's target. [Legacy wire conformance](../anima-codebase-verification/SKILL.md) protects the old host; it does not prove a native action.
