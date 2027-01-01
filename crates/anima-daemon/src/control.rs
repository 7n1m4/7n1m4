// SPDX-License-Identifier: MIT
//! Control interface `org.moeru.airi.Daemon1` (session bus, object path
//! `/org/moeru/airi/Daemon1`).
//!
//! Methods:
//!   GetStatus() -> s   JSON: {protocol, version, paused, sources{sleep,lock,media,network,power,screen,units},
//!                      ring_count, audit_path, session_bus, system_bus, audit_pruned, paused_by,
//!                      last_suspend_ms, last_wake_ms, units_failed_since_wake, recent_failed_units[]}
//!                      (the last four are additive in protocol 1; 0 / [] when never observed —
//!                      wake/suspend facts are in-memory only, restart resets them)
//!   SetSource(source: s, enabled: b) -> s   JSON: {ok: bool, error?: string}
//!   Pause(p: b)                             no output; flips the global kill switch
//!   GetFocusDigest() -> s                    JSON: {ok:true, app, title, lines, text_length,
//!                      skipped_password_nodes} | {ok:false, error}
//!                      On-demand only — computed fresh per call, never cached to disk.
//!   SetExcludedApps(json: s) -> s            JSON: {ok: bool, error?: string}
//!                      `json` is a JSON string array of app-name substrings
//!                      (case-insensitive). Stored in memory + persisted to
//!                      `<data_dir>/airi-slint/awareness-exclusions.json`.
//!   GetGatewayConfig() -> s                  JSON: {hostname, port, tlsEnabled, bound,
//!                      lastError, adoptedFrom, caCertPath, authToken}
//!   ApplyGatewayConfig(json: s) -> s          JSON: {websocketTlsConfig, authToken, hostname}
//!                      (Electron handler shape; `{ok:false,error}` on bad input)
//!   RegenerateGatewayToken() -> s            JSON: {authToken} (new connections only)
//!
//! Every arm/disarm is audited (source tag = "system" for kill switch,
//! per-source tag for SetSource). Unknown sources and malformed calls are
//! reported, never executed.

use dbus::{Message, MessageType};

use crate::audit::AuditLog;
use crate::events::EventPublisher;
use crate::gateway::GatewayRequest;
use crate::ring::Ring;
use crate::screen::Exclusions;
use crate::state::{Awareness, Source};
use crate::wake_facts::WakeFacts;

pub const BUS_NAME: &str = "org.moeru.airi.Daemon1";
pub const INTERFACE: &str = "org.moeru.airi.Daemon1";
pub const OBJECT_PATH: &str = "/org/moeru/airi/Daemon1";

pub const PROTOCOL: u32 = 1;
pub const VERSION: &str = "0.1.0";

/// Everything GetStatus needs, passed in so the pure JSON builder is testable.
pub struct StatusContext<'a> {
    pub awareness: &'a Awareness,
    pub ring_count: u64,
    pub audit_path: &'a str,
    pub session_bus: bool,
    pub system_bus: bool,
    pub audit_pruned: u64,
    /// Wake/suspend facts (in-memory only; see `wake_facts`).
    pub wake: &'a WakeFacts,
}

pub fn get_status_json(ctx: &StatusContext) -> String {
    let v = serde_json::json!({
        "protocol": PROTOCOL,
        "version": VERSION,
        "paused": ctx.awareness.paused(),
        "sources": ctx.awareness.sources_json(),
        "ring_count": ctx.ring_count,
        "audit_path": ctx.audit_path,
        "session_bus": ctx.session_bus,
        "system_bus": ctx.system_bus,
        "audit_pruned": ctx.audit_pruned,
        "paused_by": ctx.awareness.paused_by(),
        // Additive, protocol 1: wake/suspend facts for the morning briefing.
        "last_suspend_ms": ctx.wake.last_suspend_ms,
        "last_wake_ms": ctx.wake.last_wake_ms,
        "units_failed_since_wake": ctx.wake.units_failed_since_wake,
        "recent_failed_units": ctx.wake.recent_failed_units,
    });
    v.to_string()
}

pub fn set_source_json(
    source: &str,
    enabled: bool,
    awareness: &mut Awareness,
    audit: &AuditLog,
    publisher: &EventPublisher,
) -> String {
    match Source::from_name(source) {
        Some(src) => {
            if awareness.set_source(src, enabled) {
                publisher.presence_changed(
                    format!("source.{}", src.name()),
                    if enabled { "armed" } else { "disarmed" },
                    None,
                );
            }
            audit.append(
                src.name(),
                if enabled { "armed" } else { "disarmed" },
                if enabled {
                    "source armed via SetSource"
                } else {
                    "source disarmed via SetSource"
                },
            );
            serde_json::json!({ "ok": true }).to_string()
        }
        None => serde_json::json!({
            "ok": false,
            "error": format!("unknown source '{source}' (expected one of: sleep, lock, media, network, power, screen, units)"),
        })
        .to_string(),
    }
}

