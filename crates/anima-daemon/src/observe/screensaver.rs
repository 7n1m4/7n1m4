// SPDX-License-Identifier: MIT
//! Source 2 — screen-lock via DE screensaver `ActiveChanged(b)`.
//!
//! Both the freedesktop rule (KDE) and the GNOME rule are installed when the
//! session bus allows them; the KDE path (`org.kde.ScreenSaver`) is tried
//! opportunistically and reported by `--selftest`. If none of the three is
//! present on the bus, the source simply never fires — best-effort, no crash
//! (spec: "if a bus has neither, best-effort note in status, no crash").

use dbus::Message;

use super::{LockdownChange, Observed};
use crate::state::Source;

pub const RULE_FREEDESKTOP: &str =
    "type='signal',interface='org.freedesktop.ScreenSaver',member='ActiveChanged'";
pub const RULE_GNOME: &str =
    "type='signal',interface='org.gnome.ScreenSaver',member='ActiveChanged'";
pub const RULE_KDE: &str = "type='signal',interface='org.kde.ScreenSaver',member='ActiveChanged'";

const KNOWN_INTERFACES: [&str; 3] = [
    "org.freedesktop.ScreenSaver",
    "org.gnome.ScreenSaver",
    "org.kde.ScreenSaver",
];

pub fn parse(msg: &Message) -> Option<Observed> {
    if msg.msg_type() != dbus::MessageType::Signal {
        return None;
    }
    let iface = msg.interface()?;
    if !KNOWN_INTERFACES.iter().any(|k| *k == &*iface) {
        return None;
    }
    if msg.member().as_deref() != Some("ActiveChanged") {
        return None;
    }
    let mut it = msg.iter_init();
    let active: bool = it.read().ok()?;
    Some(Observed {
        source: Source::Lock,
        text: if active {
            "lock: locked".to_string()
        } else {
            "lock: unlocked".to_string()
        },
        lockdown: Some(if active {
            LockdownChange::Lock
        } else {
            LockdownChange::Unlock
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::Message;

    fn active_changed(iface: &str, active: bool) -> Message {
        let mut msg = Message::new_signal("/org/freedesktop/ScreenSaver", iface, "ActiveChanged")
            .expect("signal");
        msg.append_all((active,));
        msg
    }

    #[test]
    fn parses_lock_and_unlock_on_all_known_buses() {
        for iface in KNOWN_INTERFACES {
            let locked = parse(&active_changed(iface, true)).expect("lock");
            assert_eq!(locked.text, "lock: locked");
            assert_eq!(locked.lockdown, Some(LockdownChange::Lock));
            let unlocked = parse(&active_changed(iface, false)).expect("unlock");
            assert_eq!(unlocked.text, "lock: unlocked");
            assert_eq!(unlocked.lockdown, Some(LockdownChange::Unlock));
        }
    }

    #[test]
    fn rejects_unknown_interface() {
        assert!(parse(&active_changed("com.example.ScreenSaver", true)).is_none());
    }
}

#[cfg(test)]
mod tdd_w055_tests {
    use super::*;

    fn signal(iface: &str, member: &str, active: bool) -> Message {
        let mut msg = Message::new_signal("/org/freedesktop/ScreenSaver", iface, member)
            .expect("build signal");
        msg.append_all((active,));
        msg
    }

    #[test]
    fn w055_active_true_yields_lock_observed_with_source() {
        let obs = parse(&signal("org.gnome.ScreenSaver", "ActiveChanged", true))
            .expect("gnome ActiveChanged(true) parses");
        assert_eq!(obs.source, Source::Lock);
        assert_eq!(obs.text, "lock: locked");
        assert_eq!(obs.lockdown, Some(LockdownChange::Lock));
    }

    #[test]
    fn w055_active_false_yields_unlock_observed_with_source() {
        let obs = parse(&signal("org.kde.ScreenSaver", "ActiveChanged", false))
            .expect("kde ActiveChanged(false) parses");
        assert_eq!(obs.source, Source::Lock);
        assert_eq!(obs.text, "lock: unlocked");
        assert_eq!(obs.lockdown, Some(LockdownChange::Unlock));
    }

    #[test]
    fn w055_rejects_wrong_member_on_known_interface() {
        assert!(
            parse(&signal("org.freedesktop.ScreenSaver", "SessionIdle", true)).is_none(),
            "non-ActiveChanged member must not produce an observation"
        );
        assert!(parse(&signal("org.gnome.ScreenSaver", "ActiveChanged2", false)).is_none());
    }

    #[test]
    fn w055_rejects_unknown_interface_and_non_signal() {
        assert!(parse(&signal("org.example.Lock", "ActiveChanged", true)).is_none());
        let msg = Message::new_method_call(
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
            "ActiveChanged",
        )
        .expect("method call");
        let mut msg = msg;
        msg.append_all((true,));
        assert!(parse(&msg).is_none());
    }

    #[test]
    fn w055_rejects_missing_or_non_bool_argument() {
        let mut no_arg = Message::new_signal(
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
            "ActiveChanged",
        )
        .expect("signal without args");
        assert!(parse(&no_arg).is_none());
        no_arg.append_all((7u32,));
        assert!(parse(&no_arg).is_none(), "u32 arg must not parse as bool");
        let _ = &mut no_arg;
    }

    #[test]
    fn w055_rule_constants_match_parse_gates() {
        for rule in [RULE_FREEDESKTOP, RULE_GNOME, RULE_KDE] {
            assert!(rule.contains("type='signal'"), "rule {rule}");
            assert!(rule.contains("member='ActiveChanged'"), "rule {rule}");
        }
        assert!(RULE_FREEDESKTOP.contains("org.freedesktop.ScreenSaver"));
        assert!(RULE_GNOME.contains("org.gnome.ScreenSaver"));
        assert!(RULE_KDE.contains("org.kde.ScreenSaver"));
        assert_eq!(KNOWN_INTERFACES.len(), 3);
    }
}
