// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the observer parsers in
//! `crates/anima-daemon/src/observe/`.
//!
//! Exercises MPRIS playback status, NetworkManager state, systemd1
//! JobRemoved, logind PrepareForSleep, screensaver ActiveChanged, UPower
//! OnBattery parsing, and the `parse_signal` dispatch / MATCH_RULES routing.
//!
//! Only the public surface of each observe sub-module is exercised. No real
//! D-Bus calls are made; all messages are constructed locally.

#[path = "../src/state.rs"]
mod state;

#[path = "../src/redact.rs"]
mod redact;

#[path = "../src/observe/mod.rs"]
mod observe;

use dbus::{arg::PropMap, arg::Variant, Message};
use observe::{
    logind::{parse as logind_parse, MATCH_RULE as LOGIND_RULE},
    mpris::{parse as mpris_parse, MATCH_RULE as MPRIS_RULE, PLAYER_INTERFACE},
    network::{parse as network_parse, MATCH_RULE as NM_RULE},
    parse_signal,
    screensaver::{parse as screensaver_parse, RULE_FREEDESKTOP, RULE_GNOME, RULE_KDE},
    systemd1::{parse as systemd1_parse, UnitJob, MATCH_RULE as SYSTEMD_RULE},
    upower::{parse as upower_parse, MATCH_RULE as UPOWER_RULE},
    Bus, LockdownChange,
};
use state::Source;
use std::collections::HashMap;

fn mpris_signal(arg0: &str, status: &str) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "PlaybackStatus".to_string(),
        Variant(Box::new(status.to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/mpris/MediaPlayer2/player",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((arg0.to_string(), props, Vec::<String>::new()));
    msg
}

fn nm_signal(state: u64) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new(state) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.NetworkManager".to_string(),
        props,
        Vec::<String>::new(),
    ));
    msg
}

fn upower_signal(on_battery: bool) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new(on_battery) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/UPower",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.UPower".to_string(),
        props,
        Vec::<String>::new(),
    ));
    msg
}

fn logind_signal(suspending: bool) -> Message {
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all((suspending,));
    msg
}

fn screensaver_signal(iface: &str, active: bool) -> Message {
    let mut msg = Message::new_signal("/org/freedesktop/ScreenSaver", iface, "ActiveChanged")
        .expect("signal");
    msg.append_all((active,));
    msg
}

fn job_removed_signal(id: u32, unit: &str, job_type: &str, result: &str) -> Message {
    let mut msg = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "JobRemoved",
    )
    .expect("signal");
    msg.append_all((
        id,
        unit.to_string(),
        job_type.to_string(),
        result.to_string(),
    ));
    msg
}

#[test]
fn mpris_playback_status_parses_and_truncates() {
    for status in ["Playing", "Paused", "Stopped"] {
        let msg = mpris_signal(PLAYER_INTERFACE, status);
        let o = mpris_parse(&msg).expect("should parse");
        assert_eq!(o.text, format!("media: {status}"));
        assert_eq!(o.source, Source::Media);
        assert_eq!(o.lockdown, None);
    }

    // Non-standard status kept, truncated at 32 chars with ellipsis.
    let long = "X".repeat(40);
    let msg = mpris_signal(PLAYER_INTERFACE, &long);
    let o = mpris_parse(&msg).expect("should parse");
    assert_eq!(o.text, format!("media: {}…", "X".repeat(32)));

    // Exactly 32 chars: no truncation marker.
    let exactly32 = "X".repeat(32);
    let msg = mpris_signal(PLAYER_INTERFACE, &exactly32);
    let o = mpris_parse(&msg).expect("should parse");
    assert_eq!(o.text, format!("media: {exactly32}"));

    // Wrong arg0 dropped.
    assert!(mpris_parse(&mpris_signal("org.mpris.MediaPlayer2.PlayerX", "Playing")).is_none());

    // Missing PlaybackStatus dropped.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "Volume".to_string(),
        Variant(Box::new(0.5f64) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/mpris/MediaPlayer2/player",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((PLAYER_INTERFACE.to_string(), props, Vec::<String>::new()));
    assert!(mpris_parse(&msg).is_none());
}

#[test]
fn network_state_online_and_numeric() {
    // 70 = NM_STATE_CONNECTED_GLOBAL → "network: online".
    let o = network_parse(&nm_signal(70)).expect("parse");
    assert_eq!(o.text, "network: online");
    assert_eq!(o.source, Source::Network);
    assert_eq!(o.lockdown, None);

    // Anything else reported numerically.
    for n in [0u64, 30, 69, 71, 100, 999] {
        let o = network_parse(&nm_signal(n)).expect("parse");
        assert_eq!(o.text, format!("network: state {n}"));
        assert_eq!(o.source, Source::Network);
        assert_eq!(o.lockdown, None);
    }

    // Wrong arg0 dropped.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new(70u64) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.other.Thing".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(network_parse(&msg).is_none());

    // Missing State dropped.
    let mut msg = Message::new_signal(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.NetworkManager".to_string(),
        HashMap::<String, Variant<Box<dyn dbus::arg::RefArg>>>::new(),
        Vec::<String>::new(),
    ));
    assert!(network_parse(&msg).is_none());

    // Wrong-typed State dropped.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new("online".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.NetworkManager".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(network_parse(&msg).is_none());
}

