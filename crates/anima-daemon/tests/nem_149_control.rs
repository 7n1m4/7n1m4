// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `crates/anima-daemon/src/control.rs`.
//!
//! `control` is a private module of the daemon binary (`src/main.rs`) and is
//! not re-exported by the `anima_daemon` lib, so this test crate mounts
//! `src/control.rs` and its transitive `crate::` dependencies via `#[path]`.
//! Only the public exports of `control.rs` are exercised:
//! `get_status_json`, `set_source_json`, `pause`, `ControlOutcome`,
//! `dispatch`, `handle_method_call`, and the `BUS_NAME`/`INTERFACE`/
//! `OBJECT_PATH`/`PROTOCOL`/`VERSION` constants. Gateway config validation,
//! TLS gating, and token rotation are exercised through `Gateway::handle`.
//! No live D-Bus calls are made; bus messages are constructed locally and
//! the `gateway` callback is a canned closure.

#[path = "../src/redact.rs"]
mod redact;

#[path = "../src/audit.rs"]
mod audit;

#[path = "../src/events.rs"]
mod events;

#[path = "../src/ring.rs"]
mod ring;

#[path = "../src/state.rs"]
mod state;

#[path = "../src/wake_facts.rs"]
mod wake_facts;

#[path = "../src/screen.rs"]
mod screen;

#[path = "../src/provider_validation.rs"]
mod provider_validation;

#[path = "../src/core.rs"]
mod core;

#[path = "../src/gateway.rs"]
mod gateway;

#[path = "../src/control.rs"]
mod control;

use anima_channel::{ChannelConfig, EventBus, EventLane, EventTopic};
use control::{dispatch, get_status_json, handle_method_call, pause, set_source_json};
use control::{ControlOutcome, StatusContext, BUS_NAME, INTERFACE, OBJECT_PATH, PROTOCOL, VERSION};
use dbus::{Message, MessageType};
use gateway::Gateway;
use gateway::GatewayRequest;
use serde_json::{json, Value};
use state::{Awareness, Source};
use tempfile::tempdir;

fn make_publisher() -> (events::EventPublisher, EventLane) {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::PresenceChanged]);
    bus.register_lane(&lane);
    (events::EventPublisher::new(bus), lane)
}

fn presence_events(lane: &mut EventLane) -> Vec<anima_channel::EventPayload> {
    lane.drain().into_iter().map(|e| e.data).collect()
}

