---
name: airi-gateway-websocket-protocol
description: >-
  Trace/debug daemon WebSocket gateway: port 6121, authToken handshake, loopback/LAN bind, TLS CA trust, server-channel config, Flutter pairing/reconnect. RPC verbs use airi-daemon-rpc; push topics use airi-daemon-events.
---

# AIRI Gateway & WebSocket Protocol

Rust daemon owns the listener; Flutter is the client. This skill owns
transport, handshake, TLS trust, bind, and pairing. RPC verb semantics:
`airi-daemon-rpc`. Server push topics: `airi-daemon-events`.

## Anchors

- `crates/anima-channel/src/lib.rs` — contract, security posture, `DEFAULT_PORT=6121`.
- `crates/anima-channel/src/wire.rs` — canonical frames (`authToken`, `uptimeSeconds`, `sessionStartedMs`); serde is source of truth, golden fixtures shared with Dart.
- `crates/anima-channel/src/session.rs` — `Session`, `SessionState::{AwaitingAuth,Authenticated}`, `handle_auth`, close 1008.
- `crates/anima-channel/src/server.rs`, `crates/anima-channel/src/ws.rs` — raw TCP/HTTP `Upgrade`, RFC6455 frames. The former channel `client.rs` (`GatewayClient`, `daemon_connect*`) is retired; Rust-side socket tests use raw `TcpStream` + the surviving `ws`/`base64`/`wire` primitives (see the test-only `RawWs` rewrite in `crates/anima-daemon/src/gateway.rs`). The wire type `GatewayClientFrame` in `wire.rs` survives — do not confuse it with the retired client.
- `crates/anima-channel/src/config.rs` — `load_or_heal`, `ChannelConfig`, `DEFAULT_HOSTNAME="127.0.0.1"`.
- `crates/anima-channel/src/certs.rs` — locally minted CA + SAN server cert (`get_or_create_certs`, `san_domains`).
- `crates/anima-channel/src/control.rs` — `GatewayControlStatus` (incl. `caCertPath`, `tlsEnabled`, `bound`, `lastError`), `GatewayControlApply`.
- `crates/anima-daemon/src/gateway.rs` — `Gateway::start_with_core`, `bind_once`, `require_actions`, `validate_hostname`, D-Bus `GetGatewayConfig`/`ApplyGatewayConfig`/`RegenerateGatewayToken` (`GatewayRequest`).
- `apps/flutter/lib/daemon_client/protocol.dart` — `kProtocolId="airi-channel/1"` (mirrors `dispatch::PROTOCOL`, reported only as `runtime.status` metadata; not a WS subprotocol), `kDefaultWsPath="/ws"`, `kDefaultPort=6121`, `encodeAuthFrame`.
- `apps/flutter/lib/daemon_client/direct_websocket_transport.dart` — `DirectWebSocketTransport`, `gatewaySecurityContext`, `GatewayCaException`.
- `apps/flutter/lib/daemon_client/daemon_client.dart` — `DaemonClient._open`, `connectUri`, static `fromUri`.
- `apps/flutter/lib/connection/connection_settings.dart` — `ConnectionSettings` (`defaultPort=6121`, `caCertPath`).
- `apps/flutter/lib/connection/linux_gateway_discovery.dart` — `discoverGatewayOnLinux` (read-only busctl seam, token discarded).

## Handshake (wire invariant)

1. TCP connect to `<hostname>:6121` (`SERVER_CHANNEL_PORT` overrides), path `/ws`.
2. HTTP `Upgrade: websocket` (10s deadline); no subprotocol negotiation (`crates/anima-channel/src/ws.rs`). `airi-channel/1` is only `runtime.status` metadata (`dispatch::PROTOCOL`, `runtime_status`), not negotiated.
3. First text frame MUST be `{"type":"auth","authToken":"<uuid-v4>"}` (`module:authenticate` mirror also accepted server-side). Anything else, bad JSON, or wrong token: typed error (`auth_required`/`bad_auth_message`/`invalid_token`/`bad_message`) then close 1008. Unauthenticated peers get no events/RPC; pre-auth queued events are discarded on auth.
4. Success: `{"type":"auth","ok":true}`. Flutter `DaemonClient._open` sends auth only after `channel.ready`, awaits ack with timeout; auth failure is terminal (no reconnect loop on bad token).
5. Token rotation (`RegenerateGatewayToken`) affects new connections only; existing sessions are NOT force-closed.