#[test]
fn systemd1_job_removed_outcomes_and_api() {
    // Done → count-only, no event text.
    let job =
        systemd1_parse(&job_removed_signal(42, "nginx.service", "start", "done")).expect("parse");
    assert_eq!(
        job,
        UnitJob::Done {
            unit: "nginx.service".to_string()
        }
    );
    assert_eq!(job.unit(), "nginx.service");
    assert_eq!(job.event_text(), None);

    // Failed → always ring + audit.
    let job =
        systemd1_parse(&job_removed_signal(7, "backup.service", "start", "failed")).expect("parse");
    assert_eq!(
        job,
        UnitJob::Failed {
            unit: "backup.service".to_string(),
            result: "failed".to_string(),
        }
    );
    assert_eq!(job.unit(), "backup.service");
    assert_eq!(
        job.event_text().as_deref(),
        Some("unit: backup.service failed (failed)")
    );

    // All non-done results are failures.
    for result in ["timeout", "dependency", "canceled", "skipped", "failed"] {
        let job =
            systemd1_parse(&job_removed_signal(1, "u.service", "start", result)).expect("parse");
        assert!(matches!(job, UnitJob::Failed { .. }), "result {result}");
    }

    // Empty unit or result dropped.
    assert!(systemd1_parse(&job_removed_signal(1, "", "start", "done")).is_none());
    assert!(systemd1_parse(&job_removed_signal(1, "u.service", "start", "")).is_none());

    // Wrong interface dropped.
    let mut wrong = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.example.Nope",
        "JobRemoved",
    )
    .expect("signal");
    wrong.append_all((
        1u32,
        "u.service".to_string(),
        "start".to_string(),
        "done".to_string(),
    ));
    assert!(systemd1_parse(&wrong).is_none());

    // Wrong member dropped.
    let mut wrong = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "JobNew",
    )
    .expect("signal");
    wrong.append_all((
        1u32,
        "u.service".to_string(),
        "start".to_string(),
        "done".to_string(),
    ));
    assert!(systemd1_parse(&wrong).is_none());
}

#[test]
fn lockdown_sources_logind_and_screensaver() {
    // logind: true → suspend/sleep, false → wake.
    let s = logind_parse(&logind_signal(true)).expect("suspend");
    assert_eq!(s.text, "sleep: suspending");
    assert_eq!(s.source, Source::Sleep);
    assert_eq!(s.lockdown, Some(LockdownChange::Sleep));

    let w = logind_parse(&logind_signal(false)).expect("wake");
    assert_eq!(w.text, "power: wake");
    assert_eq!(w.source, Source::Sleep);
    assert_eq!(w.lockdown, Some(LockdownChange::Wake));

    // Wrong body type dropped.
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all(("true",));
    assert!(logind_parse(&msg).is_none());

    // screensaver: all three known interfaces, lock and unlock.
    for iface in [
        "org.freedesktop.ScreenSaver",
        "org.gnome.ScreenSaver",
        "org.kde.ScreenSaver",
    ] {
        let locked = screensaver_parse(&screensaver_signal(iface, true)).expect("lock");
        assert_eq!(locked.text, "lock: locked");
        assert_eq!(locked.source, Source::Lock);
        assert_eq!(locked.lockdown, Some(LockdownChange::Lock));

        let unlocked = screensaver_parse(&screensaver_signal(iface, false)).expect("unlock");
        assert_eq!(unlocked.text, "lock: unlocked");
        assert_eq!(unlocked.source, Source::Lock);
        assert_eq!(unlocked.lockdown, Some(LockdownChange::Unlock));
    }

    // Unknown interface dropped.
    assert!(screensaver_parse(&screensaver_signal("com.example.ScreenSaver", true)).is_none());

    // Wrong member dropped.
    let mut msg = Message::new_signal(
        "/org/freedesktop/ScreenSaver",
        "org.gnome.ScreenSaver",
        "SessionIdle",
    )
    .expect("signal");
    msg.append_all((true,));
    assert!(screensaver_parse(&msg).is_none());
}

