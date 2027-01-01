//! Deterministic integration tests for `anima_a11y::focus`.
//! Exercised via the public API; no live D-Bus, no `#[allow]`, no `dbg!`.

use anima_a11y::focus::{
    apply_focus_update, parse_focus_signal, FocusCache, FocusUpdate, FOCUS_MATCH_RULES,
};
use dbus::strings::{BusName, Path};
use dbus::Message;

const OBJECT_IFACE: &str = "org.a11y.atspi.Event.Object";
const WINDOW_IFACE: &str = "org.a11y.atspi.Event.Window";
const TEST_SENDER: &str = "org.example.App";

fn signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
    let mut msg = Message::new_signal(path, iface, member).expect("signal");
    msg.set_sender(Some(BusName::new(sender).expect("test sender")));
    msg
}

fn focused_signal(path: &str, sender: &str, detail1: i32) -> Message {
    let mut msg = signal(OBJECT_IFACE, "StateChanged", path, sender);
    msg.append_all(("focused".to_string(), detail1));
    msg
}

#[test]
fn state_changed_focused_is_parsed_as_gain() {
    let msg = focused_signal("/a/b/1", TEST_SENDER, 1);
    let u = parse_focus_signal(&msg).expect("focus gained");
    assert_eq!(u.path, "/a/b/1");
    assert_eq!(u.sender, TEST_SENDER);
    assert_eq!(u.title, None);
}

#[test]
fn state_changed_case_insensitive_detail_is_parsed_as_gain() {
    for detail in ["FOCUSED", "Focused", "fOcUsEd"] {
        let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
        msg.append_all((detail.to_string(), 1i32));
        let u = parse_focus_signal(&msg).unwrap_or_else(|| panic!("{detail}"));
        assert_eq!(u.path, "/a/b/1");
        assert_eq!(u.sender, TEST_SENDER);
    }
}

