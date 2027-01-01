// SPDX-License-Identifier: MIT
//! Source 3 — logind `PrepareForSleep(b)` on the system bus.
//! true → suspend request (drives lockdown); false → wake.
//! Read-only; no action is ever taken — actuation is T2/polkit territory.

use dbus::Message;

use super::{LockdownChange, Observed};
use crate::state::Source;

pub const MATCH_RULE: &str =
    "type='signal',interface='org.freedesktop.login1.Manager',member='PrepareForSleep',sender='org.freedesktop.login1'";

pub fn parse(msg: &Message) -> Option<Observed> {
    if msg.msg_type() != dbus::MessageType::Signal {
        return None;
    }
    if msg.interface().as_deref() != Some("org.freedesktop.login1.Manager") {
        return None;
    }
    if msg.member().as_deref() != Some("PrepareForSleep") {
        return None;
    }
    let mut it = msg.iter_init();
    let suspending: bool = it.read().ok()?;
    Some(Observed {
        source: Source::Sleep,
        text: if suspending {
            "sleep: suspending".to_string()
        } else {
            "power: wake".to_string()
        },
        lockdown: Some(if suspending {
            LockdownChange::Sleep
        } else {
            LockdownChange::Wake
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::Message;

    fn prepare_for_sleep(active: bool) -> Message {
        let mut msg = Message::new_signal(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .expect("signal");
        msg.append_all((active,));
        msg
    }

    #[test]
    fn parses_suspend_and_wake() {
        let s = parse(&prepare_for_sleep(true)).expect("suspend");
        assert_eq!(s.text, "sleep: suspending");
        assert_eq!(s.lockdown, Some(LockdownChange::Sleep));
        let w = parse(&prepare_for_sleep(false)).expect("wake");
        assert_eq!(w.text, "power: wake");
        assert_eq!(w.lockdown, Some(LockdownChange::Wake));
    }

    #[test]
    fn rejects_wrong_signal_body_types_for_valid_suspend_and_wake() {
        let mut text_msg = Message::new_signal(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .expect("signal");
        text_msg.append_all(("true",));
        assert!(parse(&text_msg).is_none());

        let mut int_msg = Message::new_signal(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .expect("signal");
        int_msg.append_all((1u32,));
        assert!(parse(&int_msg).is_none());
    }
}
#[cfg(test)]
mod tdd_w052_tests {
    use super::*;
    use dbus::Message;

    fn signal(iface: &str, member: &str, active: bool) -> Message {
        let mut msg =
            Message::new_signal("/org/freedesktop/login1", iface, member).expect("signal");
        msg.append_all((active,));
        msg
    }

    #[test]
    fn rejects_non_signal_message() {
        // Error/method-return style messages are not signals.
        let msg = Message::new_method_call(
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .expect("method call message");
        assert!(parse(&msg).is_none());
    }

    #[test]
    fn rejects_wrong_interface_and_wrong_member() {
        let wrong_iface = signal("org.freedesktop.login1.Session", "PrepareForSleep", true);
        assert!(parse(&wrong_iface).is_none());

        let wrong_member = signal("org.freedesktop.login1.Manager", "PrepareForShutdown", true);
        assert!(parse(&wrong_member).is_none());

        let lock_member = signal("org.freedesktop.login1.Manager", "LockSession", false);
        assert!(parse(&lock_member).is_none());
    }

    #[test]
    fn rejects_signal_without_bool_argument() {
        let mut empty = Message::new_signal(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .expect("signal");
        let _ = &mut empty;
        assert!(parse(&empty).is_none());
    }

    #[test]
    fn suspend_and_wake_use_sleep_source() {
        let s = parse(&signal(
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            true,
        ))
        .expect("suspend");
        assert_eq!(s.source, Source::Sleep);
        assert_eq!(s.text, "sleep: suspending");
        assert_eq!(s.lockdown, Some(LockdownChange::Sleep));

        let w = parse(&signal(
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            false,
        ))
        .expect("wake");
        assert_eq!(w.source, Source::Sleep);
        assert_eq!(w.text, "power: wake");
        assert_eq!(w.lockdown, Some(LockdownChange::Wake));
    }

    #[test]
    fn match_rule_targets_prepare_for_sleep_signal() {
        assert!(MATCH_RULE.contains("member='PrepareForSleep'"));
        assert!(MATCH_RULE.contains("interface='org.freedesktop.login1.Manager'"));
        assert!(MATCH_RULE.contains("type='signal'"));
    }
}
