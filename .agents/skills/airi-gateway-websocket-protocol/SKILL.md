---
name: airi-gateway-websocket-protocol
description: >-
  Audit removal of internal WebSocket, pairing and daemon discovery assumptions
  from Rune startup. Map retained local profile errors, ownership, subscriptions
  and trust requirements; distinguish external provider transport from legacy IPC.
---

# Retire internal connectivity, preserve trust

Follow the [agent protocol](../../../AGENTS.md) and [architecture contract](../../../ARCHITECTURE.md). The Rust/Rune app has no Anima endpoint. `apps/anima/src/lib.rs` constructs the native app and executor. `apps/anima/src/shell.rs` opens a local `Runtime`, subscribes before the initial snapshot and uses shared handles. A missing desktop `--profile`, a busy lock or a corrupt database is a startup issue, not an unavailable gateway.

## Classify the old symptom

| Historical behavior | Local investigation |
| --- | --- |
| Connect, pair, discover, rotate token, rebind, heartbeat | Transport only. Do not recreate an endpoint, D-Bus service, token, forwarded launch, reconnect loop or fallback. Never inspect installed server-channel secrets. |
| A second process wants the same data | `crates/anima-runtime/src/profile.rs`: isolated `ProfilePaths`, stable `anima.lock`, Linux PID guard and `OpenError::InUse`. Keep Retry and Quit; no second writer or silent alternate profile. |
| Connection or health failure | `State::open`, `Snapshot::read` and `status` expose bounded profile errors. Verify retry reaches the intended persisted state. A readable profile does not imply that providers, devices or tools are available. |
| Lost updates, stale status, interrupted action | `RuntimeHandle::subscribe` and `State::apply_events` use typed invalidations. Reread on lag/resume. Keep explicit consent, masked reads, validation and cancellation in each typed service. |
| Network dependency | Trace the actual endpoint and initiator. An explicitly selected external provider or integration is not an internal WebSocket. Preserve outbound TLS verification, scopes and permission prompts; networking is not required to open the app. |

## Coexistence reference only

- `apps/flutter/lib/features/connections/connections_screen.dart` and `connection/linux_gateway_discovery.dart` describe the old form and read-only D-Bus lookup. Discovery discarded the token; private control replies are not exportable data.
- `crates/anima-channel/src/session.rs` authenticates before events/RPC and discards pre-auth events. `crates/anima-daemon/src/gateway.rs` separates transport trust from `require_actions`: loopback by default, TLS required beyond loopback, no wildcard bind, action opt-in plus remote opt-in when applicable. `apps/flutter/lib/daemon_client/direct_websocket_transport.dart` handles the private CA. Do not relax any of these gates while the old host remains.
- A missing listener is intentional for the native app. Removing the old implementation requires separate evidence for all retained user actions, packages, profile upgrade/rollback and the absence of legacy host dependencies. A successful local test alone does not authorize cutover.

Coordinator: `cargo test --locked -p anima-runtime --test profile --test runtime-legacy` checks ownership, storage refusal and persistent local writes. `cargo test --locked -p anima-app --features ui-test --test shell` checks actionable startup errors and retry without a daemon.
