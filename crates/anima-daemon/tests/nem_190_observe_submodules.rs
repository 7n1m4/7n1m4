// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the pure parsing/state helpers in
//! `crates/anima-daemon/src/observe/{upower,network,screensaver,mpris,systemd1,logind}.rs`.
//!
//! All messages are constructed in-memory; no live D-Bus is required.
//! All bus input is untrusted: parsers re-verify interface/member/arg0 and
//! never index without checks.

#[path = "../src/state.rs"]
mod state;

#[path = "../src/redact.rs"]
mod redact;

#[path = "../src/observe/mod.rs"]
mod observe;

use dbus::{
    arg::{PropMap, Variant},
    strings::BusName,
    Message,
};
use observe::logind;
use observe::mpris;
use observe::network;
use observe::screensaver;
use observe::systemd1;
use observe::upower;
use observe::{Bus, LockdownChange};
use state::Source;
use std::collections::HashMap;

// --- Message builders ---

fn props_changed(path: &str, arg0: &str, props: PropMap) -> Message {
    let mut msg = Message::new_signal(path, "org.freedesktop.DBus.Properties", "PropertiesChanged")
        .expect("signal");
    msg.append_all((arg0.to_string(), props, Vec::<String>::new()));
    msg
}

fn upower_msg(on_battery: bool) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new(on_battery) as Box<dyn dbus::arg::RefArg>),
    );
    props_changed("/org/freedesktop/UPower", "org.freedesktop.UPower", props)
}

fn network_msg(state: u64) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new(state) as Box<dyn dbus::arg::RefArg>),
    );
    props_changed(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
        props,
    )
}

fn screensaver_msg(iface: &str, active: bool) -> Message {
    let mut msg = Message::new_signal("/org/freedesktop/ScreenSaver", iface, "ActiveChanged")
        .expect("signal");
    msg.append_all((active,));
    msg
}

fn logind_msg(suspending: bool) -> Message {
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all((suspending,));
    msg
}