/// With `p = true` this is the kill switch: disarms all observers, purges
/// the in-memory ring, and audits `awareness: paused (kill switch)`.
pub fn pause(
    p: bool,
    awareness: &mut Awareness,
    audit: &AuditLog,
    ring: &mut Ring,
    publisher: &EventPublisher,
) {
    // Lockdown evidence can enter the ring even while user-paused.
    if p {
        ring.clear();
    }
    if awareness.pause(p) {
        publisher.presence_changed("awareness", if p { "paused" } else { "resumed" }, None);
        if p {
            audit.append(
                "system",
                "awareness: paused (kill switch)",
                "user paused all observers (kill switch); awareness ring purged",
            );
        } else {
            audit.append("system", "awareness: resumed", "user resumed awareness");
        }
    }
}

/// What the control interface decided to say. Pure — no Message construction
/// — so tests can exercise every branch without a bus reply serial.
#[derive(Debug, PartialEq, Eq)]
pub enum ControlOutcome {
    /// One string argument (GetStatus / SetSource JSON).
    ReplyString(String),
    /// No output arguments (Pause).
    ReplyEmpty,
    /// org.freedesktop.DBus.Error.UnknownMethod.
    UnknownMethod(String),
}

/// Pure dispatch of a method call addressed to our interface. `None` = not
/// addressed to us; drop silently. `digest` is the live-computation hook for
/// GetFocusDigest (the daemon wires it to `screen::digest_json`; tests wire a
/// canned closure) — dispatch itself never touches a bus.
#[allow(clippy::too_many_arguments)] // 9-arg D-Bus handler contract; a context struct would change the signature
pub fn dispatch(
    msg: &Message,
    awareness: &mut Awareness,
    audit: &AuditLog,
    ring: &mut Ring,
    status: &dyn Fn(&Awareness, u64) -> String,
    digest: &dyn Fn(&Exclusions) -> String,
    exclusions: &mut Exclusions,
    gateway: &dyn Fn(GatewayRequest) -> String,
    publisher: &EventPublisher,
) -> Option<ControlOutcome> {
    if msg.msg_type() != MessageType::MethodCall {
        return None;
    }
    if msg.path().as_deref() != Some(OBJECT_PATH) {
        return None;
    }
    if msg.interface().as_deref() != Some(INTERFACE) {
        return None;
    }
    match msg.member().as_deref()? {
        "GetStatus" => Some(ControlOutcome::ReplyString(status(awareness, ring.len()))),
        "SetSource" => {
            let mut it = msg.iter_init();
            let source: Result<String, _> = it.read();
            let enabled: Result<bool, _> = it.read();
            match (source, enabled) {
                (Ok(source), Ok(enabled)) => Some(ControlOutcome::ReplyString(set_source_json(
                    &source, enabled, awareness, audit, publisher,
                ))),
                _ => Some(ControlOutcome::UnknownMethod(
                    "expected SetSource(source: s, enabled: b)".to_string(),
                )),
            }
        }
        "Pause" => {
            let mut it = msg.iter_init();
            let p: Result<bool, _> = it.read();
            match p {
                Ok(p) => {
                    pause(p, awareness, audit, ring, publisher);
                    Some(ControlOutcome::ReplyEmpty)
                }
                Err(_) => Some(ControlOutcome::UnknownMethod(
                    "expected Pause(p: b)".to_string(),
                )),
            }
        }
        "GetFocusDigest" => Some(ControlOutcome::ReplyString(digest(exclusions))),
        "SetExcludedApps" => {
            let mut it = msg.iter_init();
            let json: Result<String, _> = it.read();
            match json {
                Ok(argument) => {
                    let reply = crate::screen::set_excluded_apps_json(&argument, exclusions);
                    // Persist + audit only when the set succeeded.
                    if serde_json::from_str::<serde_json::Value>(&reply)
                        .map(|v| v["ok"] == true)
                        .unwrap_or(false)
                    {
                        audit.append(
                            "screen",
                            "screen: excluded apps updated",
                            &format!(
                                "{} user exclusion(s) + {} built-in (case-insensitive substring of app name)",
                                exclusions.user_len(),
                                exclusions.builtin_len()
                            ),
                        );
                    }
                    Some(ControlOutcome::ReplyString(reply))
                }
                Err(_) => Some(ControlOutcome::UnknownMethod(
                    "expected SetExcludedApps(json: s)".to_string(),
                )),
            }
        }
        "GetGatewayConfig" => Some(ControlOutcome::ReplyString(gateway(GatewayRequest::Get))),
        "ApplyGatewayConfig" => {
            let mut it = msg.iter_init();
            let raw: Result<String, _> = it.read();
            match raw {
                Ok(raw) => Some(ControlOutcome::ReplyString(gateway(GatewayRequest::Apply(
                    raw,
                )))),
                Err(_) => Some(ControlOutcome::UnknownMethod(
                    "expected ApplyGatewayConfig(json: s)".to_string(),
                )),
            }
        }
        "RegenerateGatewayToken" => Some(ControlOutcome::ReplyString(gateway(
            GatewayRequest::RegenerateToken,
        ))),
        other => Some(ControlOutcome::UnknownMethod(format!(
            "unknown method '{other}'"
        ))),
    }
}

