---
name: airi-app-entry-wiring
description: >-
  Trace/debug application startup through the Linux Flutter runner, Dart entry, daemon connection, and Rust daemon/gateway boot. Use for blank window, spinner stuck, daemon not connecting, port 6121 unbound, or first-run gate issues. Stage layout uses airi-stage-ui-surfaces.
---
# AIRI App Entry Wiring: Linux Runner, Flutter, Daemon

Rust daemon owns state; Flutter is the sole renderer. Startup is two independent processes: `anima-daemon` (D-Bus awareness + WebSocket gateway) and the Flutter app (Linux GTK runner hosting Dart). Closing the Flutter window never stops the daemon; the client holds view state only.

## 1. Trace the boot chain

1. **Linux runner:** `apps/flutter/linux/runner/main.cc` `main()` calls `g_application_run`; `apps/flutter/linux/runner/my_application.cc` `my_application_local_command_line` strips argv[0] into `dart_entrypoint_arguments`, registers, activates. `my_application_activate` creates the 1280x720 `anima_control` window and a `FlView`, connects `first_frame_cb` to the view's `first-frame` signal, realizes the view, then calls `fl_register_plugins`. The callback is connected before registration and fires later, when the first Dart frame renders; it is what shows the window. A blank window with a live process: check that callback/registration ordering, not Dart startup.
2. **Dart entry:** `apps/flutter/lib/main.dart` `main()` constructs one shared `DaemonClient()` (starts `disconnected`; it does **not** auto-connect), optionally builds lip-sync only when `PIPER_MODEL` env is set (`_localLipSync`), then `runApp(AnimaApp(...))` with `defaultSceneStorageDirectory`, `lipSyncFrames`, and the lip-sync widget mounted under every tab.
3. **App gate:** `apps/flutter/lib/app.dart` `_AnimaAppState.initState` subscribes to `client.statusStream` and fires `_loadTheme()` + `_decideFirstRun()` immediately and again on each `disconnected -> connected` edge. `_firstRun == null` shows the spinner only until `FirstRunGate.decide()` (`apps/flutter/lib/features/onboarding/first_run_gate.dart`) settles: it reads `settingsGet('onboarding')` (`onboardingSettingsSection` in `draft_store.dart`); `onboarding/v3-completed` or `onboarding/v3-skipped` true means `enterStage`, otherwise `onboard`, and any error, including an unreachable daemon, resolves to `enterStage` — offline startup enters the shell, it does not wait for a connection. `onboard` shows `OnboardingFlow`; `enterStage` shows `NavigationShell` (`apps/flutter/lib/navigation/navigation_shell.dart`, `StatefulWidget`) with the lip-sync widget below it. `_loadTheme` failure keeps daemon-default theme and never writes a local fallback back.
4. **Connection is user-initiated:** `apps/flutter/lib/features/connections/connections_screen.dart` passes `client.connect`/`client.disconnect` to `ConnectionSettingsScreen` (`apps/flutter/lib/connection/connection_settings_screen.dart`), whose `initState` runs `discoverGatewayOnLinux()` to prefill host/port/scheme/CA only. `DaemonClient.connect` (`apps/flutter/lib/daemon_client/daemon_client.dart`) validates `ConnectionSettings`, then `_open()`: `connecting` -> transport connect -> `authenticating` (first frame is always auth via `encodeAuthFrame`) -> `connected` (resets attempt budget, starts 30s heartbeat), best-effort `probeCoreStatus()`, then per-socket `_subscribeEvents()`. Bad-token auth failure is terminal, not retried.
5. **Daemon:** `crates/anima-daemon/src/main.rs` `main()` runs `logging::init`, `anima_channel::install_default_crypto_provider`, `parse_args` (`Mode::Run|RunNoGateway|SelfTest|Version|Help`). `Run*` acquires `anima_core::single_instance` lock (already-running exits 0 silently). `run()` prunes the audit JSONL first, then the session bus is mandatory: connect failure or failing to own `org.moeru.airi.Daemon1` (`BUS_NAME` in `crates/anima-daemon/src/control.rs`) exits 1; the system bus is optional and degrades honestly. It then installs `observe::MATCH_RULES`, negotiates opt-in AT-SPI screen awareness, opens `core::CoreService::open(None)`, and starts `gateway::Gateway::start_with_core` (or `start_disabled_with_core` for `--no-gateway`). A settings-forwarding thread publishes `settings.changed` section notices. The main loop calls `gateway.maybe_retry()` each pass; there is no in-process bus reconnect — systemd restart is the retry story.