fn mpris_msg(status: &str) -> Message {
    let mut props: PropMap = HashMap::new();
    props.insert(
        "PlaybackStatus".to_string(),
        Variant(Box::new(status.to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    props_changed(
        "/org/mpris/MediaPlayer2/player",
        "org.mpris.MediaPlayer2.Player",
        props,
    )
}

fn systemd1_msg(unit: &str, result: &str) -> Message {
    let mut msg = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "JobRemoved",
    )
    .expect("signal");
    msg.append_all((
        99u32,
        unit.to_string(),
        "start".to_string(),
        result.to_string(),
    ));
    msg
}

fn with_sender(mut msg: Message, sender: &str) -> Message {
    msg.set_sender(Some(BusName::new(sender).unwrap()));
    msg
}

// --- Tests ---

#[test]
fn upower_battery_transitions_and_rejections() {
    // On battery.
    let obs = upower::parse(&upower_msg(true)).expect("on battery parses");
    assert_eq!(obs.source, Source::Power);
    assert_eq!(obs.text, "power: on battery");
    assert_eq!(obs.lockdown, None);

    // On AC.
    let obs = upower::parse(&upower_msg(false)).expect("on AC parses");
    assert_eq!(obs.source, Source::Power);
    assert_eq!(obs.text, "power: on AC");
    assert_eq!(obs.lockdown, None);

    // Non-boolean OnBattery is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new("yes".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(upower::parse(&props_changed(
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
        props,
    ))
    .is_none());

    // Missing OnBattery property is rejected.
    let props: PropMap = HashMap::new();
    assert!(upower::parse(&props_changed(
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
        props,
    ))
    .is_none());

    // Wrong arg0 interface is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new(true) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(upower::parse(&props_changed(
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower.Device",
        props,
    ))
    .is_none());

    // Wrong sender is rejected.
    assert!(upower::parse(&with_sender(upower_msg(true), "org.freedesktop.other")).is_none());

    // Non-signal message is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "OnBattery".to_string(),
        Variant(Box::new(true) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_method_call(
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("method call");
    msg.append_all((
        "org.freedesktop.UPower".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(upower::parse(&msg).is_none());
}

#[test]
fn network_state_online_numeric_and_rejections() {
    // State 70 = online.
    let obs = network::parse(&network_msg(70)).expect("70 parses");
    assert_eq!(obs.source, Source::Network);
    assert_eq!(obs.text, "network: online");
    assert_eq!(obs.lockdown, None);

    // Other states are reported numerically.
    for n in [0u64, 30, 69, 71, 100] {
        let obs = network::parse(&network_msg(n)).expect("numeric state parses");
        assert_eq!(obs.text, format!("network: state {n}"));
        assert_eq!(obs.source, Source::Network);
    }

    // Missing State property is rejected.
    let props: PropMap = HashMap::new();
    assert!(network::parse(&props_changed(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
        props,
    ))
    .is_none());

    // Wrongly typed State (string) is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new("online".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(network::parse(&props_changed(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
        props,
    ))
    .is_none());

    // Wrong arg0 interface is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new(70u64) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(network::parse(&props_changed(
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.other.Thing",
        props,
    ))
    .is_none());

    // Wrong sender is rejected.
    assert!(network::parse(&with_sender(network_msg(70), "org.freedesktop.other")).is_none());

    // Non-signal message is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "State".to_string(),
        Variant(Box::new(70u64) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_method_call(
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("method call");
    msg.append_all((
        "org.freedesktop.NetworkManager".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(network::parse(&msg).is_none());
}

#[test]
fn screensaver_lock_unlock_all_interfaces_and_rejections() {
    for iface in [
        "org.freedesktop.ScreenSaver",
        "org.gnome.ScreenSaver",
        "org.kde.ScreenSaver",
    ] {
        let locked = screensaver::parse(&screensaver_msg(iface, true)).expect("lock parses");
        assert_eq!(locked.source, Source::Lock);
        assert_eq!(locked.text, "lock: locked");
        assert_eq!(locked.lockdown, Some(LockdownChange::Lock));

        let unlocked = screensaver::parse(&screensaver_msg(iface, false)).expect("unlock parses");
        assert_eq!(unlocked.source, Source::Lock);
        assert_eq!(unlocked.text, "lock: unlocked");
        assert_eq!(unlocked.lockdown, Some(LockdownChange::Unlock));
    }

    // Unknown interface is rejected.
    assert!(screensaver::parse(&screensaver_msg("com.example.ScreenSaver", true)).is_none());

    // Wrong member is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
        "SessionIdle",
    )
    .expect("signal");
    msg.append_all((true,));
    assert!(screensaver::parse(&msg).is_none());

    // Non-bool argument is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
        "ActiveChanged",
    )
    .expect("signal");
    msg.append_all((7u32,));
    assert!(screensaver::parse(&msg).is_none());

    // Missing argument is rejected.
    let msg = Message::new_signal(
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
        "ActiveChanged",
    )
    .expect("signal");
    assert!(screensaver::parse(&msg).is_none());

    // Non-signal message is rejected.
    let mut msg = Message::new_method_call(
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
        "ActiveChanged",
    )
    .expect("method call");
    msg.append_all((true,));
    assert!(screensaver::parse(&msg).is_none());
}

#[test]
fn mpris_playback_statuses_truncation_and_rejections() {
    for status in ["Playing", "Paused", "Stopped"] {
        let obs = mpris::parse(&mpris_msg(status)).expect("status parses");
        assert_eq!(obs.source, Source::Media);
        assert_eq!(obs.text, format!("media: {status}"));
        assert_eq!(obs.lockdown, None);
    }

    // Non-standard short status is kept verbatim.
    let obs = mpris::parse(&mpris_msg("Buffering")).expect("Buffering parses");
    assert_eq!(obs.text, "media: Buffering");

    // Long non-standard status is truncated at 32 chars with ellipsis.
    let long = "X".repeat(40);
    let obs = mpris::parse(&mpris_msg(&long)).expect("long status parses");
    assert_eq!(obs.text, format!("media: {}…", "X".repeat(32)));

    // Case-sensitive: lowercase is not a standard arm, kept as-is.
    let obs = mpris::parse(&mpris_msg("playing")).expect("lowercase parses");
    assert_eq!(obs.text, "media: playing");

    // Wrong arg0 interface is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "PlaybackStatus".to_string(),
        Variant(Box::new("Playing".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(mpris::parse(&props_changed(
        "/org/mpris/MediaPlayer2/player",
        "org.mpris.MediaPlayer2.PlayerX",
        props,
    ))
    .is_none());

    // Missing PlaybackStatus property is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "Volume".to_string(),
        Variant(Box::new(0.5f64) as Box<dyn dbus::arg::RefArg>),
    );
    assert!(mpris::parse(&props_changed(
        "/org/mpris/MediaPlayer2/player",
        "org.mpris.MediaPlayer2.Player",
        props,
    ))
    .is_none());

    // Non-signal message is rejected.
    let mut props: PropMap = HashMap::new();
    props.insert(
        "PlaybackStatus".to_string(),
        Variant(Box::new("Playing".to_string()) as Box<dyn dbus::arg::RefArg>),
    );
    let mut msg = Message::new_method_call(
        "org.mpris.MediaPlayer2",
        "/org/mpris/MediaPlayer2/player",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .expect("method call");
    msg.append_all((
        "org.mpris.MediaPlayer2.Player".to_string(),
        props,
        Vec::<String>::new(),
    ));
    assert!(mpris::parse(&msg).is_none());
}

#[test]
fn systemd1_done_failed_and_rejections() {
    // Done is counted, never an event.
    let job = systemd1::parse(&systemd1_msg("backup.service", "done")).expect("done parses");
    assert_eq!(
        job,
        systemd1::UnitJob::Done {
            unit: "backup.service".to_string()
        }
    );
    assert_eq!(job.unit(), "backup.service");
    assert_eq!(job.event_text(), None);

    // Failures always produce event text.
    for result in ["failed", "timeout", "canceled", "dependency", "skipped"] {
        let job = systemd1::parse(&systemd1_msg("nginx.service", result)).expect("failure parses");
        assert!(
            matches!(job, systemd1::UnitJob::Failed { .. }),
            "result {result}"
        );
        assert_eq!(job.unit(), "nginx.service");
        assert_eq!(
            job.event_text().as_deref(),
            Some(format!("unit: nginx.service failed ({result})").as_str())
        );
    }

    // Empty unit is dropped.
    assert!(systemd1::parse(&systemd1_msg("", "done")).is_none());
    assert!(systemd1::parse(&systemd1_msg("", "failed")).is_none());

    // Empty result is dropped.
    assert!(systemd1::parse(&systemd1_msg("u.service", "")).is_none());

    // Wrong interface is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.example.Nope",
        "JobRemoved",
    )
    .expect("signal");
    msg.append_all((
        1u32,
        "u.service".to_string(),
        "start".to_string(),
        "done".to_string(),
    ));
    assert!(systemd1::parse(&msg).is_none());

    // Wrong member is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "JobNew",
    )
    .expect("signal");
    msg.append_all((
        1u32,
        "u.service".to_string(),
        "start".to_string(),
        "done".to_string(),
    ));
    assert!(systemd1::parse(&msg).is_none());

    // Missing trailing arg is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "JobRemoved",
    )
    .expect("signal");
    msg.append_all((1u32, "u.service".to_string()));
    assert!(systemd1::parse(&msg).is_none());

    // Non-signal message is rejected.
    let call = Message::method_call(
        &BusName::new("org.example.Caller").unwrap(),
        &dbus::strings::Path::new("/org/freedesktop/systemd1").unwrap(),
        &dbus::strings::Interface::new("org.freedesktop.systemd1.Manager").unwrap(),
        &dbus::strings::Member::new("JobRemoved").unwrap(),
    );
    assert!(systemd1::parse(&call).is_none());
}

