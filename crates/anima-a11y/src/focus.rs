// SPDX-License-Identifier: MIT
//! Focus-event plumbing: match rules, parsing, and the `lastFocus` cache.
//!
//! Match rules installed on the a11y bus (no `arg0` — we filter on the body,
//! which is where AT-SPI2 puts the detail):
//!
//!   type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged'
//!     — body arg0 == "focused"; arg1 (detail1, i) == 0 means the state was
//!     *removed* (focus left) and is ignored. Path = the accessible object
//!     the signal is emitted on.
//!   type='signal',interface='org.a11y.atspi.Event.Window',member='Activate'
//!     — arg2 is the window title (arg1 is the focused accessible path on
//!     some toolkits; we never trust arg1 over the message path, per the
//!     lane spec: the path comes from the message itself).
//!
//! Everything here treats the bus as untrusted: malformed or out-of-shape
//! messages parse to `None` and are dropped, never guessed at.

use dbus::Message;

pub const FOCUS_MATCH_OBJECT: &str =
    "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged'";
pub const FOCUS_MATCH_WINDOW: &str =
    "type='signal',interface='org.a11y.atspi.Event.Window',member='Activate'";

pub const FOCUS_MATCH_RULES: &[&str] = &[FOCUS_MATCH_OBJECT, FOCUS_MATCH_WINDOW];

const OBJECT_IFACE: &str = "org.a11y.atspi.Event.Object";
const WINDOW_IFACE: &str = "org.a11y.atspi.Event.Window";

/// The `lastFocus {app, title, path}` cache the digest walks from.
/// `sender` is the unique connection name of the application that emitted the
/// signal — we need it as the destination for every subsequent D-Bus call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FocusCache {
    pub app: Option<String>,
    pub title: Option<String>,
    pub path: Option<String>,
    pub sender: Option<String>,
}

impl FocusCache {
    pub fn best_title(&self) -> Option<&str> {
        self.title.as_deref().filter(|t| !t.is_empty())
    }

    pub fn has_focus(&self) -> bool {
        self.path.is_some() && self.sender.is_some()
    }
}

/// A parsed focus-related signal. `requires_resolution` is true when the app
/// name is not known synchronously (StateChanged carries no app/title, so the
/// app is resolved at digest time or by the caller via a parent walk).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusUpdate {
    pub path: String,
    pub sender: String,
    /// Window title, when the signal carried one (Activate arg2).
    pub title: Option<String>,
}

fn parse_state_changed(msg: &Message) -> Option<FocusUpdate> {
    if msg.interface().as_deref() != Some(OBJECT_IFACE) {
        return None;
    }
    if msg.member().as_deref() != Some("StateChanged") {
        return None;
    }
    let mut it = msg.iter_init();
    // arg0: detail string, e.g. "focused", "showing", "enabled"…
    let detail: String = it.read().ok()?;
    if !detail.eq_ignore_ascii_case("focused") {
        return None;
    }
    // arg1: detail1, i — 1 when the state was set, 0 when removed.
    // Lenient: if the payload is missing or unreadable we accept it as a
    // focus *gain* (AT-SPI2 senders disagree on omitting detail1), but an
    // explicit 0 means focus left and is dropped.
    if let Ok(detail1) = it.read::<i32>() {
        if detail1 == 0 {
            return None;
        }
    }
    let path = msg.path()?.to_string();
    let sender = msg.sender()?.to_string();
    Some(FocusUpdate {
        path,
        sender,
        title: None,
    })
}

fn parse_window_activate(msg: &Message) -> Option<FocusUpdate> {
    if msg.interface().as_deref() != Some(WINDOW_IFACE) {
        return None;
    }
    if msg.member().as_deref() != Some("Activate") {
        return None;
    }
    let path = msg.path()?.to_string();
    let sender = msg.sender()?.to_string();
    // Body is toolkit-dependent in the wild: (detail: s, arg1: <path-ish>,
    // arg2: title). We only harvest arg2; a title that fails to parse is
    // simply absent. arg1 is deliberately ignored — the message path is the
    // authoritative accessible path (see module docs).
    let mut it = msg.iter_init();
    // arg0: toolkit-specific detail string; skip whatever it is.
    if it.read::<String>().is_err() {
        let _ = it.next();
    }
    // arg1: object path ('o') or, on some toolkits, a plain string ('s').
    // A failed `Path` read does not consume the iterator, so a string arg1
    // is read as a string. Unknown shapes are skipped.
    if it.read::<dbus::strings::Path<'_>>().is_err() && it.read::<String>().is_err() {
        let _ = it.next();
    }
    let title: Option<String> = it.read().ok();
    let title = title.filter(|t| !t.trim().is_empty());
    Some(FocusUpdate {
        path,
        sender,
        title,
    })
}

