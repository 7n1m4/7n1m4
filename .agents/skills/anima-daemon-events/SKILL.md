---
name: anima-daemon-events
description: >-
  Trace typed in-process AppEvent subscriptions into Rune, including core
  invalidations, stale snapshots, lag recovery, turn identity, acting cues,
  playback meters and shutdown. Compare legacy event delivery only to retire it.
---

# Follow a local update into Rune

Use the [agent protocol](../../../AGENTS.md). Start with `crates/anima-runtime/src/lib.rs`, not a socket topic. `RuntimeHandle::subscribe` returns an independent bounded Tokio broadcast receiver. `Services::publish` emits `AppEvent`; `relay_core_events` forwards the existing `CoreEvent` stream, mapping lag to `CoreResyncRequired`. A profile constructed before entering Tokio needs the relay by its first async operation. A closed owner cannot serve a new subscription.

## Diagnose a stale view

1. In `apps/anima/src/shell.rs`, `State::open` subscribes **before** `Snapshot::read`; it repeats the read if notifications raced it. `attach` drains bounded batches and waits for the Rune update to apply before submitting another. The receiver is application-scoped, not recreated on every tab change. Dropping one receiver must not silence another.
2. Check `State::apply_events` for the specific variant, selected session/actor and active view. Settings invalidations carry a key, not the settings document. Follow the typed reread through `State::refresh` and `apply`; a queued refresh supersedes both stale success and stale failure. Check feature-specific refreshes too: the shell snapshot does not contain every editor's data.
3. `crates/anima-runtime/src/chat.rs`: a `Turn` event invalidates a snapshot, **not** a piece of text to append. `TurnSubscription::changed` and `resync` compare message identity and revision within a session. On lag or resume reread authoritative text/history; never replay writes, speech, commands or cues. `TurnFinished` is a separate sealed outcome. A cancelled or obsolete completion must not start speech.
4. `crates/anima-runtime/src/events.rs` exposes the core acting parser and cue type, not a second event bus. `Cue` routes to the intended stage actor; `Voice` levels come from playback and may coalesce. A missing sample is not text loss. Do not expose provider credentials or raw diagnostic blobs in notifications.

## What the old stream can establish

`apps/flutter/lib/daemon_client/daemon_client.dart` re-subscribed per authenticated socket; `crates/anima-daemon/src/events.rs` and `crates/anima-channel/src/event_bus.rs` separated process-wide sequence stamps from per-turn order. Retain independent listeners, deduplication and refresh semantics, not `event.subscribe`, topic strings, reconnects or wire counters. Do not infer that old presence, health or ACP topics have native equivalents from a healthy subscription alone.

Coordinator: `cargo test --locked -p anima-runtime --test transport-legacy --test transport-legacy-b` for terminal snapshots, invalidation order, delayed executor entry and subscription closure. `cargo test --locked -p anima-app --features ui-test --test shell` checks the view's profile lifecycle, not real-device event delivery.
