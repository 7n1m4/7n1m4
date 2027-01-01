// SPDX-License-Identifier: MIT
//! One module per T0 source plus the registry (match-rule table).
//!
//! Every parser takes a raw `dbus::Message` and returns a metadata verb.
//! All bus input is untrusted: parsers re-verify interface/member/arg0 and
//! never index without checks. Unknown payloads yield `None` — the daemon
//! drops what it does not understand, it never guesses.

pub mod mpris;
pub mod network;
pub mod systemd1;
pub mod upower;

pub mod logind;
pub mod screensaver;

use dbus::Message;

use crate::state::Source;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Session,
    System,
}

/// Where a match rule should be installed.
pub const MATCH_RULES: &[(Source, Bus, &str)] = &[
    // 1. MPRIS playback (session)
    (Source::Media, Bus::Session, mpris::MATCH_RULE),
    // 2. Screen-lock (session): freedesktop + GNOME; KDE opportunistic
    (Source::Lock, Bus::Session, screensaver::RULE_FREEDESKTOP),
    (Source::Lock, Bus::Session, screensaver::RULE_GNOME),
    (Source::Lock, Bus::Session, screensaver::RULE_KDE),
    // 3. logind prepare-for-sleep (system)
    (Source::Sleep, Bus::System, logind::MATCH_RULE),
    // 4. NetworkManager state (system)
    (Source::Network, Bus::System, network::MATCH_RULE),
    // 5. UPower on-battery (system)
    (Source::Power, Bus::System, upower::MATCH_RULE),
    // 6. systemd1 unit job removal (system) — failure watch, read-only
    (Source::Units, Bus::System, systemd1::MATCH_RULE),
];

/// A parsed, metadata-only observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub source: Source,
    /// Metadata verb for ring/audit, e.g. `media: Playing`. Detail-free —
    /// raw property payloads beyond the verb never enter the event text.
    pub text: String,
    /// For lock/sleep sources: the lockdown state change this event carries.
    pub lockdown: Option<LockdownChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockdownChange {
    Lock,
    Unlock,
    Sleep,
    Wake,
}

/// Dispatch a signal to the per-source parser. `None` = not ours / not of
/// interest / malformed — caller drops silently.
///
/// Note: `units` (systemd1 `JobRemoved`) is deliberately **not** dispatched
/// here. It is outcome-bearing (done vs. failure) rather than a plain
/// metadata verb, so the caller handles it via [`systemd1::parse`] before the
/// generic dispatch — see `main.rs`.
pub fn parse_signal(bus: Bus, msg: &Message) -> Option<Observed> {
    match bus {
        Bus::Session => {
            if let Some(o) = mpris::parse(msg) {
                return Some(o);
            }
            screensaver::parse(msg)
        }
        Bus::System => {
            if let Some(o) = logind::parse(msg) {
                return Some(o);
            }
            if let Some(o) = network::parse(msg) {
                return Some(o);
            }
            upower::parse(msg)
        }
    }
}

#[cfg(test)]
mod tdd_w051_tests {
    use super::*;

    fn signal(path: &str, iface: &str, member: &str) -> Message {
        Message::new_signal(path, iface, member).expect("valid signal construction")
    }

    #[test]
    fn session_bus_drops_unknown_signal() {
        let msg = signal("/org/test", "org.test.Unknown", "Nothing");
        assert_eq!(parse_signal(Bus::Session, &msg), None);
    }

    #[test]
    fn system_bus_drops_unknown_signal() {
        let msg = signal("/org/test", "org.test.Unknown", "Nothing");
        assert_eq!(parse_signal(Bus::System, &msg), None);
    }

    #[test]
    fn known_interface_with_unknown_member_is_dropped_on_both_buses() {
        // Parsers re-verify member: a plausible path/interface with a bogus
        // member must not be guessed at on either bus.
        for bus in [Bus::Session, Bus::System] {
            let msg = signal(
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Session",
                "NoSuchMember42",
            );
            assert_eq!(parse_signal(bus, &msg), None, "bus={bus:?}");
        }
    }

    #[test]
    fn empty_signal_is_dropped_on_both_buses() {
        for bus in [Bus::Session, Bus::System] {
            let msg = signal("/", "org.test.Empty", "Empty");
            assert_eq!(parse_signal(bus, &msg), None, "bus={bus:?}");
        }
    }

    #[test]
    fn session_and_system_dispatch_do_not_cross_deliver() {
        // Same unknown message: both buses agree it is not theirs, so a
        // session signal cannot leak through the system chain (or vice versa).
        let msg = signal("/com/example", "com.example.Nope", "Bogus");
        assert_eq!(
            parse_signal(Bus::Session, &msg),
            parse_signal(Bus::System, &msg)
        );
        assert_eq!(parse_signal(Bus::Session, &msg), None);
    }

    #[test]
    fn match_rules_route_each_source_to_its_documented_bus() {
        let bus_for = |needle: Source| -> Option<Bus> {
            MATCH_RULES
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
    }

    #[test]
    fn match_rules_are_nonempty_and_unique() {
        assert!(!MATCH_RULES.is_empty());
        for (i, (_, _, rule)) in MATCH_RULES.iter().enumerate() {
            assert!(!rule.trim().is_empty(), "rule {i} empty");
            assert!(
                MATCH_RULES
                    .iter()
                    .enumerate()
                    .all(|(j, other)| j == i || other.2 != *rule),
                "rule {i} duplicated"
            );
        }
    }
}