## 2. D-Bus is not the gateway

- **D-Bus (`org.moeru.airi.Daemon1`):** awareness/control only (`GetGatewayConfig`, `ApplyGatewayConfig`, `RegenerateGatewayToken` in `crates/anima-daemon/src/gateway.rs` and `control.rs`). Discovery in `apps/flutter/lib/connection/linux_gateway_discovery.dart` is read-only: literal `busctl` argv (never shell), 1200ms timeout, rejects `bound:false`, and deliberately sets `authToken: ''` — never adopt the token from the D-Bus reply.
- **WebSocket gateway:** `Gateway` binds `<hostname>:<port>` (default loopback, port from `SERVER_CHANNEL_PORT` else 6121; `ConnectionSettings.defaultHost/defaultPort/defaultScheme/defaultPath` in `apps/flutter/lib/connection/connection_settings.dart` mirror it). Bind failure is non-fatal: `bound:false` + `lastError`, retried every 15s, awareness keeps running. Non-loopback forces TLS (`bound_tls`); Flutter fail-closes `ws://` to `wss://` beyond loopback. `--no-gateway` always reports unbound.

## 3. Invariants and pitfalls

- One `DaemonClient` per app, injected into `AnimaApp`; its `snapshot`/`statusStream` is the only connection truth. Screens must not construct second clients. Event subscriptions are per-socket: reconnect must re-run `_subscribeEvents()` or chat goes deaf.
- Startup `loadUstOptionsOnce` and `settings.changed` reloads in `apps/flutter/lib/main.dart` must share one `UstOptionsReloadState`; a late startup reply must not clobber a newer reload.
- Spinner forever means only that the first `settingsGet('onboarding')` has not settled (RPC timeout pending); an unreachable daemon resolves offline to `enterStage`, so a stuck spinner is not a connection problem — inspect the pending RPC, not the Connections tab.
- Port 6121 dead but daemon alive: inspect `GetGatewayConfig` (`bound`, `lastError`); startup bind failure self-heals via `maybe_retry` only when the port frees.
- Second daemon exits 0 on the single-instance lock but exits 1 if it cannot own the D-Bus name — distinguish them in logs before blaming systemd.
- Scene storage resolves via `getApplicationSupportDirectory()` in `navigation_shell.dart` (`defaultSceneStorageDirectory`); a failed lookup surfaces an error, never a temp-dir fallback.

## 4. Verification

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/linux_gateway_discovery_test.dart` for Flutter startup/connection, `cargo test -p anima-daemon --locked --bin anima-daemon instance_lock_narrow` for the daemon lock) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- Flutter startup/connection (cwd `apps/flutter`): `flutter test test/linux_gateway_discovery_test.dart test/connection_status_test.dart test/connection_settings_test.dart test/daemon_client_test.dart` — expect all pass, no live daemon or busctl required.
- Daemon single-instance (cwd repo root): `cargo test -p anima-daemon --locked --bin anima-daemon instance_lock_narrow` — expect pass (test in `crates/anima-daemon/src/main.rs`).
- Wire changes touch both sides of the shared golden JSON: `cargo test -p anima-channel --locked --test golden_fixtures` (`crates/anima-channel/tests/golden_fixtures.rs`) and (cwd `apps/flutter`) `flutter test test/golden_fixtures_test.dart`; both must pass against the same fixtures.

## Related skills

- [airi-stage-ui-surfaces](../airi-stage-ui-surfaces/SKILL.md) — shell/tab layout inside `NavigationShell`.
- [airi-gateway-websocket-protocol](../airi-gateway-websocket-protocol/SKILL.md) — handshake, sessions, transport.
- [airi-daemon-rpc](../airi-daemon-rpc/SKILL.md) — RPC envelope both sides.
- [airi-daemon-events](../airi-daemon-events/SKILL.md) — event bus to feed/presence.
- [airi-onboarding-v3](../airi-onboarding-v3/SKILL.md) — first-run gate semantics.
- [airi-desktop-lifecycle-power-throttling](../airi-desktop-lifecycle-power-throttling/SKILL.md) — daemon presence/lifecycle edges.