#[test]
fn upower_on_battery_and_ac() {
    // OnBattery(true) → "power: on battery".
    let b = upower_parse(&upower_signal(true)).expect("parse");
    assert_eq!(b.text, "power: on battery");
    assert_eq!(b.source, Source::Power);
    assert_eq!(b.lockdown, None);

    // OnBattery(false) → "power: on AC".
    let a = upower_parse(&upower_signal(false)).expect("parse");
    assert_eq!(a.text, "power: on AC");
    assert_eq!(a.source, Source::Power);
    assert_eq!(a.lockdown, None);

    // Non-boolean OnBattery dropped.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new("true".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/UPower",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.UPower".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(upower_parse(&msg).is_none());

    // Wrong arg0 dropped.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new(true) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_signal(
        "/org/freedesktop/UPower",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("signal");
    msg.append_all((
        "org.freedesktop.other.Thing".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(upower_parse(&msg).is_none());
}

#[test]
fn parse_signal_dispatch_and_match_rules() {
    // Unknown signal dropped on both buses.
    let unknown = Message::new_signal("/org/test", "org.test.Unknown", "Nothing").expect("signal");
    assert_eq!(parse_signal(Bus::Session, &unknown), None);
    assert_eq!(parse_signal(Bus::System, &unknown), None);

    // Cross-bus isolation: same unknown signal, same None result.
    assert_eq!(
        parse_signal(Bus::Session, &unknown),
        parse_signal(Bus::System, &unknown)
    );

    // Session bus dispatches MPRIS.
    let mpris_msg = mpris_signal(PLAYER_INTERFACE, "Playing");
    let o = parse_signal(Bus::Session, &mpris_msg).expect("session MPRIS");
    assert_eq!(o.source, Source::Media);
    assert_eq!(o.text, "media: Playing");
    assert_eq!(o.lockdown, None);

    // Same MPRIS signal on system bus → None (different chain).
    assert_eq!(parse_signal(Bus::System, &mpris_msg), None);

    // System bus dispatches logind.
    let logind_msg = logind_signal(true);
    let o = parse_signal(Bus::System, &logind_msg).expect("system logind");
    assert_eq!(o.source, Source::Sleep);
    assert_eq!(o.text, "sleep: suspending");
    assert_eq!(o.lockdown, Some(LockdownChange::Sleep));

    // Same logind signal on session bus → None.
    assert_eq!(parse_signal(Bus::Session, &logind_msg), None);

    // System bus dispatches network.
    let nm_msg = nm_signal(70);
    let o = parse_signal(Bus::System, &nm_msg).expect("system network");
    assert_eq!(o.source, Source::Network);
    assert_eq!(o.text, "network: online");

    // System bus dispatches upower.
    let up_msg = upower_signal(true);
    let o = parse_signal(Bus::System, &up_msg).expect("system upower");
    assert_eq!(o.source, Source::Power);
    assert_eq!(o.text, "power: on battery");

    // MATCH_RULES route each source to documented bus.
    let bus_for = |needle: Source| -> Option<Bus> {
        observe::MATCH_RULES
            .iter()
            .find(|(s, _, _)| *s == needle)
            .map(|(_, b, _)| *b)
    };
    assert_eq!(bus_for(Source::Media), Some(Bus::Session));
    assert_eq!(bus_for(Source::Lock), Some(Bus::Session));
    assert_eq!(bus_for(Source::Sleep), Some(Bus::System));
    assert_eq!(bus_for(Source::Network), Some(Bus::System));
    assert_eq!(bus_for(Source::Power), Some(Bus::System));
    assert_eq!(bus_for(Source::Units), Some(Bus::System));

    // Match rules reference the expected interfaces/members.
    assert!(MPRIS_RULE.contains("org.mpris.MediaPlayer2.Player"));
    assert!(NM_RULE.contains("org.freedesktop.NetworkManager"));
    assert!(UPOWER_RULE.contains("org.freedesktop.UPower"));
    assert!(LOGIND_RULE.contains("PrepareForSleep"));
    assert!(SYSTEMD_RULE.contains("JobRemoved"));
    assert!(RULE_FREEDESKTOP.contains("ActiveChanged"));
    assert!(RULE_GNOME.contains("ActiveChanged"));
    assert!(RULE_KDE.contains("ActiveChanged"));

    // Observed shape: lockdown only for lock/sleep sources.
    let lock_obs =
        screensaver_parse(&screensaver_signal("org.gnome.ScreenSaver", true)).expect("parse");
    assert_eq!(lock_obs.lockdown, Some(LockdownChange::Lock));
    let sleep_obs = logind_parse(&logind_signal(true)).expect("parse");
    assert_eq!(sleep_obs.lockdown, Some(LockdownChange::Sleep));
    let media_obs = mpris_parse(&mpris_signal(PLAYER_INTERFACE, "Playing")).expect("parse");
    assert_eq!(media_obs.lockdown, None);
    let net_obs = network_parse(&nm_signal(70)).expect("parse");
    assert_eq!(net_obs.lockdown, None);
    let pow_obs = upower_parse(&upower_signal(false)).expect("parse");
    assert_eq!(pow_obs.lockdown, None);
}