#[test]
fn logind_suspend_wake_and_rejections() {
    // Suspend (true).
    let obs = logind::parse(&logind_msg(true)).expect("suspend parses");
    assert_eq!(obs.source, Source::Sleep);
    assert_eq!(obs.text, "sleep: suspending");
    assert_eq!(obs.lockdown, Some(LockdownChange::Sleep));

    // Wake (false).
    let obs = logind::parse(&logind_msg(false)).expect("wake parses");
    assert_eq!(obs.source, Source::Sleep);
    assert_eq!(obs.text, "power: wake");
    assert_eq!(obs.lockdown, Some(LockdownChange::Wake));

    // Wrong interface is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Session",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all((true,));
    assert!(logind::parse(&msg).is_none());

    // Wrong member is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForShutdown",
    )
    .expect("signal");
    msg.append_all((true,));
    assert!(logind::parse(&msg).is_none());

    // Non-bool argument (string) is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all(("true",));
    assert!(logind::parse(&msg).is_none());

    // Non-bool argument (u32) is rejected.
    let mut msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    msg.append_all((1u32,));
    assert!(logind::parse(&msg).is_none());

    // Missing argument is rejected.
    let msg = Message::new_signal(
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("signal");
    assert!(logind::parse(&msg).is_none());

    // Non-signal message is rejected.
    let mut msg = Message::new_method_call(
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    )
    .expect("method call");
    msg.append_all((true,));
    assert!(logind::parse(&msg).is_none());
}

