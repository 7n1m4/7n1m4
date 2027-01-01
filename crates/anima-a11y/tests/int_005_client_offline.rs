//! Deterministic offline integration tests for `anima_a11y::client` and the
//! pure helpers it sits on.
//!
//! No live AT-SPI bus, no session bus, no `#[allow]`, no `#[ignore]`, no
//! `dbg!`. `A11yClient` is only ever constructed against addresses that fail
//! immediately (no socket, no daemon), so every assertion is either about the
//! honest `Err` shape or about a pure pipeline driven by synthetic trees and
//! synthetic `dbus::Message` values.

use dbus::Message;

use anima_a11y::{
    apply_focus_update, digest_from_tree, parse_focus_signal, truncate_chars, A11yClient,
    FocusCache, FocusUpdate, ProbeResult, TreeNode, WalkOptions,
};

const OBJECT_IFACE: &str = "org.a11y.atspi.Event.Object";
const WINDOW_IFACE: &str = "org.a11y.atspi.Event.Window";

/// Build a signal message with a sender, mirroring what the a11y bus delivers.
fn signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
    let mut msg = Message::new_signal(path, iface, member).expect("build signal");
    msg.set_sender(Some(
        dbus::strings::BusName::new(sender).expect("build sender"),
    ));
    msg
}

/// `StateChanged` with `detail` as arg0 and `detail1` as arg1 (the "focus
/// left" flag: 0 means the state was removed).
fn state_changed(path: &str, sender: &str, detail: &str, detail1: i32) -> Message {
    let mut msg = signal(OBJECT_IFACE, "StateChanged", path, sender);
    msg.append_all((detail.to_string(), detail1));
    msg
}

/// `Window.Activate` with a toolkit-specific arg1 and arg2 as the title.
fn window_activate(path: &str, sender: &str, arg1: &str, title: &str) -> Message {
    let mut msg = signal(WINDOW_IFACE, "Activate", path, sender);
    msg.append_all((
        "detail".to_string(),
        dbus::strings::Path::new(arg1).expect("build arg1 path"),
        title.to_string(),
    ));
    msg
}

fn leaf(role: &str, name: &str) -> TreeNode {
    TreeNode {
        role: role.to_string(),
        name: name.to_string(),
        ..TreeNode::default()
    }
}

/// `A11yClient` can only be built through `connect`, so the offline contract
/// is: every address that cannot reach a bus yields an `Err` that names the
/// address, and no address here can hang or silently succeed.
#[test]
fn connect_rejects_offline_and_malformed_addresses_with_honest_err() {
    let bad = [
        "not a real bus",                             // no ':' -> parse error
        "unix:path=/tmp/int_005_missing_bus_socket",  // no such socket
        "unix:abstract=int_005_missing_abstract_bus", // no such abstract socket
        "systemd: /tmp",                              // malformed address spec
    ];
    for addr in bad {
        let err = match A11yClient::connect(addr) {
            Err(e) => e,
            Ok(_) => panic!("offline address must not connect: {addr:?}"),
        };
        assert!(
            err.starts_with("cannot connect to the a11y bus at"),
            "unexpected error shape for {addr:?}: {err}"
        );
        assert!(
            err.contains(addr),
            "error should name the offending address: {err}"
        );
    }

    // The empty address is rejected before any socket work.
    let err = match A11yClient::connect("") {
        Err(e) => e,
        Ok(_) => panic!("empty address must not connect"),
    };
    assert!(
        err.starts_with("cannot connect to the a11y bus at"),
        "got: {err}"
    );
}

#[test]
fn walk_options_default_caps_match_the_documented_limits() {
    let o = WalkOptions::default();
    assert_eq!(
        (o.max_nodes, o.max_depth, o.max_line_len, o.max_total_chars),
        (200, 8, 500, 4000),
        "defaults must stay at the documented caps"
    );
}

