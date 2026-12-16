---
name: airi-desktop-lifecycle-power-throttling
description: >-
  Trace/debug daemon sleep, wake, lock, unlock and on-battery sensing: logind
  PrepareForSleep, screensaver ActiveChanged, WakeFacts, lockdown re-arm,
  presence.changed awareness states, Flutter stage-tab pausing. Wire events
  use airi-daemon-events.
---
# Desktop Lifecycle, Power Signals & Stage Pausing
Rust daemon owns OS lifecycle sensing; Flutter is sole UI. Lock/sleep gate
daemon observers only. Flutter pausing keys off stage-tab visibility.

## Sources
- `crates/anima-daemon/src/observe/mod.rs` — `MATCH_RULES`, `parse_signal`, `Observed`, `LockdownChange::{Lock,Unlock,Sleep,Wake}`.
- `crates/anima-daemon/src/observe/logind.rs` — system-bus `org.freedesktop.login1.Manager.PrepareForSleep(b)`; true→Sleep, false→Wake.
- `crates/anima-daemon/src/observe/screensaver.rs` — session-bus `ActiveChanged(b)`, freedesktop/GNOME/KDE ScreenSaver.
- `crates/anima-daemon/src/observe/upower.rs` — UPower `OnBattery` text only; nothing actuates; no lid faked.
- `crates/anima-daemon/src/main.rs` — signal loop: facts, ring/audit, lockdown, presence publish.
- `crates/anima-daemon/src/state.rs` — `Awareness`: `armed[7]`, `user_paused`, `lockdown_reasons: Vec<LockdownReason>`.
- `crates/anima-daemon/src/wake_facts.rs` — `WakeFacts`; surfaced in `crates/anima-daemon/src/control.rs` `get_status_json`.
- `crates/anima-daemon/src/events.rs` — `EventPublisher::presence_changed`/`status_changed` (deduped) over `crates/anima-channel/src/event_bus.rs`.
- `apps/flutter/lib/features/stage/presence_event_state.dart` — `PresenceEventState`; decode `apps/flutter/lib/daemon_client/protocol.dart`.
- `apps/flutter/lib/navigation/navigation_shell.dart` — `_stageVisible` (selected tab), `TickerMode`, `StageScreen(paused:!_stageVisible)`; `stage_screen.dart`→`setPaused`.
- `apps/flutter/lib/features/stage/resource_status_island.dart` — model-load pill (5s/10s delays, progress rows); not power state.

## Invariants
1. Parsers re-verify interface/member/args; unknown/malformed → `None`, dropped. `systemd1` failures bypass `parse_signal`.
2. Lock/sleep transitions always record (ring/audit) even while disarmed; other sources only when `effective_armed`: `armed[source] && !user_paused && lockdown_reasons.is_empty()`.
3. `lockdown_begin(reason)` in `state.rs:144` returns true only if set was empty; pushes reason if absent. Only first reason triggers in `main.rs`: ring purge, audit, `presence.changed awareness=locked|sleeping`. Second reason while locked publishes/purges nothing.
4. `lockdown_end(reason)` (`state.rs:157`) removes only that reason, true only when last removed — only then `unlocked|awake` publishes. Unlock≠clear Sleep and vice versa.
5. Re-arm after lockdown end only if `!user_paused()`; user pause wins (audit in `main.rs`). Per-source `armed=false` survives pause+lockdown.
6. `WakeFacts` in-memory, restart-zeroed: suspend sets `last_suspend_ms` only; wake sets `last_wake_ms`, zeroes `units_failed_since_wake`, clears `recent_failed_units` (cap 3, consecutive dups skipped). Recorded before lockdown match, regardless of pause/lockdown.
7. Flutter `PresenceEventState`: only decoded frames stored; null/malformed ignored, stale `seq<=last` dropped, `clear()` on disconnect. Empty = no frame yet, not offline.
8. No `AppLifecycleState` observer in `apps/flutter/lib`; only `paused` input is `_stageVisible` tab visibility.

## Symptoms → first check
- No `awareness` change on lock: no ScreenSaver interface on session bus / no logind; parsers return `None`.
- Not re-armed after unlock/wake: `user_paused` set, or other reason still in `lockdown_reasons`; read audit lines.
- Wake facts zero: daemon restarted (in-memory by design).
- Flutter presence empty/stale: verify increasing `seq` frames reach `presence_event_state.dart`; malformed silently dropped.

## Verification (repo root unless noted; one filter per cargo command)

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-daemon parses_suspend_and_wake` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

1. `cargo test -p anima-daemon parses_suspend_and_wake`
2. `cargo test -p anima-daemon parses_lock_and_unlock_on_all_known_buses`
3. `cargo test -p anima-daemon get_status_json_reports_wake_facts_verbatim`
4. `cargo test -p anima-daemon lockdown`
5. From `apps/flutter`: `flutter test test/presence_event_state_test.dart`
6. From `apps/flutter`: `flutter test test/resource_status_island_test.dart`
Expected: named tests pass; presence tests show apply/stale-seq/malformed-reject; island shows injected-timer 5s/10s. Manual lock/unlock: `locked`→`unlocked` on presence lane + audit re-arm.

## Peers
- [`../airi-daemon-events/SKILL.md`](../airi-daemon-events/SKILL.md), [`../airi-daemon-rpc/SKILL.md`](../airi-daemon-rpc/SKILL.md)
- [`../airi-proactivity-sensory-telemetry/SKILL.md`](../airi-proactivity-sensory-telemetry/SKILL.md), [`../airi-stage-ui-surfaces/SKILL.md`](../airi-stage-ui-surfaces/SKILL.md)