#[test]
fn match_rule_constants_are_scoped_and_unique() {
    assert!(upower::MATCH_RULE.contains("sender='org.freedesktop.UPower'"));
    assert!(upower::MATCH_RULE.contains("arg0='org.freedesktop.UPower'"));
    assert!(upower::MATCH_RULE.contains("interface='org.freedesktop.DBus.Properties'"));
    assert!(upower::MATCH_RULE.contains("member='PropertiesChanged'"));
    assert!(upower::MATCH_RULE.contains("type='signal'"));

    assert!(network::MATCH_RULE.contains("sender='org.freedesktop.NetworkManager'"));
    assert!(network::MATCH_RULE.contains("arg0='org.freedesktop.NetworkManager'"));
    assert!(network::MATCH_RULE.contains("interface='org.freedesktop.DBus.Properties'"));
    assert!(network::MATCH_RULE.contains("member='PropertiesChanged'"));
    assert!(network::MATCH_RULE.contains("type='signal'"));

    assert!(screensaver::RULE_FREEDESKTOP.contains("org.freedesktop.ScreenSaver"));
    assert!(screensaver::RULE_GNOME.contains("org.gnome.ScreenSaver"));
    assert!(screensaver::RULE_KDE.contains("org.kde.ScreenSaver"));
    for rule in [
        screensaver::RULE_FREEDESKTOP,
        screensaver::RULE_GNOME,
        screensaver::RULE_KDE,
    ] {
        assert!(rule.contains("type='signal'"));
        assert!(rule.contains("member='ActiveChanged'"));
    }

    assert!(mpris::MATCH_RULE.contains("arg0='org.mpris.MediaPlayer2.Player'"));
    assert!(mpris::MATCH_RULE.contains("interface='org.freedesktop.DBus.Properties'"));
    assert!(mpris::MATCH_RULE.contains("member='PropertiesChanged'"));
    assert!(mpris::MATCH_RULE.contains("type='signal'"));

    assert!(systemd1::MATCH_RULE.contains("interface='org.freedesktop.systemd1.Manager'"));
    assert!(systemd1::MATCH_RULE.contains("member='JobRemoved'"));
    assert!(systemd1::MATCH_RULE.contains("type='signal'"));

    assert!(logind::MATCH_RULE.contains("interface='org.freedesktop.login1.Manager'"));
    assert!(logind::MATCH_RULE.contains("member='PrepareForSleep'"));
    assert!(logind::MATCH_RULE.contains("sender='org.freedesktop.login1'"));
    assert!(logind::MATCH_RULE.contains("type='signal'"));
}

#[test]
fn parse_signal_does_not_cross_buses() {
    // A session-bus MPRIS signal must not leak through the system chain.
    let msg = mpris_msg("Playing");
    let session_obs = observe::parse_signal(Bus::Session, &msg);
    assert!(session_obs.is_some());
    let system_obs = observe::parse_signal(Bus::System, &msg);
    assert!(system_obs.is_none());

    // A system-bus logind signal must not leak through the session chain.
    let msg = logind_msg(true);
    let system_obs = observe::parse_signal(Bus::System, &msg);
    assert!(system_obs.is_some());
    let session_obs = observe::parse_signal(Bus::Session, &msg);
    assert!(session_obs.is_none());

    // Unknown signal is dropped on both buses.
    let unknown = Message::new_signal("/org/test", "org.test.Unknown", "Nothing").expect("signal");
    assert_eq!(observe::parse_signal(Bus::Session, &unknown), None);
    assert_eq!(observe::parse_signal(Bus::System, &unknown), None);
}