/// Parse an A11y-bus signal into a focus update, or `None` if the message is
/// not an (accepted) focus event: not ours, wrong member, focus *lost*, or
/// malformed. Bus input is untrusted; this never panics.
pub fn parse_focus_signal(msg: &Message) -> Option<FocusUpdate> {
    if msg.msg_type() != dbus::MessageType::Signal {
        return None;
    }
    parse_state_changed(msg).or_else(|| parse_window_activate(msg))
}

/// Apply a parsed event to the cache. The app name is *not* known from the
/// event itself — it is resolved lazily (parent walk / `GetApplication`) by
/// the digest path, or by the caller, because event bodies carry no app.
pub fn apply_focus_update(cache: &mut FocusCache, update: &FocusUpdate) {
    if cache.path.as_ref() != Some(&update.path) || cache.sender.as_ref() != Some(&update.sender) {
        cache.path = Some(update.path.clone());
        cache.sender = Some(update.sender.clone());
        cache.title = None;
    }
    if update.title.is_some() {
        cache.title.clone_from(&update.title);
    }
    // App name is resolved per digest/event; drop any stale name when the
    // focused object changes so we never attribute one app's tree to another.
    cache.app = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
        let mut msg = Message::new_signal(path, iface, member).expect("signal");
        msg.set_sender(Some(
            dbus::strings::BusName::new(sender).expect("test sender"),
        ));
        msg
    }

    const TEST_SENDER: &str = "org.example.App";

    #[test]
    fn state_changed_focused_parses() {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("focused".to_string(), 1i32, dbus::arg::Variant(true)));
        let u = parse_focus_signal(&msg).expect("focus gained");
        assert_eq!(u.path, "/a/b/1");
        assert_eq!(u.sender, TEST_SENDER);
        assert_eq!(u.title, None);
    }

    #[test]
    fn state_changed_focus_lost_is_dropped() {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("focused".to_string(), 0i32, dbus::arg::Variant(false)));
        assert!(parse_focus_signal(&msg).is_none());
    }

    #[test]
    fn state_changed_other_state_is_dropped() {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("showing".to_string(), 1i32, dbus::arg::Variant(true)));
        assert!(parse_focus_signal(&msg).is_none());
    }

    #[test]
    fn window_activate_title_parses_and_object_path_wins() {
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/2", TEST_SENDER);
        msg.append_all((
            "detail".to_string(),
            dbus::strings::Path::new("/some/other/path").unwrap(),
            "My Window".to_string(),
        ));
        let u = parse_focus_signal(&msg).expect("activate");
        assert_eq!(u.path, "/a/w/2", "message path wins over arg1");
        assert_eq!(u.title.as_deref(), Some("My Window"));
    }

    #[test]
    fn window_activate_string_arg1_shape_parses() {
        // Some toolkits send a plain string for the accessible path.
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/3", TEST_SENDER);
        msg.append_all((
            "detail".to_string(),
            "/some/other/path".to_string(),
            "Other Window".to_string(),
        ));
        let u = parse_focus_signal(&msg).expect("activate");
        assert_eq!(u.title.as_deref(), Some("Other Window"));
    }

    #[test]
    fn window_activate_missing_title_still_tracks_focus() {
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/4", TEST_SENDER);
        msg.append_all(("detail".to_string(),));
        let u = parse_focus_signal(&msg).expect("activate");
        assert_eq!(u.path, "/a/w/4");
        assert_eq!(u.title, None);
    }

    #[test]
    fn non_signal_and_unknown_message_are_dropped() {
        let msg = Message::method_call(
            &dbus::strings::BusName::new(TEST_SENDER).unwrap(),
            &dbus::strings::Path::new("/x").unwrap(),
            &dbus::strings::Interface::new(OBJECT_IFACE).unwrap(),
            &dbus::strings::Member::new("StateChanged").unwrap(),
        );
        assert!(parse_focus_signal(&msg).is_none());
    }

    #[test]
    fn titleless_focus_preserves_title_only_for_same_accessible() {
        let mut cache = FocusCache::default();
        let mut update = FocusUpdate {
            path: "/a".into(),
            sender: ":1.1".into(),
            title: Some("first".into()),
        };
        apply_focus_update(&mut cache, &update);
        update.title = None;
        apply_focus_update(&mut cache, &update);
        assert_eq!(cache.best_title(), Some("first"));
        update.path = "/b".into();
        apply_focus_update(&mut cache, &update);
        assert_eq!(cache.best_title(), None);
        cache.title = Some("second".into());
        update.sender = ":1.2".into();
        apply_focus_update(&mut cache, &update);
        assert_eq!(cache.best_title(), None);
    }

    #[test]
    fn cache_replaces_path_and_clears_stale_app() {
        let mut cache = FocusCache {
            app: Some("stale-app".to_string()),
            title: Some("old".to_string()),
            path: Some("/old".to_string()),
            sender: Some(":1.1".to_string()),
        };
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/new".to_string(),
                sender: ":1.99".to_string(),
                title: Some("fresh".to_string()),
            },
        );
        assert_eq!(cache.path.as_deref(), Some("/new"));
        assert_eq!(cache.sender.as_deref(), Some(":1.99"));
        assert_eq!(cache.title.as_deref(), Some("fresh"));
        assert_eq!(cache.app, None, "app must be re-resolved on focus change");
    }

    #[test]
    fn titleless_repeat_focus_for_same_object_clears_app_preserves_title() {
        let mut cache = FocusCache {
            app: Some("stale-app".to_string()),
            title: Some("Kept".to_string()),
            path: Some("/a".to_string()),
            sender: Some(":1.1".to_string()),
        };
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/a".to_string(),
                sender: ":1.1".to_string(),
                title: None,
            },
        );
        assert_eq!(cache.path.as_deref(), Some("/a"));
        assert_eq!(cache.sender.as_deref(), Some(":1.1"));
        assert_eq!(
            cache.title.as_deref(),
            Some("Kept"),
            "same object+sender keeps title"
        );
        assert_eq!(cache.app, None, "app is re-resolved on every update");
    }
}

