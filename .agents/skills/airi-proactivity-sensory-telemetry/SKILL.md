---
name: airi-proactivity-sensory-telemetry
description: >-
  Configure/debug daemon awareness observers, screen-focus metadata, wake facts, ring and a11y exclusions; Flutter presence_* consumption. Vision uses airi-attention-ecology-vision; sleep/lock lifecycle uses airi-desktop-lifecycle-power-throttling.
---

# AIRI Proactivity — Sensory Telemetry

Rust daemon owns observe/control/state. Flutter is sole UI, displays daemon-published presence only.

## Daemon Sources

- `crates/anima-daemon/src/observe/mod.rs` — `MATCH_RULES`, `parse_signal`, `Bus::{Session,System}`, `Observed`, `LockdownChange`. Parsers: `observe/mpris.rs`, `observe/screensaver.rs`, `observe/logind.rs`, `observe/network.rs`, `observe/upower.rs`, `observe/systemd1.rs` (`JobRemoved` handled specially in `main.rs`, not generic dispatch).
- `crates/anima-daemon/src/main.rs` — installs match rules, emits `presence_changed("session_bus"|"system_bus","online"|"offline")`, gates ringing on `effective_armed(source)`.
- `crates/anima-daemon/src/state.rs` — `Awareness`, `Source::{Sleep,Lock,Media,Network,Power,Screen,Units}`, `LockdownReason`. `effective_armed = armed && !user_paused && no lockdown`. Unlock/wake re-arms only when not user-paused.
- `crates/anima-daemon/src/control.rs` — D-Bus `org.moeru.airi.Daemon1` (`/org/moeru/airi/Daemon1`): `GetStatus`, `SetSource`, `Pause`, `GetFocusDigest`, `SetExcludedApps`. `Pause(true)` sets `user_paused` only (per-source `armed` untouched) + `Ring::clear()` + audit; emits `presence.changed` for `source.<name>` and `awareness`.
- `crates/anima-daemon/src/ring.rs` — `Ring`, `RING_CAP=200`, `RingEvent{ts_ms,source,event}`. Memory-only metadata verbs, oldest evicted, never persisted.
- `crates/anima-daemon/src/wake_facts.rs` — `WakeFacts{last_suspend_ms,last_wake_ms,units_failed_since_wake,recent_failed_units}`. `on_wake` resets failure window; `on_suspend` does not. Raw counter; list consecutive-deduped, cap 3, newest first. In-memory, restart-zeroed, in `GetStatus` JSON. Briefing facts only — not presence diagnosis.
- `crates/anima-daemon/src/screen.rs` — AT-SPI focus metadata via `crates/anima-a11y/` (`client`,`discover`,`focus`,`digest`,`redact`). `resolve_focus_event`/`record_focus_event`: app + title only, never content; `None` fail-closed when unresolvable/excluded. `BUILTIN_EXCLUSIONS` (keepass, 1password, bitwarden, secret-service) always on. User exclusions max 256×128, persisted to `<data_dir>/airi-slint/awareness-exclusions.json`. `digest_json`: on-demand, rails before return, never cached.
- Screen caveat: comments call screen “strictly opt-in”, but `Awareness::new()` sets `armed:[true;7]` for all sources. Actual availability is separate: `main.rs:init_screen_awareness(&session)` probes the session/a11y bus at startup, records `availability[Screen]=client.is_some()`, and yields no client/events when probe/connect/match-rules fail — even though the armed flag stays true. Diagnose silent screen via `availability`/probe log, not `armed` alone.

## Boundaries and Pitfalls

- Vision separate: `crates/anima-daemon/src/gateway.rs` `vision.describe` (one-shot, bounded, daemon-held config). See `airi-attention-ecology-vision`.
- Sleep/lock lifecycle: `airi-desktop-lifecycle-power-throttling`; this skill owns sensor facts/gating only.
- Unknown/malformed D-Bus payloads return `None`; daemon drops, never guesses. Re-verify interface/member/arg0.
- Excluded apps must leak neither ring lines nor digest. If focus appears for excluded app, find skipped rail before `ring.push`.
- Observer silent: check `effective_armed` (disarmed / `user_paused` / lockdown), not parser. `crates/anima-daemon/src/audit.rs` records arm/disarm/pause.
- Presence stale after wake: check `presence.changed` seq/framing first, not `WakeFacts`.

## Flutter Presence Consumer

- `apps/flutter/lib/features/stage/presence_event_state.dart` — `PresenceEventState`, `PresenceEventStateBinding`, `PresenceEntry`, `CoreHealthEntry`, `PresenceEventSnapshot`. Starts empty; null = no frame yet, never infer offline/unhealthy. Drops older `seq`.
- `apps/flutter/lib/features/stage/presence_status_chip.dart` — stage readout widget.
- `apps/flutter/lib/features/stage/resource_status_island.dart` — separate model-load pill (`ModelLoadProgress` rows, 5s/10s delays); not presence.
- Producers split in `crates/anima-daemon/src/events.rs`: `presence_changed` → `presence.changed` (subject/state); `status_changed` → `status.changed` (core/store health, deduped until snapshot changes). See `airi-daemon-events`.

## Verification

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchors: `apps/flutter/test/tdd/w251_presence_event_state_tdd_test.dart`, `apps/flutter/test/tdd/w252_presence_status_chip_tdd_test.dart`.

1. `cargo test -p anima-daemon wake_facts --locked` — `synthesized_sleep_wake_sequence_resets_on_wake`, `counter_is_raw_even_when_list_dedups`, `list_is_newest_first_capped_at_three` pass.
2. Repo root: `cargo test -p anima-daemon --locked get_focus_digest_roundtrip_via_dispatch` — `control.rs` dispatch roundtrip passes; also `--locked screen` / `control` for exclusion/digest and `get_status_json_reports_wake_facts_verbatim`.
3. Cwd `apps/flutter`: `flutter test test/presence_ui_consumer_test.dart test/presence_event_state_test.dart` — real frames only, empty until first frame, stale seq dropped. Separate: `resource_status_island_test.dart`.
4. Manual: `SetSource(screen,false)`, focus window — no new `Ring` entry, audit disarmed.