#[test]
fn state_changed_focus_lost_detail1_zero_is_dropped() {
    let msg = focused_signal("/a/b/1", TEST_SENDER, 0);
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn state_changed_other_state_is_dropped() {
    let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
    msg.append_all(("showing".to_string(), 1i32));
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn state_changed_missing_arg0_is_dropped() {
    let msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn state_changed_wrong_typed_arg0_is_dropped() {
    let mut msg = signal(OBJECT_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
    msg.append_all((7i32, 1i32));
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn window_activate_parses_path_and_title_message_path_wins() {
    let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/2", TEST_SENDER);
    msg.append_all((
        "detail".to_string(),
        Path::new("/some/other/path").unwrap(),
        "My Window".to_string(),
    ));
    let u = parse_focus_signal(&msg).expect("activate");
    assert_eq!(u.path, "/a/w/2", "message path wins over arg1");
    assert_eq!(u.sender, TEST_SENDER);
    assert_eq!(u.title.as_deref(), Some("My Window"));
}

#[test]
fn window_activate_blank_title_is_none_but_path_sender_kept() {
    let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/7", TEST_SENDER);
    msg.append_all((
        "detail".to_string(),
        Path::new("/some/other").unwrap(),
        String::new(),
    ));
    let u = parse_focus_signal(&msg).expect("activate parses despite empty title");
    assert_eq!(u.path, "/a/w/7");
    assert_eq!(u.sender, TEST_SENDER);
    assert_eq!(u.title, None);
}

#[test]
fn window_activate_padded_title_kept_verbatim() {
    let mut msg = signal(WINDOW_IFACE, "Activate", "/a/w/1", TEST_SENDER);
    msg.append_all(("d".to_string(), "/x".to_string(), "  Hi  ".to_string()));
    let u = parse_focus_signal(&msg).expect("activate");
    assert_eq!(u.title.as_deref(), Some("  Hi  "));
}

#[test]
fn non_signal_method_call_is_dropped_by_type_gate() {
    let msg = Message::method_call(
        &BusName::new(TEST_SENDER).unwrap(),
        &Path::new("/a/b/1").unwrap(),
        &dbus::strings::Interface::new(OBJECT_IFACE).unwrap(),
        &dbus::strings::Member::new("StateChanged").unwrap(),
    );
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn missing_sender_is_dropped_for_state_changed() {
    let mut msg = Message::new_signal("/a/b/1", OBJECT_IFACE, "StateChanged").expect("signal");
    msg.append_all(("focused".to_string(), 1i32));
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn missing_sender_is_dropped_for_window_activate() {
    let mut msg = Message::new_signal("/a/w/1", WINDOW_IFACE, "Activate").expect("signal");
    msg.append_all(("d".to_string(), Path::new("/x").unwrap(), "T".to_string()));
    assert!(parse_focus_signal(&msg).is_none());
}

#[test]
fn swapped_interface_member_pairs_are_dropped() {
    let mut a = signal(WINDOW_IFACE, "StateChanged", "/a/b/1", TEST_SENDER);
    a.append_all(("focused".to_string(), 1i32));
    assert!(parse_focus_signal(&a).is_none());
    let mut b = signal(OBJECT_IFACE, "Activate", "/a/b/1", TEST_SENDER);
    b.append_all(("d".to_string(), "/x".to_string(), "T".to_string()));
    assert!(parse_focus_signal(&b).is_none());
}

#[test]
fn apply_update_replaces_path_sender_clears_app_and_title() {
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
    assert!(cache.has_focus());
}

#[test]
fn same_object_sender_titleless_duplicate_keeps_title_clears_app() {
    let mut cache = FocusCache {
        app: Some("stale-app".to_string()),
        title: Some("Kept".to_string()),
        path: Some("/a".to_string()),
        sender: Some(":1.1".to_string()),
    };
    let update = FocusUpdate {
        path: "/a".to_string(),
        sender: ":1.1".to_string(),
        title: None,
    };
    apply_focus_update(&mut cache, &update);
    apply_focus_update(&mut cache, &update); // rapid duplicate, idempotent
    assert_eq!(cache.path.as_deref(), Some("/a"));
    assert_eq!(cache.sender.as_deref(), Some(":1.1"));
    assert_eq!(
        cache.title.as_deref(),
        Some("Kept"),
        "same object+sender keeps title"
    );
    assert_eq!(cache.app, None, "app is re-resolved on every update");
    assert!(cache.has_focus());
}

#[test]
fn different_sender_rapid_change_clears_title_and_resets() {
    let mut cache = FocusCache {
        app: Some("app".to_string()),
        title: Some("Doc".into()),
        path: Some("/a".into()),
        sender: Some(":1.1".into()),
    };
    apply_focus_update(
        &mut cache,
        &FocusUpdate {
            path: "/b".to_string(),
            sender: ":1.2".into(),
            title: Some("Other".into()),
        },
    );
    assert_eq!(cache.path.as_deref(), Some("/b"));
    assert_eq!(cache.sender.as_deref(), Some(":1.2"));
    assert_eq!(cache.title.as_deref(), Some("Other"));
    assert_eq!(cache.app, None);
    assert_eq!(cache.best_title(), Some("Other"));
}

#[test]
fn best_title_empty_filtered_whitespace_kept_has_focus_matrix() {
    let mut c = FocusCache::default();
    assert_eq!(c.best_title(), None);
    assert!(!c.has_focus());
    c.title = Some(String::new());
    assert_eq!(c.best_title(), None);
    c.title = Some("  ".to_string());
    assert_eq!(
        c.best_title(),
        Some("  "),
        "whitespace-only is kept per !is_empty filter"
    );
    c.title = Some("Doc".to_string());
    assert_eq!(c.best_title(), Some("Doc"));
    c.path = Some("/a".into());
    assert!(!c.has_focus());
    c.sender = Some(":1.1".into());
    assert!(c.has_focus());
    c.sender = None;
    assert!(!c.has_focus());
}

#[test]
fn focus_match_rules_are_two_distinct_atspi_rules() {
    assert_eq!(FOCUS_MATCH_RULES.len(), 2);
    assert_eq!(FOCUS_MATCH_RULES[0], anima_a11y::focus::FOCUS_MATCH_OBJECT);
    assert_eq!(FOCUS_MATCH_RULES[1], anima_a11y::focus::FOCUS_MATCH_WINDOW);
    assert_ne!(
        anima_a11y::focus::FOCUS_MATCH_OBJECT,
        anima_a11y::focus::FOCUS_MATCH_WINDOW
    );
    assert!(anima_a11y::focus::FOCUS_MATCH_OBJECT.contains("StateChanged"));
    assert!(anima_a11y::focus::FOCUS_MATCH_WINDOW.contains("Activate"));
}