#[test]
fn digest_enforces_node_and_depth_caps() {
    // Node cap: 250 visible leaves, default max_nodes = 200.
    let mut wide = TreeNode {
        role: "application".to_string(),
        name: "BigApp".to_string(),
        ..TreeNode::default()
    };
    wide.children = (0..250)
        .map(|i| leaf("label", &format!("item {i}")))
        .collect();
    let d = digest_from_tree("BigApp", "T", Some(&wide), &WalkOptions::default());
    assert_eq!(d.lines.len(), 200, "node cap must stop the walk at 200");
    assert!(
        d.text_length <= 4000,
        "total cap exceeded: {}",
        d.text_length
    );

    // Depth cap: default max_depth = 8, so a marker 12 levels down is hidden.
    let mut deep = leaf("label", "deep-marker");
    for _ in 0..12 {
        deep = TreeNode {
            role: "generic".to_string(),
            children: vec![deep],
            ..TreeNode::default()
        };
    }
    let d = digest_from_tree("App", "T", Some(&deep), &WalkOptions::default());
    assert!(
        d.lines.iter().all(|l| !l.contains("deep-marker")),
        "depth cap must hide 12-deep content: {:?}",
        d.lines
    );

    // The same marker 6 levels down is inside the cap and must survive.
    let mut shallow = leaf("label", "shallow-marker");
    for _ in 0..6 {
        shallow = TreeNode {
            role: "generic".to_string(),
            children: vec![shallow],
            ..TreeNode::default()
        };
    }
    let d = digest_from_tree("App", "T", Some(&shallow), &WalkOptions::default());
    assert!(
        d.lines.iter().any(|l| l.contains("shallow-marker")),
        "6-deep content must be visible: {:?}",
        d.lines
    );
}

#[test]
fn credential_nodes_are_skipped_while_siblings_survive() {
    let mut root = TreeNode {
        role: "application".to_string(),
        name: "login-app".to_string(),
        ..TreeNode::default()
    };
    root.children = vec![
        leaf("entry", "Username"),
        // Exact password role: excluded, and its subtree is not walked.
        TreeNode {
            role: "password text".to_string(),
            name: "hunter2".to_string(),
            children: vec![leaf("text", "nested-secret")],
            ..TreeNode::default()
        },
        // Mislabeled text caught by the content heuristic.
        leaf("text", "secret token: ghp_ZZZZZZZZZZZZ"),
        leaf("push button", "Log in"),
    ];

    let d = digest_from_tree("login-app", "sign in", Some(&root), &WalkOptions::default());
    assert_eq!(
        d.skipped_password_nodes, 2,
        "both credential nodes must be skipped"
    );

    let joined = d.lines.join("\n");
    assert!(!joined.contains("hunter2"), "password leaked: {joined}");
    assert!(
        !joined.contains("nested-secret"),
        "excluded subtree leaked: {joined}"
    );
    assert!(
        !joined.contains("ghp_ZZZZZZZZZZZZ"),
        "token leaked: {joined}"
    );
    assert!(joined.contains("Username"), "sibling was dropped: {joined}");
    assert!(joined.contains("Log in"), "sibling was dropped: {joined}");
    assert!(
        joined.contains("application: login-app"),
        "root line missing: {joined}"
    );
}

#[test]
fn digest_lines_are_redacted_before_returning() {
    // "ghp_" is a redaction pattern but not a credential-ish needle, so the
    // node stays visible and its line must still come back redacted.
    let root = leaf("label", "ghp_ZZZZZZZZZZZZ rest");
    let d = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
    assert_eq!(d.lines, vec!["label: *** rest".to_string()]);
    assert!(
        !d.lines[0].contains("ZZZZZZZZZZZZ"),
        "secret leaked: {:?}",
        d.lines[0]
    );
}

#[test]
fn focus_cache_tracks_path_sender_and_title_and_clears_stale_title() {
    let mut cache = FocusCache::default();
    assert!(!cache.has_focus());
    assert_eq!(cache.best_title(), None);

    apply_focus_update(
        &mut cache,
        &FocusUpdate {
            path: "/a/b".to_string(),
            sender: ":1.5".to_string(),
            title: None,
        },
    );
    assert_eq!(cache.path.as_deref(), Some("/a/b"));
    assert_eq!(cache.sender.as_deref(), Some(":1.5"));
    assert_eq!(
        cache.app, None,
        "app is resolved lazily, never from the event"
    );
    assert!(cache.has_focus());
    assert_eq!(cache.best_title(), None);

    apply_focus_update(
        &mut cache,
        &FocusUpdate {
            path: "/a/b".to_string(),
            sender: ":1.5".to_string(),
            title: Some("Doc.txt".to_string()),
        },
    );
    assert_eq!(cache.best_title(), Some("Doc.txt"));

    // Same path, different sender: stale title must be cleared.
    apply_focus_update(
        &mut cache,
        &FocusUpdate {
            path: "/a/b".to_string(),
            sender: ":1.6".to_string(),
            title: None,
        },
    );
    assert_eq!(cache.title, None);
    assert_eq!(cache.sender.as_deref(), Some(":1.6"));
    assert!(cache.has_focus());
    assert_eq!(cache.best_title(), None);
}