Wire changes: change `crates/anima-channel/src/wire.rs` first, then both sides — Rust golden tests (`crates/anima-channel/tests/golden_fixtures.rs`, `golden_transcript.rs`) AND Flutter (`apps/flutter/test/golden_fixtures_test.dart`, `apps/flutter/test/protocol_test.dart`). Never edit one side only.

## Trust gates (distinct, do not conflate)

- **Auth token** (`authToken`, UUIDv4, 122-bit) gates the connection. Stored plaintext in `server-channel/config.json` mode 0600 — protect the data dir. `load_or_heal` mints fresh on missing/invalid, preserving usable hostname. Path: `$XDG_DATA_HOME/airi-slint/server-channel/config.json` (Linux); override `AIRI_SERVER_CHANNEL_CONFIG` (write-through). No per-client tokens, no origin validation, no rate limiting.
- **TLS** is forced, not optional, off-loopback: effective TLS = `tlsConfig` flag OR non-loopback hostname (`bound_tls` in `gateway.rs`). Plaintext bind stays loopback-only. `gateway.config` RPC never echoes `authToken`.
- **Bind**: `0.0.0.0`/`::` wildcards are REJECTED by `validate_hostname` — bind a concrete LAN/tailnet IP/hostname. Default `127.0.0.1`.
- **Action opt-in** (per mutating verb, read live from file each call, fail-closed): `require_actions` needs literal `"allowActions": true` always, plus literal `"allowRemoteActions": true` on non-loopback binds. Auth alone does not authorize mutation; neither flag authorizes public-internet exposure.
- **D-Bus control plane is not WS**: local `org.moeru.airi.Daemon1` (`GetGatewayConfig` returns token+`caCertPath` to the trusted local caller; `ApplyGatewayConfig` three-state TLS: absent=keep, null=disable, value=enable, `tlsConfig` legacy alias wins). Flutter's Linux discovery is read-only and discards the token.

## Flutter side

- Loopback `ws://127.0.0.1:6121/ws`: no CA needed.
- Beyond loopback `wss://`: MUST supply daemon CA PEM (`caCertPath` → `gatewaySecurityContext`); missing CA throws `GatewayCaException` — never fall back to platform trust, never disable verification.
- Wait for `channel.ready` before sending auth or reporting connected; handshake failure = untrusted-CA pairing error, not "daemon down".
- Reconnect/backoff/auth-terminal rules live in reconnect policy + `DaemonClient`; subscriptions are per-socket and re-issued after each auth (`_subscribeEvents`).

## Pitfalls

- Port held by a stale process: daemon retries bind every 15s, reports `bound:false`+`lastError` via `GetGatewayConfig` — check that, not the UI.
- LAN client fails: usually (a) plaintext/wildcard expectation, (b) missing CA path, (c) hostname is a wildcard (rejected), (d) `allowRemoteActions` off for mutating verbs.
- Token works on loopback but not remote: token gates connection only; action gate is separate.
- Adopted legacy config: daemon adopts newest desktop-app file preserving `authToken`; daemon copy then authoritative. `AIRI_SERVER_CHANNEL_CONFIG` overrides all.
- `gateway.auth` RPC only reports prior handshake; it cannot authenticate. D-Bus `ApplyGatewayConfig` (config patch) plus `RegenerateGatewayToken` (token rotation) are the config/token writers; `GetGatewayConfig` is read-only.

## Verify (narrow, cwd repo root unless noted)

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-channel --locked --test channel_server --test golden_fixtures` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- `cargo test -p anima-channel --locked --test channel_server --test golden_fixtures` — expect pass.
- `cargo test -p anima-daemon --locked gateway` — expect contract/bind/action-gate tests pass (`crates/anima-daemon/src/gateway_contract_tests.rs`).
- cwd `apps/flutter`: `flutter test test/golden_fixtures_test.dart test/daemon_tls_test.dart test/protocol_test.dart test/daemon_client_test.dart test/linux_gateway_discovery_test.dart test/connection_settings_test.dart` — expect pass; TLS tests prove missing-CA refusal (`GatewayCaException`); auth tests prove terminal auth failure (no reconnect on bad token).