#[cfg(test)]
mod tdd_w119_tests {
    use super::*;

    fn signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
        let mut msg = Message::new_signal(path, iface, member).expect("signal");
        msg.set_sender(Some(
            dbus::strings::BusName::new(sender).expect("test sender"),
        ));
        msg
    }

    const TEST_SENDER: &str = "org.example.App";

    #[test]
    fn state_changed_focused_is_case_insensitive() {
        for detail in ["FOCUSED", "Focused", "fOcUsEd"] {
            let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
            msg.append_all((detail.to_string(), 1i32));
            let u = parse_focus_signal(&msg).unwrap_or_else(|| panic!("{detail}"));
            assert_eq!(u.path, "/a/b/1");
        }
    }

    #[test]
    fn state_changed_missing_detail1_is_lenient_gain() {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("focused".to_string(),));
        assert!(parse_focus_signal(&msg).is_some());
    }

    #[test]
    fn state_changed_nonzero_negative_detail1_is_gain() {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("focused".to_string(), -1i32));
        assert!(parse_focus_signal(&msg).is_some());
    }

    #[test]
    fn state_changed_missing_or_wrong_typed_arg0_is_dropped() {
        let no_args = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        assert!(parse_focus_signal(&no_args).is_none());
        let mut int_arg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        int_arg.append_all((7i32, 1i32));
        assert!(parse_focus_signal(&int_arg).is_none());
    }

    #[test]
    fn swapped_interface_member_pairs_are_dropped() {
        let mut a = signal(WINDOW_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        a.append_all(("focused".to_string(), 1i32));
        assert!(parse_focus_signal(&a).is_none());
        let mut b = signal(OBJECT_IFACE, "Activate", "/a/b/1", TEST_SENDER);
        b.append_all(("d".to_string(), "/x".to_string(), "T".to_string()));
        assert!(parse_focus_signal(&b).is_none());
        let mut c = signal(
            "org.a11y.atspi.Event.Object",
            "Other",
            "/a/b/1",
            TEST_SENDER,
        );
        c.append_all(("focused".to_string(), 1i32));
        assert!(parse_focus_signal(&c).is_none());
    }

    #[test]
    fn missing_sender_is_dropped_for_both_signal_kinds() {
        let mut msg = Message::new_signal("/a/b/1", OBJECT_IFACE, "StateChanged").expect("signal");
        msg.append_all(("focused".to_string(), 1i32));
        assert!(parse_focus_signal(&msg).is_none());
        let mut msg2 = Message::new_signal("/a/w/1", WINDOW_IFACE, "Activate").expect("signal");
        msg2.append_all(("d".to_string(), "/x".to_string(), "T".to_string()));
        assert!(parse_focus_signal(&msg2).is_none());
    }

    #[test]
    fn window_activate_blank_title_is_filtered_but_padded_title_kept_verbatim() {
        for blank in ["", "   ", "\t\n"] {
            let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/1", TEST_SENDER);
            msg.append_all(("d".to_string(), "/x".to_string(), blank.to_string()));
            assert_eq!(parse_focus_signal(&msg).unwrap().title, None, "{blank:?}");
        }
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/1", TEST_SENDER);
        msg.append_all(("d".to_string(), "/x".to_string(), "  Hi  ".to_string()));
        assert_eq!(
            parse_focus_signal(&msg).unwrap().title.as_deref(),
            Some("  Hi  ")
        );
    }

    #[test]
    fn window_activate_unknown_arg1_shape_is_skipped_to_title() {
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/9", TEST_SENDER);
        msg.append_all(("d".to_string(), 42i32, "After Int".to_string()));
        let u = parse_focus_signal(&msg).expect("activate");
        assert_eq!(u.title.as_deref(), Some("After Int"));
    }

    #[test]
    fn cache_title_updates_replace_and_same_sender_change_path_clears() {
        let mut cache = FocusCache {
            app: Some("app".into()),
            title: Some("old".into()),
            path: Some("/a".into()),
            sender: Some(":1.1".into()),
        };
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/a".into(),
                sender: ":1.1".into(),
                title: Some("new".into()),
            },
        );
        assert_eq!(cache.best_title(), Some("new"));
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/b".into(),
                sender: ":1.1".into(),
                title: None,
            },
        );
        assert_eq!(cache.title, None);
        assert_eq!(cache.path.as_deref(), Some("/b"));
    }

    #[test]
    fn cache_has_focus_and_best_title_matrix() {
        let mut c = FocusCache::default();
        assert!(!c.has_focus());
        assert_eq!(c.best_title(), None);
        c.path = Some("/a".into());
        assert!(!c.has_focus());
        c.sender = Some(":1.1".into());
        assert!(c.has_focus());
        c.title = Some(String::new());
        assert_eq!(c.best_title(), None);
        c.title = Some(" ".into());
        assert_eq!(c.best_title(), Some(" "), "only empty is filtered");
        c.sender = None;
        assert!(!c.has_focus());
    }

    #[test]
    fn match_rules_are_the_two_distinct_atspi_rules() {
        assert_eq!(FOCUS_MATCH_RULES.len(), 2);
        assert_eq!(FOCUS_MATCH_RULES[0], FOCUS_MATCH_OBJECT);
        assert_eq!(FOCUS_MATCH_RULES[1], FOCUS_MATCH_WINDOW);
        assert_ne!(FOCUS_MATCH_OBJECT, FOCUS_MATCH_WINDOW);
        assert!(FOCUS_MATCH_OBJECT.contains("StateChanged"));
        assert!(FOCUS_MATCH_WINDOW.contains("Activate"));
    }
}