/// Bus-side wrapper: turn the pure outcome into a reply message.
#[allow(clippy::too_many_arguments)] // 9-arg D-Bus handler contract; a context struct would change the signature
pub fn handle_method_call(
    msg: &Message,
    awareness: &mut Awareness,
    audit: &AuditLog,
    ring: &mut Ring,
    status: &dyn Fn(&Awareness, u64) -> String,
    digest: &dyn Fn(&Exclusions) -> String,
    exclusions: &mut Exclusions,
    gateway: &dyn Fn(GatewayRequest) -> String,
    publisher: &EventPublisher,
) -> Option<Message> {
    match dispatch(
        msg, awareness, audit, ring, status, digest, exclusions, gateway, publisher,
    )? {
        ControlOutcome::ReplyString(s) => Some(msg.return_with_args((s,))),
        ControlOutcome::ReplyEmpty => Message::new_method_return(msg),
        ControlOutcome::UnknownMethod(why) => Some(unknown_method_error(msg, &why)),
    }
}

fn unknown_method_error(msg: &Message, why: &str) -> Message {
    use dbus::strings::ErrorName;
    let name = ErrorName::new("org.freedesktop.DBus.Error.UnknownMethod")
        .expect("static error name is valid");
    let cstr = std::ffi::CString::new(why)
        .unwrap_or_else(|_| std::ffi::CString::new("unknown method").expect("static fallback"));
    msg.error(&name, &cstr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LockdownReason;

    fn audit() -> (AuditLog, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        (AuditLog::open(path), dir)
    }

    fn ring() -> Ring {
        let mut r = Ring::with_default_cap();
        for _ in 0..7 {
            r.push(crate::ring::RingEvent {
                ts_ms: 1,
                source: "media".to_string(),
                event: "media: Playing".to_string(),
            });
        }
        r
    }

    fn digest_canned(_: &Exclusions) -> String {
        r#"{"ok":true,"app":"test-app","title":"t","lines":["label: hi"],"text_length":10,"skipped_password_nodes":0}"#.to_string()
    }

    fn gateway_canned(req: GatewayRequest) -> String {
        match req {
            GatewayRequest::Get => r#"{"bound":true}"#.to_string(),
            GatewayRequest::Apply(raw) => format!(r#"{{"applied":{raw}}}"#),
            GatewayRequest::RegenerateToken => r#"{"authToken":"canned"}"#.to_string(),
        }
    }

    fn noop_publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    /// A publisher with one lane subscribed to every topic, for asserting
    /// which presence transitions the D-Bus control mutations actually emit.
    fn subscribed_publisher() -> (EventPublisher, anima_channel::EventLane) {
        let bus = anima_channel::EventBus::with_defaults();
        let lane = anima_channel::EventLane::new(bus.lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    }

    fn ctx<'a>(awareness: &'a Awareness, wake: &'a WakeFacts) -> StatusContext<'a> {
        StatusContext {
            awareness,
            ring_count: 7,
            audit_path: "/tmp/example/awareness-audit.jsonl",
            session_bus: true,
            system_bus: false,
            audit_pruned: 3,
            wake,
        }
    }

    #[test]
    fn get_status_json_has_exact_spec_keys() {
        let a = Awareness::new();
        let wake = WakeFacts::new();
        let v: serde_json::Value =
            serde_json::from_str(&get_status_json(&ctx(&a, &wake))).expect("valid JSON");
        assert_eq!(v["protocol"], 1);
        assert_eq!(v["version"], "0.1.0");
        assert_eq!(v["paused"], false);
        assert_eq!(v["sources"]["sleep"], true);
        assert_eq!(v["sources"]["lock"], true);
        assert_eq!(v["sources"]["media"], true);
        assert_eq!(v["sources"]["network"], true);
        assert_eq!(v["sources"]["power"], true);
        assert_eq!(v["sources"]["screen"], true);
        assert_eq!(v["ring_count"], 7);
        assert_eq!(v["audit_path"], "/tmp/example/awareness-audit.jsonl");
        assert_eq!(v["session_bus"], true);
        assert_eq!(v["system_bus"], false);
        assert_eq!(v["audit_pruned"], 3);
        assert_eq!(v["paused_by"], "");
        assert_eq!(v["sources"]["units"], true);
        // Wake/suspend facts (additive): zeroed when never observed.
        assert_eq!(v["last_suspend_ms"], 0);
        assert_eq!(v["last_wake_ms"], 0);
        assert_eq!(v["units_failed_since_wake"], 0);
        assert_eq!(v["recent_failed_units"], serde_json::json!([]));
        assert_eq!(v["protocol"], 1, "protocol stays 1 — additive only");
    }

    #[test]
    fn get_status_json_reports_wake_facts_verbatim() {
        let a = Awareness::new();
        let mut wake = WakeFacts::new();
        wake.on_suspend(111_000);
        wake.on_wake(222_000);
        wake.on_unit_failure("nginx.service".to_string());
        wake.on_unit_failure("backup.service".to_string());
        let v: serde_json::Value =
            serde_json::from_str(&get_status_json(&ctx(&a, &wake))).expect("valid JSON");
        assert_eq!(v["last_suspend_ms"], 111_000);
        assert_eq!(v["last_wake_ms"], 222_000);
        assert_eq!(v["units_failed_since_wake"], 2);
        assert_eq!(
            v["recent_failed_units"],
            serde_json::json!(["backup.service", "nginx.service"])
        );
    }

    #[test]
    fn paused_status_reports_lockdown_and_user() {
        let mut a = Awareness::new();
        let wake = WakeFacts::new();
        a.lockdown_begin(LockdownReason::Locked);
        let v: serde_json::Value = serde_json::from_str(&get_status_json(&ctx(&a, &wake))).unwrap();
        assert_eq!(v["paused"], true);
        assert_eq!(v["paused_by"], "lockdown");
        a.pause(true); // user wins the label
        let v: serde_json::Value = serde_json::from_str(&get_status_json(&ctx(&a, &wake))).unwrap();
        assert_eq!(v["paused_by"], "user");
    }

    #[test]
    fn set_source_known_and_unknown() {
        let mut a = Awareness::new();
        let (log, _dir) = audit();
        let (publisher, lane) = subscribed_publisher();
        let ok = set_source_json("media", false, &mut a, &log, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&ok).unwrap()["ok"],
            true
        );
        assert!(!a.effective_armed(Source::Media));
        // Disarming an armed source is a real transition → presence event.
        let events = lane.drain();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].topic, anima_channel::EventTopic::PresenceChanged);
        let anima_channel::EventPayload::PresenceChanged(data) = &events[0].data else {
            panic!("expected PresenceChanged payload");
        };
        assert_eq!(data.subject, "source.media");
        assert_eq!(data.state, "disarmed");
        let bad = set_source_json("teleport", false, &mut a, &log, &publisher);
        let v: serde_json::Value = serde_json::from_str(&bad).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("teleport"));
        assert!(
            lane.is_empty(),
            "unknown source must not publish a transition"
        );
    }

    #[test]
    fn method_call_roundtrip_get_status() {
        let a = Awareness::new();
        let (log, _dir) = audit();
        let publisher = noop_publisher();
        let msg = Message::method_call(
            &dbus::strings::BusName::new("org.example.Caller").unwrap(),
            &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
            &dbus::strings::Interface::new(INTERFACE).unwrap(),
            &dbus::strings::Member::new("GetStatus").unwrap(),
        );
        let wake = WakeFacts::new();
        let status = |awareness: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: true,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let mut a = a;
        let mut r = ring(); // 7 events
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut r,
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["ring_count"], 7);
    }

    #[test]
    fn method_call_pause_and_unknown_source_and_unknown_method() {
        let mut a = Awareness::new();
        let (log, _dir) = audit();
        let (publisher, lane) = subscribed_publisher();
        let wake = WakeFacts::new();
        let status = |awareness: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: true,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let call = |member: &str| {
            Message::method_call(
                &dbus::strings::BusName::new("org.example.Caller").unwrap(),
                &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
                &dbus::strings::Interface::new(INTERFACE).unwrap(),
                &dbus::strings::Member::new(member).unwrap(),
            )
        };
        // Pause(true) → empty reply, kill switch engages.
        let mut msg = call("Pause");
        msg.append_all((true,));
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        assert_eq!(outcome, ControlOutcome::ReplyEmpty);
        assert!(a.paused());
        // The kill switch is a real presence transition → one event.
        let events = lane.drain();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].topic, anima_channel::EventTopic::PresenceChanged);
        let anima_channel::EventPayload::PresenceChanged(data) = &events[0].data else {
            panic!("expected PresenceChanged payload");
        };
        assert_eq!(data.subject, "awareness");
        assert_eq!(data.state, "paused");
        // SetSource with a nonsense source → ok:false, no panic.
        let mut msg = call("SetSource");
        msg.append_all(("teleport".to_string(), true));
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&s).unwrap()["ok"],
            false
        );
        assert!(lane.is_empty(), "a rejected SetSource must not publish");
        // Unknown method → error outcome.
        let msg = call("Detonate");
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        assert!(matches!(outcome, ControlOutcome::UnknownMethod(_)));
    }

    #[test]
    fn set_source_screen_is_accepted_and_toggles() {
        let mut a = Awareness::new();
        let (log, _dir) = audit();
        let publisher = noop_publisher();
        let ok = set_source_json("screen", false, &mut a, &log, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&ok).unwrap()["ok"],
            true
        );
        assert!(!a.effective_armed(Source::Screen));
        // Other sources are untouched.
        assert!(a.effective_armed(Source::Media));
        let ok = set_source_json("screen", true, &mut a, &log, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&ok).unwrap()["ok"],
            true
        );
        assert!(a.effective_armed(Source::Screen));
    }

    #[test]
    fn gateway_methods_roundtrip_via_dispatch() {
        let mut a = Awareness::new();
        let (log, _dir) = audit();
        let publisher = noop_publisher();
        let wake = WakeFacts::new();
        let status = |awareness: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: true,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let call = |member: &str| {
            Message::method_call(
                &dbus::strings::BusName::new("org.example.Caller").unwrap(),
                &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
                &dbus::strings::Interface::new(INTERFACE).unwrap(),
                &dbus::strings::Member::new(member).unwrap(),
            )
        };

        // GetGatewayConfig -> ReplyString with the canned payload.
        let msg = call("GetGatewayConfig");
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        assert_eq!(
            outcome,
            ControlOutcome::ReplyString(r#"{"bound":true}"#.to_string())
        );

        // ApplyGatewayConfig(json: s) -> handler-shaped reply.
        let mut msg = call("ApplyGatewayConfig");
        msg.append_all((r#"{"hostname":"0.0.0.0"}"#.to_string(),));
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        assert_eq!(s, r#"{"applied":{"hostname":"0.0.0.0"}}"#);

        // ApplyGatewayConfig with a missing argument -> UnknownMethod.
        let msg = call("ApplyGatewayConfig");
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        assert!(matches!(outcome, ControlOutcome::UnknownMethod(_)));

        // RegenerateGatewayToken -> canned token reply.
        let msg = call("RegenerateGatewayToken");
        let mut excl = Exclusions::in_memory();
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        assert_eq!(
            outcome,
            ControlOutcome::ReplyString(r#"{"authToken":"canned"}"#.to_string())
        );
    }

    #[test]
    fn get_focus_digest_roundtrip_via_dispatch() {
        let mut a = Awareness::new();
        let (log, _dir) = audit();
        let publisher = noop_publisher();
        let wake = WakeFacts::new();
        let status = |awareness: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: true,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let call = |member: &str| {
            Message::method_call(
                &dbus::strings::BusName::new("org.example.Caller").unwrap(),
                &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
                &dbus::strings::Interface::new(INTERFACE).unwrap(),
                &dbus::strings::Member::new(member).unwrap(),
            )
        };
        let mut excl = Exclusions::in_memory();
        let msg = call("GetFocusDigest");
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["app"], "test-app");
    }

    #[test]
    fn set_excluded_apps_roundtrip_via_dispatch() {
        let tmpdir = tempfile::tempdir().unwrap();
        let excl_path = tmpdir.path().join("awareness-exclusions.json");
        let mut a = Awareness::new();
        let (log, _audit_dir) = audit();
        let publisher = noop_publisher();
        let wake = WakeFacts::new();
        let status = |awareness: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: true,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let call = |member: &str| {
            Message::method_call(
                &dbus::strings::BusName::new("org.example.Caller").unwrap(),
                &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
                &dbus::strings::Interface::new(INTERFACE).unwrap(),
                &dbus::strings::Member::new(member).unwrap(),
            )
        };
        let mut excl = Exclusions::load(excl_path.clone());
        // Valid list → ok:true, persisted.
        let mut msg = call("SetExcludedApps");
        msg.append_all((r#"["my bank", "secret app"]"#.to_string(),));
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&s).unwrap()["ok"],
            true
        );
        let persisted = std::fs::read_to_string(&excl_path).expect("exclusion file written");
        assert!(persisted.contains("my bank"));
        assert!(excl.is_excluded("My Bank Portal"));
        // Invalid JSON → ok:false, list unchanged.
        let mut msg = call("SetExcludedApps");
        msg.append_all(("not json".to_string(),));
        let outcome = dispatch(
            &msg,
            &mut a,
            &log,
            &mut Ring::with_default_cap(),
            &status,
            &digest_canned,
            &mut excl,
            &gateway_canned,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["ok"], false);
        assert!(
            excl.is_excluded("my bank"),
            "list must survive a failed set"
        );
    }

    #[test]
    fn pause_writes_kill_switch_audit_line() {
        let mut a = Awareness::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        let log = AuditLog::open(path.clone());
        let mut r = Ring::with_default_cap();
        let publisher = noop_publisher();
        pause(true, &mut a, &log, &mut r, &publisher);
        r.push(crate::ring::RingEvent {
            ts_ms: 1,
            source: "lock".into(),
            event: "unlock".into(),
        });
        pause(true, &mut a, &log, &mut r, &publisher);
        assert_eq!(r.len(), 0);
        let contents = std::fs::read_to_string(&path).expect("audit written");
        assert_eq!(contents.lines().count(), 1);
        assert!(contents.contains("awareness: paused (kill switch)"));
        assert!(contents.contains("\"source\":\"system\""));
        assert!(a.paused());
    }
}

#[cfg(test)]
mod tdd_w045_tests {
    use super::*;

    fn w045_audit() -> (AuditLog, tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        (AuditLog::open(path.clone()), dir, path)
    }

    fn w045_audit_json(path: &std::path::Path) -> Vec<serde_json::Value> {
        // AuditLog creates the file lazily on first append; a missing file
        // means nothing has been audited yet.
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => panic!("audit read failed: {e}"),
        };
        text.lines()
            .map(|line| serde_json::from_str(line).expect("audit line is JSON"))
            .collect()
    }

    fn w045_publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    fn w045_subscribed() -> (EventPublisher, anima_channel::EventLane) {
        let bus = anima_channel::EventBus::with_defaults();
        let lane = anima_channel::EventLane::new(bus.lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    }

    fn w045_gateway(req: GatewayRequest) -> String {
        match req {
            GatewayRequest::Get => "gateway-get".to_string(),
            GatewayRequest::Apply(raw) => format!("gateway-apply:{raw}"),
            GatewayRequest::RegenerateToken => "gateway-token".to_string(),
        }
    }

    fn w045_call_at(path: &str, iface: &str, member: &str) -> Message {
        let mut msg = Message::method_call(
            &dbus::strings::BusName::new("org.example.Caller").unwrap(),
            &dbus::strings::Path::new(path).unwrap(),
            &dbus::strings::Interface::new(iface).unwrap(),
            &dbus::strings::Member::new(member).unwrap(),
        );
        // Incoming D-Bus calls always carry a non-zero wire serial; libdbus
        // aborts in dbus_message_set_reply_serial if serial == 0.
        msg.set_serial(1);
        msg
    }

    fn w045_call(member: &str) -> Message {
        w045_call_at(OBJECT_PATH, INTERFACE, member)
    }

    fn w045_run(
        msg: &Message,
        awareness: &mut Awareness,
        audit: &AuditLog,
        ring: &mut Ring,
        exclusions: &mut Exclusions,
        publisher: &EventPublisher,
    ) -> Option<ControlOutcome> {
        let status = |_: &Awareness, ring_count: u64| format!("rc={ring_count}");
        let digest = |_: &Exclusions| "{}".to_string();
        dispatch(
            msg,
            awareness,
            audit,
            ring,
            &status,
            &digest,
            exclusions,
            &w045_gateway,
            publisher,
        )
    }

    fn w045_ring_event() -> crate::ring::RingEvent {
        crate::ring::RingEvent {
            ts_ms: 1,
            source: "media".to_string(),
            event: "media: Playing".to_string(),
        }
    }

    #[test]
    fn handle_method_call_get_status_is_method_return_with_json_body() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();
        let wake = WakeFacts::new();
        let status = |a: &Awareness, ring_count: u64| {
            get_status_json(&StatusContext {
                awareness: a,
                ring_count,
                audit_path: "/tmp/example/audit.jsonl",
                session_bus: true,
                system_bus: false,
                audit_pruned: 0,
                wake: &wake,
            })
        };
        let mut ring = Ring::with_default_cap();
        for _ in 0..3 {
            ring.push(w045_ring_event());
        }
        let digest = |_: &Exclusions| "{}".to_string();
        let mut exclusions = Exclusions::in_memory();
        let reply = handle_method_call(
            &w045_call("GetStatus"),
            &mut awareness,
            &audit,
            &mut ring,
            &status,
            &digest,
            &mut exclusions,
            &w045_gateway,
            &publisher,
        )
        .expect("GetStatus must produce a reply");
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        let body: String = reply.get1().expect("reply carries one string");
        let v: serde_json::Value = serde_json::from_str(&body).expect("body is status JSON");
        assert_eq!(v["protocol"], 1);
        assert_eq!(v["ring_count"], 3);
    }

    #[test]
    fn handle_method_call_pause_is_empty_method_return() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();
        let status = |_: &Awareness, _: u64| "unused".to_string();
        let digest = |_: &Exclusions| "{}".to_string();
        let mut ring = Ring::with_default_cap();
        ring.push(w045_ring_event());
        let mut exclusions = Exclusions::in_memory();
        let mut msg = w045_call("Pause");
        msg.append_all((true,));
        let reply = handle_method_call(
            &msg,
            &mut awareness,
            &audit,
            &mut ring,
            &status,
            &digest,
            &mut exclusions,
            &w045_gateway,
            &publisher,
        )
        .expect("Pause must produce a reply");
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        assert_eq!(reply.get1::<String>(), None, "Pause reply has no arguments");
        assert!(awareness.paused());
        assert_eq!(ring.len(), 0, "kill switch purges the ring");
    }

    #[test]
    fn handle_method_call_unknown_method_is_error_reply() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();
        let status = |_: &Awareness, _: u64| "unused".to_string();
        let digest = |_: &Exclusions| "{}".to_string();
        let mut ring = Ring::with_default_cap();
        let mut exclusions = Exclusions::in_memory();
        let reply = handle_method_call(
            &w045_call("Detonate"),
            &mut awareness,
            &audit,
            &mut ring,
            &status,
            &digest,
            &mut exclusions,
            &w045_gateway,
            &publisher,
        )
        .expect("unknown method must produce an error reply");
        assert_eq!(reply.msg_type(), MessageType::Error);
        let body: String = reply.get1().expect("error reply carries a message string");
        assert!(
            body.contains("unknown method 'Detonate'"),
            "error body names the method, got: {body}"
        );
        assert!(!awareness.paused(), "unknown method mutates no state");
    }

    #[test]
    fn dispatch_drops_signal_wrong_path_and_wrong_interface() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();
        let mut ring = Ring::with_default_cap();
        ring.push(w045_ring_event());

        let signal = Message::signal(
            &dbus::strings::Path::new(OBJECT_PATH).unwrap(),
            &dbus::strings::Interface::new(INTERFACE).unwrap(),
            &dbus::strings::Member::new("GetStatus").unwrap(),
        );
        let wrong_path = w045_call_at("/org/moeru/airi/Other", INTERFACE, "GetStatus");
        let wrong_iface = w045_call_at(OBJECT_PATH, "org.moeru.airi.Other", "GetStatus");
        for msg in [&signal, &wrong_path, &wrong_iface] {
            let mut exclusions = Exclusions::in_memory();
            assert_eq!(
                w045_run(
                    msg,
                    &mut awareness,
                    &audit,
                    &mut ring,
                    &mut exclusions,
                    &publisher
                ),
                None,
                "message not addressed to us must drop silently"
            );
        }
        // The bus wrapper likewise produces no reply for dropped messages.
        let status = |_: &Awareness, _: u64| "unused".to_string();
        let digest = |_: &Exclusions| "{}".to_string();
        let mut exclusions = Exclusions::in_memory();
        assert!(
            handle_method_call(
                &signal,
                &mut awareness,
                &audit,
                &mut ring,
                &status,
                &digest,
                &mut exclusions,
                &w045_gateway,
                &publisher,
            )
            .is_none(),
            "dropped messages get no bus reply"
        );
        assert!(!awareness.paused());
        assert_eq!(ring.len(), 1, "dropped messages must not touch the ring");
    }

    #[test]
    fn dispatch_malformed_arguments_are_unknown_method_with_exact_hints() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();

        // SetSource with the boolean missing (and, separately, wrong types).
        let mut msg = w045_call("SetSource");
        msg.append_all(("media".to_string(),));
        let mut exclusions = Exclusions::in_memory();
        assert_eq!(
            w045_run(
                &msg,
                &mut awareness,
                &audit,
                &mut Ring::with_default_cap(),
                &mut exclusions,
                &publisher,
            ),
            Some(ControlOutcome::UnknownMethod(
                "expected SetSource(source: s, enabled: b)".to_string()
            ))
        );
        assert!(
            awareness.effective_armed(Source::Media),
            "malformed SetSource must not toggle anything"
        );

        let mut msg = w045_call("SetSource");
        msg.append_all((42u32, true));
        let mut exclusions = Exclusions::in_memory();
        assert_eq!(
            w045_run(
                &msg,
                &mut awareness,
                &audit,
                &mut Ring::with_default_cap(),
                &mut exclusions,
                &publisher,
            ),
            Some(ControlOutcome::UnknownMethod(
                "expected SetSource(source: s, enabled: b)".to_string()
            ))
        );

        // Pause with a string where the boolean belongs.
        let mut msg = w045_call("Pause");
        msg.append_all(("true".to_string(),));
        let mut exclusions = Exclusions::in_memory();
        assert_eq!(
            w045_run(
                &msg,
                &mut awareness,
                &audit,
                &mut Ring::with_default_cap(),
                &mut exclusions,
                &publisher,
            ),
            Some(ControlOutcome::UnknownMethod(
                "expected Pause(p: b)".to_string()
            ))
        );
        assert!(
            !awareness.paused(),
            "malformed Pause must not engage the kill switch"
        );

        // SetExcludedApps / ApplyGatewayConfig argument errors.
        let msg = w045_call("SetExcludedApps");
        let mut exclusions = Exclusions::in_memory();
        assert_eq!(
            w045_run(
                &msg,
                &mut awareness,
                &audit,
                &mut Ring::with_default_cap(),
                &mut exclusions,
                &publisher,
            ),
            Some(ControlOutcome::UnknownMethod(
                "expected SetExcludedApps(json: s)".to_string()
            ))
        );

        let mut msg = w045_call("ApplyGatewayConfig");
        msg.append_all((true,));
        let mut exclusions = Exclusions::in_memory();
        assert_eq!(
            w045_run(
                &msg,
                &mut awareness,
                &audit,
                &mut Ring::with_default_cap(),
                &mut exclusions,
                &publisher,
            ),
            Some(ControlOutcome::UnknownMethod(
                "expected ApplyGatewayConfig(json: s)".to_string()
            ))
        );
    }

    #[test]
    fn pause_resume_only_on_transition_and_ring_survives_resume() {
        let mut awareness = Awareness::new();
        let (audit, _dir, path) = w045_audit();
        let (publisher, lane) = w045_subscribed();
        let mut ring = Ring::with_default_cap();

        // Resume while never paused: no publish, no audit.
        pause(false, &mut awareness, &audit, &mut ring, &publisher);
        assert!(lane.is_empty());
        assert!(
            w045_audit_json(&path).is_empty(),
            "no-op resume writes no audit line"
        );

        pause(true, &mut awareness, &audit, &mut ring, &publisher);
        // Lockdown evidence enters the ring even while user-paused.
        ring.push(w045_ring_event());
        // Resume: the ring is NOT cleared on the way back up.
        pause(false, &mut awareness, &audit, &mut ring, &publisher);
        assert!(!awareness.paused());
        assert_eq!(ring.len(), 1, "resume must preserve ring evidence");
        // A second resume is a no-op (no extra audit line or event).
        pause(false, &mut awareness, &audit, &mut ring, &publisher);

        let events = lane.drain();
        assert_eq!(events.len(), 2, "only the two real transitions publish");
        let anima_channel::EventPayload::PresenceChanged(paused) = &events[0].data else {
            panic!("expected PresenceChanged payload");
        };
        assert_eq!(
            (paused.subject.as_str(), paused.state.as_str()),
            ("awareness", "paused")
        );
        let anima_channel::EventPayload::PresenceChanged(resumed) = &events[1].data else {
            panic!("expected PresenceChanged payload");
        };
        assert_eq!(
            (resumed.subject.as_str(), resumed.state.as_str()),
            ("awareness", "resumed")
        );

        let lines = w045_audit_json(&path);
        let audit_events: Vec<&str> = lines.iter().map(|v| v["event"].as_str().unwrap()).collect();
        assert_eq!(
            audit_events,
            vec!["awareness: paused (kill switch)", "awareness: resumed"]
        );
        assert!(lines.iter().all(|v| v["source"] == "system"));
    }

    #[test]
    fn set_source_idempotent_no_event_but_still_audits_and_names_are_exact() {
        let mut awareness = Awareness::new();
        let (audit, _dir, path) = w045_audit();
        let (publisher, lane) = w045_subscribed();

        // Arming an already-armed source: ok, audited, but no presence event.
        let reply = set_source_json("media", true, &mut awareness, &audit, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"],
            true
        );
        assert!(lane.is_empty(), "no transition -> no presence event");

        // Disarm (real transition -> one event), then disarm again (no event).
        let reply = set_source_json("media", false, &mut awareness, &audit, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"],
            true
        );
        assert_eq!(lane.drain().len(), 1);
        let reply = set_source_json("media", false, &mut awareness, &audit, &publisher);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"],
            true
        );
        assert!(lane.is_empty(), "repeated disarm publishes nothing");
        assert!(!awareness.effective_armed(Source::Media));

        // Every accepted call audits, even idempotent ones.
        let lines = w045_audit_json(&path);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|v| v["source"] == "media"));

        // Names are exact: case, surrounding space, and empty are unknown,
        // leave state untouched, and publish nothing.
        for bad in ["Power", "POWER", " power", ""] {
            let reply = set_source_json(bad, false, &mut awareness, &audit, &publisher);
            let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(v["ok"], false, "{bad:?} must be rejected");
            assert!(
                v["error"]
                    .as_str()
                    .unwrap()
                    .contains("expected one of: sleep, lock"),
                "error lists valid names, got: {v}"
            );
        }
        assert!(awareness.effective_armed(Source::Power));
        assert!(lane.is_empty());
        assert_eq!(
            w045_audit_json(&path).len(),
            3,
            "rejections write no audit line"
        );
    }

    #[test]
    fn get_status_with_all_sources_disarmed_reports_flags_without_paused() {
        let mut awareness = Awareness::new();
        let (audit, _dir, _path) = w045_audit();
        let publisher = w045_publisher();
        for src in Source::ALL {
            let reply = set_source_json(src.name(), false, &mut awareness, &audit, &publisher);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"],
                true,
                "{} must be accepted",
                src.name()
            );
        }
        let wake = WakeFacts::new();
        let text = get_status_json(&StatusContext {
            awareness: &awareness,
            ring_count: 0,
            audit_path: "/tmp/a\"quoted\\path.jsonl",
            session_bus: false,
            system_bus: false,
            audit_pruned: u64::MAX,
            wake: &wake,
        });
        let v: serde_json::Value = serde_json::from_str(&text).expect("quotes escaped, valid JSON");
        for src in Source::ALL {
            assert_eq!(
                v["sources"][src.name()],
                false,
                "{} flag disarmed",
                src.name()
            );
        }
        // Per-source disarm is not the kill switch / lockdown.
        assert_eq!(v["paused"], false);
        assert_eq!(v["paused_by"], "");
        assert_eq!(v["audit_path"], "/tmp/a\"quoted\\path.jsonl");
        assert_eq!(v["audit_pruned"], serde_json::json!(u64::MAX));
        assert_eq!(v["ring_count"], 0);
    }

    #[test]
    fn set_excluded_apps_failure_via_dispatch_writes_no_audit() {
        let mut awareness = Awareness::new();
        let (audit, _dir, path) = w045_audit();
        let publisher = w045_publisher();
        let mut exclusions = Exclusions::in_memory();

        let mut msg = w045_call("SetExcludedApps");
        msg.append_all((r#"["my bank"]"#.to_string(),));
        let outcome = w045_run(
            &msg,
            &mut awareness,
            &audit,
            &mut Ring::with_default_cap(),
            &mut exclusions,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&s).unwrap()["ok"],
            true
        );
        let lines = w045_audit_json(&path);
        assert_eq!(lines.len(), 1, "successful set audits exactly once");
        assert_eq!(lines[0]["event"], "screen: excluded apps updated");
        assert!(
            lines[0]["detail"]
                .as_str()
                .unwrap()
                .contains("1 user exclusion(s)"),
            "audit detail counts user entries, got: {lines:?}"
        );

        // Invalid JSON: ok:false reply, no new audit line, old list intact.
        let mut msg = w045_call("SetExcludedApps");
        msg.append_all(("not json".to_string(),));
        let outcome = w045_run(
            &msg,
            &mut awareness,
            &audit,
            &mut Ring::with_default_cap(),
            &mut exclusions,
            &publisher,
        )
        .expect("dispatch");
        let ControlOutcome::ReplyString(s) = outcome else {
            panic!("expected ReplyString, got {outcome:?}");
        };
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(w045_audit_json(&path).len(), 1, "failed set must not audit");
        assert!(exclusions.is_excluded("My Bank Portal"));
    }
}