fn canned_gateway(req: GatewayRequest) -> String {
    match req {
        GatewayRequest::Get => r#"{"bound":true}"#.to_string(),
        GatewayRequest::Apply(raw) => format!(r#"{{"applied":{raw}}}"#),
        GatewayRequest::RegenerateToken => r#"{"authToken":"canned"}"#.to_string(),
    }
}

fn call(member: &str) -> Message {
    let mut msg = Message::method_call(
        &dbus::strings::BusName::new("org.example.Caller").unwrap(),
        &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
        &dbus::strings::Interface::new(INTERFACE).unwrap(),
        &dbus::strings::Member::new(member).unwrap(),
    );
    // Incoming D-Bus calls always carry a non-zero wire serial; libdbus
    // aborts in dbus_message_set_reply_serial if serial == 0.
    msg.set_serial(1);
    msg
}

fn status_fn() -> impl Fn(&Awareness, u64) -> String {
    let wake = wake_facts::WakeFacts::new();
    move |awareness: &Awareness, ring_count: u64| {
        get_status_json(&StatusContext {
            awareness,
            ring_count,
            audit_path: "/tmp/example/audit.jsonl",
            session_bus: true,
            system_bus: false,
            audit_pruned: 0,
            wake: &wake,
        })
    }
}

// 1. Pure helper: get_status_json emits the exact spec keys and types.
#[test]
fn get_status_json_emits_exact_spec_keys_and_wake_facts() {
    let a = Awareness::new();
    let wake = wake_facts::WakeFacts::new();
    let v: Value = serde_json::from_str(&get_status_json(&StatusContext {
        awareness: &a,
        ring_count: 3,
        audit_path: "/tmp/audit.jsonl",
        session_bus: true,
        system_bus: false,
        audit_pruned: 0,
        wake: &wake,
    }))
    .expect("valid JSON");
    assert_eq!(v["protocol"], PROTOCOL);
    assert_eq!(v["version"], VERSION);
    assert_eq!(v["paused"], false);
    for src in Source::ALL {
        assert_eq!(v["sources"][src.name()], true);
    }
    assert_eq!(v["ring_count"], 3);
    assert_eq!(v["session_bus"], true);
    assert_eq!(v["system_bus"], false);
    assert_eq!(v["audit_pruned"], 0);
    assert_eq!(v["paused_by"], "");
    assert_eq!(v["last_suspend_ms"], 0);
    assert_eq!(v["last_wake_ms"], 0);
    assert_eq!(v["units_failed_since_wake"], 0);
    assert_eq!(v["recent_failed_units"], json!([]));
}

// 2. Pure helper: set_source_json accepts known sources, rejects unknown,
//    is idempotent, and publishes presence transitions only on real change.
#[test]
fn set_source_json_known_unknown_idempotent_and_events() {
    let mut a = Awareness::new();
    let dir = tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let log = audit::AuditLog::open(path);
    let (publisher, mut lane) = make_publisher();

    // Arming an already-armed source: ok, audited, but no presence event.
    let reply = set_source_json("media", true, &mut a, &log, &publisher);
    let v: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(v["ok"], true);
    assert!(presence_events(&mut lane).is_empty());

    // Disarm (real transition -> one event).
    let reply = set_source_json("media", false, &mut a, &log, &publisher);
    let v: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(v["ok"], true);
    let events = presence_events(&mut lane);
    assert_eq!(events.len(), 1);
    assert!(!a.effective_armed(Source::Media));
    // Other sources untouched.
    assert!(a.effective_armed(Source::Screen));

    // Unknown source: ok:false, no event, no state change.
    let reply = set_source_json("teleport", false, &mut a, &log, &publisher);
    let v: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("teleport"));
    assert!(presence_events(&mut lane).is_empty());
    assert!(a.effective_armed(Source::Power));
}

// 3. Pure helper: pause engages the kill switch, purges the ring, audits,
//    and resume is a no-op when never paused.
#[test]
fn pause_kill_switch_ring_purge_audit_and_resume() {
    let mut a = Awareness::new();
    let dir = tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let log = audit::AuditLog::open(path.clone());
    let mut ring = ring::Ring::with_default_cap();
    for _ in 0..5 {
        ring.push(crate::ring::RingEvent {
            ts_ms: 1,
            source: "media".to_string(),
            event: "media: Playing".to_string(),
        });
    }
    let (publisher, mut lane) = make_publisher();

    // Resume while never paused: no publish, no audit.
    pause(false, &mut a, &log, &mut ring, &publisher);
    assert!(presence_events(&mut lane).is_empty());
    let audit_lines = std::fs::read_to_string(&path)
        .map(|t| t.lines().count())
        .unwrap_or(0);
    assert_eq!(audit_lines, 0);

    // Pause(true): kill switch, ring purged, one audit line, one event.
    pause(true, &mut a, &log, &mut ring, &publisher);
    assert!(a.paused());
    assert_eq!(ring.len(), 0);
    let events = presence_events(&mut lane);
    assert_eq!(events.len(), 1);
    let contents = std::fs::read_to_string(&path).unwrap();
    assert_eq!(contents.lines().count(), 1);
    assert!(contents.contains("awareness: paused (kill switch)"));

    // Lockdown evidence can enter the ring even while paused.
    ring.push(crate::ring::RingEvent {
        ts_ms: 2,
        source: "lock".into(),
        event: "unlock".into(),
    });
    // Resume: ring is NOT cleared on the way back up.
    pause(false, &mut a, &log, &mut ring, &publisher);
    assert!(!a.paused());
    assert_eq!(ring.len(), 1);

    // Second resume is a no-op.
    pause(false, &mut a, &log, &mut ring, &publisher);
    let events = presence_events(&mut lane);
    assert_eq!(events.len(), 1, "only the two real transitions publish");
}

