---
name: airi-daemon-rpc
description: >-
  Trace/debug daemon RPC envelopes, wire payloads, action dispatch, rpc_* errors, id correlation, timeouts and trust gates across the Rust gateway and Flutter daemon_client. Handshake/connection uses airi-gateway-websocket-protocol; server events use airi-daemon-events; ACP/MCP verb semantics use their peer skills.
---

# Daemon RPC

Rust daemon owns state and verb semantics; Flutter is the sole renderer/client. Trace a verb end-to-end before changing any one side.

## Anchors

- Wire types: `crates/anima-channel/src/wire.rs` (`GatewayClientFrame`, `GatewayServerFrame`, `RpcErrorObject`, per-verb `*Request`/`*Reply`).
- Dispatch/envelope: `crates/anima-channel/src/dispatch.rs` (`PROTOCOL` = `airi-channel/1`, `RendererHandlers`, stable `rpc_*` codes).
- Verb registry and gates: `crates/anima-daemon/src/gateway.rs` (`Gateway::renderer_handlers`, local `handler`/`gated`, `require_actions`), execution in `crates/anima-daemon/src/core.rs` (`CoreService`).
- Flutter client: `apps/flutter/lib/daemon_client/rpc.dart` (`RpcRequest`, `RpcReply`, `RpcError`), `apps/flutter/lib/daemon_client/protocol.dart` (`ServerFrame` decode), `apps/flutter/lib/daemon_client/daemon_client.dart` (`call`, `callOk`/`_callOk`, `_pending`, `_deliver`, typed wrappers).
- Contracts: `crates/anima-daemon/src/gateway_contract_tests.rs`, `apps/flutter/test/rpc_envelope_test.dart`, `apps/flutter/test/golden_fixtures_test.dart`, `crates/anima-channel/tests/golden_fixtures.rs`, fixtures under `crates/anima-channel/fixtures/golden/`.

## Envelope invariants

1. Request: `{"type":"rpc","action":"<verb>","payload":{...},"id":...}`. `payload` and `id` are omitted when absent, never sent as `null` (Rust `skip_serializing_if = "Option::is_none"`; Dart `RpcRequest.toJson` mirrors it). `id` is any JSON value, echoed verbatim; absent `id` means absent in reply.
2. Reply: success carries `data`, failure carries `error:{code,message}`; never both. Flutter `RpcReply.ok`/`error` and `_callOk` promote failures to `DaemonClientException` with the stable code preserved.
3. Missing payload = `{}`. Present non-object payload (array/string/number/bool) is rejected `rpc_bad_payload` before any handler runs, including `renderer.*`.
4. Unknown top-level verb = `rpc_unknown_method`; unregistered `renderer.<m>` = `rpc_not_implemented`. Casing is per-type in `wire.rs` (`rename_all` varies by struct); copy the exact wire names the Rust type declares (e.g. `sessionId`, `authToken`) on both sides and do not normalize.
5. Optional fields omit rather than null per the type's serde attributes; match the Rust type exactly when adding a field.

## Adding or changing a verb

1. Rust wire first: add/change the typed `*Request`/`*Reply` in `crates/anima-channel/src/wire.rs`. Credential handling is per-verb, not blanket: provider-write verbs such as the gated `providers.save` accept `apiKey` write-through to `ProviderRepo` but never echo it back, while execution verbs (`llm.complete`, `vision.describe`, `stt.transcribe`, `live_session.*`, `stt_session.*`) reject client-supplied credentials (`apiKey`/`baseUrl` twins) and resolve secrets daemon-side from stored provider rows. Deny daemon-owned prompt-injection keys following the `PersonaPrompt`/`deny_unknown_fields` precedent; strip secret-shaped keys on outbound replies (`strip_secret_config_keys`).
2. Register in `Gateway::renderer_handlers` in `crates/anima-daemon/src/gateway.rs`, classifying by side effects, sensitivity, and sibling contract — not by a naive read/write split: plain `handler` only for public reads; `gated` for mutating/executing/network-probing verbs so `allowActions: true` (live-checked per call from `server-channel/config.json`, plus `allowRemoteActions: true` on a non-loopback bind) refuses with typed `rpc_actions_disabled`, not `rpc_unknown_method`; conditional `require_actions` inside a plain handler when only some inputs are sensitive (precedent: `settings.get` gates only `mcp`/`discord`/`twitter` sections via `settings_section_requires_actions`). Note the two gateway planes: `gateway.config`/`gateway.auth` are sanitized read-only WS verbs built into `dispatch.rs` (and `gateway.config` never serializes `authToken`), whereas gateway mutation/rotation (`GatewayRequest::Get/Apply/RegenerateToken` via `Gateway::handle`) is D-Bus only and never an RPC verb.
3. Implement execution in `CoreService` (`crates/anima-daemon/src/core.rs`); the closure only decodes (`serde_json::from_value`), calls, and encodes. Handler `Err(msg)` becomes `rpc_handler_error` (message truncated server-side); keep messages sanitized and secret-free.
4. Flutter: add the hand-written codec/wrapper in `apps/flutter/lib/daemon_client/daemon_client.dart` (1:1 wrapper per verb; use `callOk` unless raw reply inspection is the point). Validate reply shape (`data is Map`, required string fields) and raise `DaemonClientException(kind: protocol)` on malformed replies instead of casting blindly.
5. For an intentional wire change, update the relevant case in `crates/anima-channel/examples/export-golden-fixtures.rs`. From the repository root, `cargo run -p anima-channel --example export-golden-fixtures --locked` rewrites the shared JSON in `crates/anima-channel/fixtures/golden/`. Review the changed fixtures before running the read-only checks below.