#[cfg(test)]
mod tdd_w119_s2_tests {
    use super::*;

    fn signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
        let mut msg = Message::new_signal(path, iface, member).expect("signal");
        msg.set_sender(Some(
            dbus::strings::BusName::new(sender).expect("test sender"),
        ));
        msg
    }

    const TEST_SENDER: &str = "org.example.App";

    #[test]
    fn s2_default_cache_has_no_title_and_no_focus() {
        let c = FocusCache::default();
        assert_eq!(c.best_title(), None);
        assert!(!c.has_focus());
        assert_eq!(c.app, None);
        assert_eq!(c.title, None);
        assert_eq!(c.path, None);
        assert_eq!(c.sender, None);
    }

    #[test]
    fn s2_best_title_empty_filtered_whitespace_kept_verbatim() {
        let mut c = FocusCache {
            title: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(c.best_title(), None, "empty string is filtered");
        c.title = Some("  ".to_string());
        assert_eq!(
            c.best_title(),
            Some("  "),
            "whitespace-only is kept per !is_empty filter"
        );
        c.title = Some("Doc".to_string());
        assert_eq!(c.best_title(), Some("Doc"));
        c.title = None;
        assert_eq!(c.best_title(), None);
    }

    #[test]
    fn s2_apply_update_for_different_object_resets_title_to_updates() {
        // Titleless update for a different path clears the cached title.
        let mut cache = FocusCache {
            app: Some("app".into()),
            title: Some("Doc".into()),
            path: Some("/a".into()),
            sender: Some(":1.1".into()),
        };
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/b".into(),
                sender: ":1.1".into(),
                title: None,
            },
        );
        assert_eq!(cache.path.as_deref(), Some("/b"));
        assert_eq!(cache.sender.as_deref(), Some(":1.1"));
        assert_eq!(cache.title, None);
        assert_eq!(cache.best_title(), None);
        assert_eq!(cache.app, None);
        // Titled update for a different sender takes the update's title.
        cache.title = Some("stale".into());
        apply_focus_update(
            &mut cache,
            &FocusUpdate {
                path: "/b".into(),
                sender: ":1.2".into(),
                title: Some("Other".into()),
            },
        );
        assert_eq!(cache.sender.as_deref(), Some(":1.2"));
        assert_eq!(cache.title.as_deref(), Some("Other"));
        assert_eq!(cache.best_title(), Some("Other"));
    }

    #[test]
    fn s2_method_call_with_focus_names_is_dropped_by_type_gate() {
        let mut msg = Message::method_call(
            &dbus::strings::BusName::new(TEST_SENDER).unwrap(),
            &dbus::strings::Path::new("/a/b/1").unwrap(),
            &dbus::strings::Interface::new(OBJECT_IFACE).unwrap(),
            &dbus::strings::Member::new("StateChanged").unwrap(),
        );
        msg.set_sender(Some(dbus::strings::BusName::new(TEST_SENDER).unwrap()));
        msg.append_all(("focused".to_string(), 1i32));
        assert!(parse_focus_signal(&msg).is_none());
    }

    #[test]
    fn s2_state_changed_truncated_or_wrong_typed_args_none_no_panic() {
        // No args at all.
        let msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        assert!(parse_focus_signal(&msg).is_none());
        // arg0 wrong type, detail1 present.
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all((42i32, 1i32));
        assert!(parse_focus_signal(&msg).is_none());
        // detail1 wrong type is lenient (unreadable -> treated as gain),
        // assert the actual documented lenient branch, not None.
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all(("focused".to_string(), "not-an-int".to_string()));
        let u = parse_focus_signal(&msg).expect("lenient unreadable detail1");
        assert_eq!(u.path, "/a/b/1");
        assert_eq!(u.sender, TEST_SENDER);
        assert_eq!(u.title, None);
    }

    #[test]
    fn s2_window_activate_empty_title_yields_none_title_with_path_sender() {
        let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/7", TEST_SENDER);
        msg.append_all((
            "detail".to_string(),
            dbus::strings::Path::new("/some/other").unwrap(),
            String::new(),
        ));
        let u = parse_focus_signal(&msg).expect("activate parses despite empty title");
        assert_eq!(u.path, "/a/w/7");
        assert_eq!(u.sender, TEST_SENDER);
        assert_eq!(u.title, None);
    }
}