// 4. Gateway config transitions: apply rejects wildcard/garbage, token
//    rotates, get reports state. Exercised through Gateway::handle (no bus).
#[test]
fn gateway_apply_rejects_wildcard_garbage_and_regenerates_token() {
    let tmp = tempdir().unwrap();
    let config_path = tmp.path().join("config.json");
    std::env::set_var("AIRI_SERVER_CHANNEL_CONFIG", &config_path);
    let gateway = Gateway::start_with_core(Some(0), None, core::CoreService::open(None));
    let config = ChannelConfig::healed();
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();

    let get = |g: &Gateway| serde_json::from_str::<Value>(&g.handle(&GatewayRequest::Get)).unwrap();
    let before = get(&gateway);
    assert_eq!(before["bound"], true);
    assert_eq!(before["tlsEnabled"], false);
    let before_token = before["authToken"].as_str().unwrap().to_string();

    // Wildcard hostname is rejected.
    for raw in [r#"{"hostname": "0.0.0.0"}"#, r#"{"hostname": "::"}"#] {
        let reply = gateway.handle(&GatewayRequest::Apply(raw.to_string()));
        let v: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["ok"], false, "wildcard {raw} must be rejected");
        let err = v["error"].as_str().unwrap();
        assert!(err.contains("wildcard"), "clear error expected, got {err}");
    }
    // Garbage JSON is rejected.
    for raw in ["not json", "[1,2]", "5", "\"string\""] {
        let reply = gateway.handle(&GatewayRequest::Apply(raw.to_string()));
        let v: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["ok"], false, "input {raw} must be rejected");
    }
    // Live config is unchanged.
    let after = get(&gateway);
    assert_eq!(after["hostname"], before["hostname"]);
    assert_eq!(after["authToken"], before_token);

    // RegenerateToken rotates and persists.
    let reply = gateway.handle(&GatewayRequest::RegenerateToken);
    let v: Value = serde_json::from_str(&reply).unwrap();
    let rotated = v["authToken"].as_str().unwrap();
    assert_ne!(rotated, before_token);
    assert_eq!(get(&gateway)["authToken"], rotated);
}