#[test]
fn focus_signals_parse_gained_reject_lost_and_foreign() {
    let gained = parse_focus_signal(&state_changed("/a/b/1", ":1.9", "focused", 1))
        .expect("focused must parse");
    assert_eq!(gained.path, "/a/b/1");
    assert_eq!(gained.sender, ":1.9");
    assert!(gained.title.is_none());

    // detail1 == 0 means the state was removed: focus left, drop it.
    assert!(parse_focus_signal(&state_changed("/a/b/1", ":1.9", "focused", 0)).is_none());
    // Non-focus states are not focus events.
    assert!(parse_focus_signal(&state_changed("/a/b/1", ":1.9", "showing", 1)).is_none());
    // Detail is case-insensitive.
    let upper = parse_focus_signal(&state_changed("/x", ":1.9", "Focused", 1))
        .expect("detail match is case-insensitive");
    assert_eq!(upper.path, "/x");
    // A missing detail1 is leniently treated as a gain (AT-SPI2 senders omit it).
    let mut no_detail1 = signal(OBJECT_IFACE, "StateChanged", "/y", ":1.9");
    no_detail1.append_all(("focused".to_string(), 1i32));
    let lenient = parse_focus_signal(&no_detail1).expect("missing detail1 is a gain");
    assert_eq!(lenient.path, "/y");

    // Right interface, wrong member.
    assert!(parse_focus_signal(&signal(OBJECT_IFACE, "Active", "/a/b/1", ":1.9")).is_none());
    // Wrong interface for the member.
    assert!(parse_focus_signal(&signal(WINDOW_IFACE, "StateChanged", "/a/b/1", ":1.9")).is_none());
    // Foreign interface/member entirely.
    assert!(parse_focus_signal(&signal(
        "org.example.Other",
        "SomethingElse",
        "/a/b/1",
        ":1.9"
    ))
    .is_none());
    // Method calls are not signals.
    let call = Message::new_method_call("org.example.App", "/a/b/1", OBJECT_IFACE, "StateChanged")
        .expect("build method call");
    assert!(parse_focus_signal(&call).is_none());
}

#[test]
fn window_activate_takes_title_from_arg2_and_path_from_the_message() {
    let u = parse_focus_signal(&window_activate(
        "/a/w/2",
        ":1.9",
        "/some/other/path",
        "My Window",
    ))
    .expect("Activate must parse");
    assert_eq!(u.path, "/a/w/2", "message path wins over arg1");
    assert_eq!(u.sender, ":1.9");
    assert_eq!(u.title.as_deref(), Some("My Window"));

    // An all-whitespace title is dropped but the event is still a focus event.
    let blank = parse_focus_signal(&window_activate("/a/w/3", ":1.9", "/x", "   "))
        .expect("Activate must parse");
    assert!(blank.title.is_none());
    assert_eq!(blank.path, "/a/w/3");
}

#[test]
fn probe_result_availability_is_gated_on_unavailable_reason() {
    let enabled = ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus".to_string()),
        enabled: Some(true),
        unavailable_reason: None,
    };
    assert!(enabled.available());
    assert_eq!(
        enabled.summary_line(),
        "available (a11y bus address fetched; apps are asked to build trees)"
    );

    let disabled = ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus".to_string()),
        enabled: Some(false),
        unavailable_reason: None,
    };
    assert!(
        disabled.available(),
        "IsEnabled=false is still a usable bus"
    );
    assert_eq!(
        disabled.summary_line(),
        "available (a11y bus address fetched; IsEnabled=false (apps may not build trees))"
    );

    let unread = ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: None,
    };
    assert!(
        unread.available(),
        "no reason means usable; IsEnabled is just unread"
    );
    assert_eq!(
        unread.summary_line(),
        "available (a11y bus address fetched; IsEnabled unread)"
    );

    let broken = ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: Some("org.a11y.Bus.GetAddress failed: timeout".to_string()),
    };
    assert!(!broken.available());
    assert_eq!(
        broken.summary_line(),
        "unavailable (org.a11y.Bus.GetAddress failed: timeout)"
    );
}

#[test]
fn truncate_is_multibyte_safe_and_pinned_at_cap() {
    assert_eq!(truncate_chars("abcd", 0), "");
    assert_eq!(truncate_chars("abcd", 1), "…");
    assert_eq!(truncate_chars("ab", 2), "ab", "exactly at cap is untouched");
    assert_eq!(truncate_chars("héllo", 3), "hé…", "ellipsis is one char");
    assert_eq!(truncate_chars("héllo", 3).chars().count(), 3);
    assert_eq!(truncate_chars("", 0), "");
}