## Client correlation, timeouts, lifecycle

- `DaemonClient.call` requires authenticated + connected state, allocates incrementing int ids, stores a `Completer` in `_pending`, sends via `RpcRequest.toWire()`, and always removes the pending entry in `finally`. `_onMessage` routes `ServerFrameKind.rpc` frames to `_deliver`, which only completes when `reply.id` is an `int` present in `_pending` (non-int/absent ids are dropped by this client — its own ids are always ints); `ServerFrameKind.error` frames instead fail all pending calls via `_failAllPending`.
- Timeouts are client-side `DaemonFailureKind.timeout`; `acp.run`/`acp.prompt` get a raised floor (`_longTurnMinTimeout`). Server-side, registered `renderer.*` handlers run off the reader thread under a deadline (`rpc_handler_timeout`, `rpc_handler_panic`); built-ins stay on the reader.
- Disconnect/reconnect fails or orphans pending completers through the transport path in `daemon_client.dart`; do not add a second pending-map or retry loop in feature code. Streaming replies (chat deltas) arrive as `event` frames, not RPC replies — see `airi-daemon-events`.
- Handshake (`module:authenticate` frame, port `6121`, path `/ws`) and session lifecycle are owned by `airi-gateway-websocket-protocol`; this skill covers only the post-auth `rpc` family.

## Pitfalls

- Registering a gated verb without `gated` silently bypasses `allowActions`; blanket-gating a public read breaks clients when actions are off. Classify each verb by side effects, sensitivity, and its sibling verbs' contract, and re-check the NOTICE block above the handler map in `gateway.rs`. Two precedents that break the naive read/write split: `settings.get` is a plain `handler` but calls `require_actions` per-section for secret-bearing sections (`mcp`/`discord`/`twitter`, via `settings_section_requires_actions` in `crates/anima-daemon/src/core.rs`), and discovery reads such as `providers.models` are gated unconditionally because a path can issue an outbound probe (H1 note in `gateway.rs`).
- Renaming a verb or reshaping its payload breaks `gateway_contract_tests.rs` (drives the real handler map) and Flutter wrappers that hard-code action strings; grep both sides for the literal verb.
- `chat.send` initial reply is only an ack (`sessionId`/`messageId`); deltas stream as events. Do not wait for final text in the RPC reply.
- D-Bus control (`GatewayRequest`, `Gateway::handle`) and WS RPC are different planes on the same `Gateway` struct; token rotation affects new connections only and is never exposed as an RPC verb — but the read-only `gateway.config`/`gateway.auth` WS verbs in `dispatch.rs` are not D-Bus controls despite the shared `gateway.` prefix.
- Distinguish ACP (`crates/anima-acp/`, verbs `acp.*` via `airi-acp-integration`) from MCP (`crates/anima-mcp/`, `airi-mcp-integration`): similar gated execution, unrelated registries.

## Verify

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test -p anima-daemon --locked --bin anima-daemon chat_send_rpc_ack_shape` for the handler map, `flutter test test/rpc_envelope_test.dart` for the envelope) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From the repository root, run these checks.

- `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` detects drift without writing files. It compares exact pretty-printed JSON text, including the trailing newline.
- `cargo test -p anima-channel --locked --test golden_fixtures` checks structural equality. The `round_trip` helper in `crates/anima-channel/tests/golden_fixtures.rs` compares parsed `serde_json::Value` with `serde_json::to_value(&decoded)`, so differences in file whitespace are invisible here.
- `cargo test -p anima-daemon --locked --bin anima-daemon chat_send_rpc_ack_shape` checks the real handler map’s `chat.send` acknowledgement.

From `apps/flutter`, run `flutter test test/golden_fixtures_test.dart` to decode the same shared JSON and `flutter test test/rpc_envelope_test.dart` to check omitted fields, echoed IDs and stable errors.