// 5. dispatch routes gateway methods to the callback and returns exact shapes.
#[test]
fn dispatch_gateway_methods_route_to_callback() {
    let mut a = Awareness::new();
    let dir = tempdir().unwrap();
    let log = audit::AuditLog::open(dir.path().join("audit.jsonl"));
    let publisher = events::EventPublisher::new(EventBus::with_defaults());
    let status = status_fn();
    let mut excl = screen::Exclusions::in_memory();

    // GetGatewayConfig -> ReplyString with the callback payload.
    let msg = call("GetGatewayConfig");
    let outcome = dispatch(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("dispatch");
    assert_eq!(
        outcome,
        ControlOutcome::ReplyString(r#"{"bound":true}"#.to_string())
    );

    // ApplyGatewayConfig(json: s) -> passes raw JSON to the callback.
    let mut msg = call("ApplyGatewayConfig");
    msg.append_all((r#"{"hostname":"127.0.0.1"}"#.to_string(),));
    let mut excl = screen::Exclusions::in_memory();
    let outcome = dispatch(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("dispatch");
    match outcome {
        ControlOutcome::ReplyString(s) => {
            assert_eq!(s, r#"{"applied":{"hostname":"127.0.0.1"}}"#);
        }
        other => panic!("expected ReplyString, got {other:?}"),
    }

    // ApplyGatewayConfig missing argument -> UnknownMethod.
    let msg = call("ApplyGatewayConfig");
    let mut excl = screen::Exclusions::in_memory();
    let outcome = dispatch(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("dispatch");
    assert!(matches!(outcome, ControlOutcome::UnknownMethod(_)));

    // RegenerateGatewayToken -> ReplyString with the callback payload.
    let msg = call("RegenerateGatewayToken");
    let mut excl = screen::Exclusions::in_memory();
    let outcome = dispatch(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("dispatch");
    assert_eq!(
        outcome,
        ControlOutcome::ReplyString(r#"{"authToken":"canned"}"#.to_string())
    );
}

// 6. handle_method_call converts ControlOutcome variants into bus messages.
#[test]
fn handle_method_call_converts_outcomes_to_bus_messages() {
    let mut a = Awareness::new();
    let dir = tempdir().unwrap();
    let log = audit::AuditLog::open(dir.path().join("audit.jsonl"));
    let publisher = events::EventPublisher::new(EventBus::with_defaults());
    let status = status_fn();
    let mut excl = screen::Exclusions::in_memory();

    // ReplyString -> MethodReturn with one string body.
    let msg = call("GetStatus");
    let reply = handle_method_call(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("reply");
    assert_eq!(reply.msg_type(), MessageType::MethodReturn);
    let body: String = reply.get1().expect("reply carries one string");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["protocol"], PROTOCOL);

    // ReplyEmpty -> MethodReturn with no arguments.
    let mut msg = call("Pause");
    msg.append_all((true,));
    let mut excl = screen::Exclusions::in_memory();
    let reply = handle_method_call(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("reply");
    assert_eq!(reply.msg_type(), MessageType::MethodReturn);
    assert_eq!(reply.get1::<String>(), None, "Pause reply has no arguments");
    assert!(a.paused());

    // UnknownMethod -> Error reply.
    let msg = call("Detonate");
    let mut excl = screen::Exclusions::in_memory();
    let reply = handle_method_call(
        &msg,
        &mut a,
        &log,
        &mut ring::Ring::with_default_cap(),
        &status,
        &|_: &screen::Exclusions| "{}".to_string(),
        &mut excl,
        &canned_gateway,
        &publisher,
    )
    .expect("reply");
    assert_eq!(reply.msg_type(), MessageType::Error);
    let body: String = reply.get1().expect("error reply carries a message string");
    assert!(
        body.contains("unknown method 'Detonate'"),
        "error body names the method, got: {body}"
    );
}

// Constants match the spec.
#[test]
fn control_constants_match_spec() {
    assert_eq!(BUS_NAME, "org.moeru.airi.Daemon1");
    assert_eq!(INTERFACE, "org.moeru.airi.Daemon1");
    assert_eq!(OBJECT_PATH, "/org/moeru/airi/Daemon1");
    assert_eq!(PROTOCOL, 1);
    assert_eq!(VERSION, "0.1.0");
}

/// References symbols from mounted `src/` modules that are only used by
/// production call sites (not by these tests) so clippy's dead-code lint
/// does not fail `-D warnings` on the mounted crate graph. Mounting is
/// required because `control.rs` reaches them via `crate::` paths.
#[test]
fn mounted_symbols_referenced_to_suppress_dead_code() {
    let _ = core::mask_secret_arg;
    let _ = screen::exclusions_path();
    let _ = screen::FocusMeta {
        line: String::new(),
    }
    .line;
    let _ = screen::resolve_focus_event
        as fn(
            &anima_a11y::A11yClient,
            &anima_a11y::FocusUpdate,
            &mut anima_a11y::FocusCache,
            &screen::Exclusions,
        ) -> Option<screen::FocusMeta>;
    let _ = screen::digest_json(
        None,
        &anima_a11y::FocusCache::default(),
        &screen::Exclusions::in_memory(),
    );
    let dir = tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let log = audit::AuditLog::open(path);
    screen::record_focus_event(
        &screen::FocusMeta {
            line: String::new(),
        },
        &mut ring::Ring::with_default_cap(),
        &log,
    );
    let _ = Gateway::start_disabled_with_core("test", core::CoreService::open(None));
    let _ = Gateway::start_with_core(Some(0), None, core::CoreService::open(None)).acp_registry();
}
