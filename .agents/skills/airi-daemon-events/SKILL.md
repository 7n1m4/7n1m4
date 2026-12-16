---
name: airi-daemon-events
description: >-
  Trace/debug daemon event bus to Flutter chat and presence: event.subscribe, EventTopic/EventPayload, bus seq/ts_ms, token.delta dedup, presence/status replay drops. RPC uses airi-daemon-rpc; socket/auth uses airi-gateway-websocket-protocol.
---

# Daemon events: bus → Flutter chat/presence

**Chain.** Wire types `EventTopic`/`EventPayload`/`GatewayEvent` live in `crates/anima-channel/src/wire.rs` (frame `{"type":"event","topic":…,"data":{…},"id"?}`, daemon→client only, post-auth). Fan-out is `EventBus`/`EventLane` in `crates/anima-channel/src/event_bus.rs`: publish touches memory queues only, connection thread drains each lane (25 ms poll, capacity 256). Daemon services publish via `EventPublisher` in `crates/anima-daemon/src/events.rs`, leaving `seq`/`ts_ms` at 0; `EventBus::publish` stamps process-monotonic `seq` + unix-ms `ts_ms`. Flutter: `DaemonClient._onMessage` in `apps/flutter/lib/daemon_client/daemon_client.dart` dispatches raw `GatewayEventFrame` to `onEvent` listeners and typed presence/status/ACP hooks via `parseEventPayload` in `apps/flutter/lib/daemon_client/protocol.dart` (other topics → null; unknown topic → `EventTopic.unknown`).

**Subscriptions.** Default: none. Post-auth, `DaemonClient._subscribeEvents` sends one `event.subscribe` per consumed topic (`token.delta`, `settings.changed`, `presence.changed`, `status.changed`, `acp.event`) and re-subscribes on reconnect; `ChatScreenState` in `apps/flutter/lib/features/chat/chat_screen.dart` separately subscribes `emotion.tag` on mount/reconnect. Unknown topic → `rpc_bad_topic`; malformed `topics` → `rpc_bad_topics`. Ordering promise is per-lane publication order only; frame `id` is publisher-supplied verbatim.

**Overflow (`EventLaneInner::enqueue_locked`).** At capacity: incoming control event evicts the first queued realtime event if any, else pops the front; incoming realtime always pops the front. So a drop is a publish-time eviction — never infer overflow from UI state, and never equate it with feed gaps.

**Sequences are separate.** Bus `seq` is process-global. The per-turn `index`/`seq` dedup in `chat_screen._acceptTokenFrame` is independent; never compare across them. The former Flutter `ChatFeedController`/`ChatFeedFrame` feed cluster retired in w7378 D1; production token handling is `ChatScreenState._onEvent`/`_applyTokenFrame` consuming raw `event.data`, gated by session/`message_id` binding, pre-ack buffering, empty-id terminal drop, and `isTerminalTokenFrame` (`apps/flutter/lib/features/chat/chat_terminal_frame.dart`).

**Publisher rules.** `status_changed` dedupes unchanged `(core_available, store_available, store_health)` and carries secret-free health only. `settings.changed` carries section name only — re-read via `settings.get`. `token_delta` publishes the raw token verbatim, then derives bounded `emotion.tag` ACT cues across deltas (`CueParser`, `MAX_PENDING_CUE_LEN` 256); terminal `final_`/`cancelled`/`error` drops unterminated markers. Cue procedure: `airi-acting-cue-act-tokens`.

**Chat emotion filtering.** In `_onEvent`, `emotion.tag` cues are filtered by `actorId` against the selected card (no card selected → unfiltered) and dropped when per-actor `seq <= last` for that actor. There is no `session_id` filter on this path; do not add one.

**Presence.** `PresenceEventState`/`PresenceEventStateBinding` in `apps/flutter/lib/features/stage/presence_event_state.dart` start empty (null ≠ offline/unhealthy), drop `seq <= last` per subject/status, ignore null/malformed payloads without notifying, and `clear()` on disconnect so stale state is never shown.

**Debug.** No frames → verify per-socket subscribe for the topic after latest auth/reconnect (pre-auth events discarded). Stale presence → per-subject seq guard; unchanged health key = no publish. Token faults → trace `_acceptTokenFrame` binding/buffering in `chat_screen.dart`. Missing cues with tokens present → split/unterminated ACT marker, non-identifier tag, or `actorId`/seq filter above.

**New topic or field.** Update `wire.rs`, the publisher in `events.rs`, and Flutter decoding in `protocol.dart`. Preserve dotted topic names and distinct `CueKind` values. ACP uses `acp.event`. Flutter receives events over the gateway socket. D-Bus handlers can publish through the same `EventPublisher`.

Add the fixture case to `crates/anima-channel/examples/export-golden-fixtures.rs`. For example, `token.delta` has a partial frame at `crates/anima-channel/fixtures/golden/event.token_delta.partial.json`. For intentional changes only, regenerate from the repository root with `cargo run -p anima-channel --example export-golden-fixtures --locked` and review the resulting JSON.

## Verify

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test -p anima-channel --locked --test event_payload_conformance` for payloads, `flutter test test/presence_event_state_test.dart` for presence/token sequencing) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From the repository root, run these checks.

- `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` compares the exact pretty-printed JSON text, including the trailing newline, without rewriting files.
- `cargo test -p anima-channel --locked --test golden_fixtures` checks structural equality of `serde_json::Value` before and after typed serde round trips. Whitespace differences disappear during parsing.
- `cargo test -p anima-channel --locked --test event_payload_conformance` checks topic-specific decoding and rejection of invalid payloads.

From `apps/flutter`, run `flutter test test/golden_fixtures_test.dart` against the same shared JSON. Run `flutter test test/presence_event_state_test.dart test/chat_reconnect_stream_test.dart` for stale presence frames and token sequencing.

**Peers.** `airi-daemon-rpc`, `airi-gateway-websocket-protocol`, `airi-desktop-chatbox`, `airi-interaction-pipelines`, `airi-desktop-lifecycle-power-throttling`, `airi-caption-subsystem`.
