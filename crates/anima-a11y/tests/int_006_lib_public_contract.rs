//! Deterministic integration tests exercising the full public API of
//! `anima_a11y` end-to-end across focus + digest + redaction types.
//! No live D-Bus daemon; everything is synthetic in-memory.
//! No `#[allow]`, no `#[ignore]`, no `dbg!`, no copy-pasted production logic.

use anima_a11y::redact::redact;
use anima_a11y::{
    apply_focus_update, digest_from_tree, is_excluded_node, is_secretish, parse_focus_signal,
    truncate_chars, FocusCache, FocusUpdate, FocusedDigest, ProbeResult, TreeNode, WalkOptions,
    FOCUS_MATCH_RULES,
};
use dbus::{Message, MessageType};

fn focus_signal(iface: &str, member: &str, path: &str, sender: &str) -> Message {
    let mut msg = Message::new_signal(path, iface, member).expect("signal");
    msg.set_sender(Some(dbus::strings::BusName::new(sender).expect("sender")));
    msg
}

fn node(role: &str, name: &str) -> TreeNode {
    TreeNode {
        role: role.to_string(),
        name: name.to_string(),
        ..TreeNode::default()
    }
}

fn leaf(role: &str, name: &str, description: &str) -> TreeNode {
    TreeNode {
        role: role.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        ..TreeNode::default()
    }
}

// 1 — TreeNode / WalkOptions defaults and field access
#[test]
fn tree_node_and_walk_options_defaults_and_accessors() {
    let n = TreeNode::default();
    assert_eq!(n.role, "");
    assert_eq!(n.name, "");
    assert_eq!(n.description, "");
    assert_eq!(n.text, None);
    assert!(!n.protected_state);
    assert!(n.children.is_empty());

    let n2 = node("push button", "Save");
    assert_eq!(n2.role, "push button");
    assert_eq!(n2.name, "Save");
    assert_eq!(n2.description, "");

    let opts = WalkOptions::default();
    assert_eq!(opts.max_nodes, 200);
    assert_eq!(opts.max_depth, 8);
    assert_eq!(opts.max_line_len, 500);
    assert_eq!(opts.max_total_chars, 4000);

    let custom = WalkOptions {
        max_nodes: 3,
        ..WalkOptions::default()
    };
    assert_eq!(custom.max_nodes, 3);
    assert_eq!(custom.max_depth, 8);
}

// 2 — digest_from_tree keeps app and title, emits one line per named node
#[test]
fn digest_from_tree_keeps_app_and_title_emits_lines() {
    let root = TreeNode {
        role: "application".to_string(),
        name: "Editor".to_string(),
        children: vec![
            leaf("push button", "Save", ""),
            leaf("text", "Untitled document", ""),
        ],
        ..TreeNode::default()
    };
    let d: FocusedDigest = digest_from_tree(
        "Editor",
        "Untitled document",
        Some(&root),
        &WalkOptions::default(),
    );
    assert_eq!(d.app, "Editor");
    assert_eq!(d.title, "Untitled document");
    assert_eq!(
        d.lines,
        [
            "application: Editor",
            "push button: Save",
            "text: Untitled document"
        ]
    );
    assert_eq!(
        d.text_length,
        d.lines.iter().map(|l| l.chars().count()).sum::<usize>()
    );
    assert_eq!(d.skipped_password_nodes, 0);
}

// 3 — exclusion trims subtree but not siblings
#[test]
fn digest_exclusion_trims_subtree_but_not_siblings() {
    let root = TreeNode {
        role: "application".to_string(),
        name: "App".to_string(),
        children: vec![
            TreeNode {
                role: "password text".to_string(),
                name: "Pass".to_string(),
                children: vec![leaf("text", "hidden child", "")],
                ..TreeNode::default()
            },
            leaf("push button", "Save", ""),
        ],
        ..TreeNode::default()
    };
    let d: FocusedDigest = digest_from_tree("App", "App", Some(&root), &WalkOptions::default());
    assert_eq!(d.lines, ["application: App", "push button: Save"]);
    assert_eq!(d.skipped_password_nodes, 1);
}

// 4 — caps: max_nodes, max_depth, max_line_len, max_total_chars
#[test]
fn digest_caps_stop_walk_at_nodes_depth_line_total() {
    let root = TreeNode {
        role: "application".to_string(),
        name: "App".to_string(),
        children: (0..5)
            .map(|i| leaf("text", &format!("child{i}"), ""))
            .collect(),
        ..TreeNode::default()
    };

    // max_nodes=1: only the root is emitted
    let d = digest_from_tree(
        "App",
        "App",
        Some(&root),
        &WalkOptions {
            max_nodes: 1,
            ..WalkOptions::default()
        },
    );
    assert_eq!(d.lines, ["application: App"]);
    assert!(d.text_length <= 4000);

    // max_depth=0: root only, children at depth 1 are beyond the cap
    let d = digest_from_tree(
        "App",
        "App",
        Some(&root),
        &WalkOptions {
            max_depth: 0,
            ..WalkOptions::default()
        },
    );
    assert_eq!(d.lines, ["application: App"]);

    // max_line_len: "child0" fits in 6, line is "text: child0" (12 chars)
    let d = digest_from_tree(
        "App",
        "App",
        Some(&root),
        &WalkOptions {
            max_line_len: 6,
            ..WalkOptions::default()
        },
    );
    assert_eq!(d.lines[0], "application: App");
    assert_eq!(d.lines[1], "text: child0");
    assert_eq!(d.lines[1].chars().count(), 12);

    // max_line_len truncates long labels with …
    let root_long = TreeNode {
        role: "application".to_string(),
        name: "App".to_string(),
        children: vec![leaf(
            "text",
            "this is a very long label that must be truncated",
            "",
        )],
        ..TreeNode::default()
    };
    let d = digest_from_tree(
        "App",
        "App",
        Some(&root_long),
        &WalkOptions {
            max_line_len: 10,
            ..WalkOptions::default()
        },
    );
    assert_eq!(d.lines[0], "application: App");
    assert_eq!(d.lines[1], "text: this is a…");
    assert_eq!(d.lines[1].chars().count(), 16);

    // max_total_chars stops the walk mid-sibling
    let d = digest_from_tree(
        "App",
        "App",
        Some(&root),
        &WalkOptions {
            max_total_chars: 20,
            ..WalkOptions::default()
        },
    );
    let total: usize = d.lines.iter().map(|l| l.chars().count()).sum();
    assert!(total <= 20);
    assert!(d.lines.len() < 6); // walk stopped before all 5 children
}

// 5 — truncate_chars boundaries and multibyte safety
#[test]
fn truncate_chars_edges_and_multibyte_safe() {
    assert_eq!(truncate_chars("", 5), "");
    assert_eq!(truncate_chars("hello", 0), "");
    assert_eq!(truncate_chars("hello", 10), "hello");
    assert_eq!(truncate_chars("hello", 5), "hello");
    assert_eq!(truncate_chars("hello", 3), "he…");
    assert_eq!(truncate_chars("héllo", 3), "hé…");
    // Result never exceeds max chars
    for s in ["", "a", "ab", "héllo", "日本語テキスト"] {
        for max in 0..6 {
            let out = truncate_chars(s, max);
            assert!(out.chars().count() <= max, "s={s:?} max={max} out={out:?}");
            if out.chars().count() == max && max > 0 && s.chars().count() > max {
                assert!(out.ends_with('…'));
            }
        }
    }
}

// 6 — is_secretish / is_excluded_node matrix
#[test]
fn is_secretish_and_is_excluded_node_matrix() {
    assert!(is_secretish("password"));
    assert!(is_secretish("PASSWORD"));
    assert!(is_secretish("my api_token here"));
    assert!(is_secretish("pin code"));
    assert!(!is_secretish("plain document"));
    assert!(!is_secretish(""));

    // role match, trimmed, case-insensitive
    assert!(is_excluded_node("password text", "", ""));
    assert!(is_excluded_node("Password Text", "", ""));
    assert!(is_excluded_node("PASSWORD TEXT", "", ""));
    assert!(is_excluded_node(" password text ", "", ""));
    assert!(is_excluded_node("password-text", "", ""));
    assert!(!is_excluded_node("text", "", ""));
    assert!(!is_excluded_node("push button", "", ""));

    // heuristic on name/description trips exclusion
    assert!(is_excluded_node("text", "Enter your passphrase", ""));
    assert!(is_excluded_node("text", "", "dbus Token for deploy"));
    assert!(is_excluded_node("label", "my api_key is here", ""));
    assert!(is_excluded_node("entry", "pin code", ""));
    assert!(!is_excluded_node("label", "Normal button", ""));
    assert!(!is_excluded_node("frame", "", ""));
    assert!(!is_excluded_node("label", "", "untitled plain description"));
}

// 7 — redact end-to-end across credential patterns
#[test]
fn redact_credential_patterns_end_to_end() {
    assert_eq!(redact("Bearer sk-ant-12345"), "***");
    assert_eq!(redact("Basic ghp_abcdef"), "***");
    assert_eq!(redact("\"authToken\":\"ya29.xyz\""), "***\"");
    assert_eq!(redact("\"api_key\": \"gsk_123\""), "***\"");
    assert_eq!(redact("password=s3cr3t"), "***");
    assert_eq!(redact("passwd: \"hunter2\""), "***\"");
    assert_eq!(redact("token=ABC-123"), "***");
    // Clean strings pass through byte-identical
    assert_eq!(redact("plain document text"), "plain document text");
    assert_eq!(redact("disk-3 / task-list"), "disk-3 / task-list");
    assert_eq!(redact(""), "");
    // Idempotent
    let input = "Bearer sk-ant-12345 and password=s3cr3t";
    let once = redact(input);
    assert_eq!(redact(&once), once);
}

// 8 — FocusCache has_focus / best_title edges
#[test]
fn focus_cache_has_focus_and_best_title_edges() {
    let c = FocusCache::default();
    assert!(!c.has_focus());
    assert_eq!(c.best_title(), None);

    let mut c = FocusCache {
        path: Some("/a".into()),
        ..Default::default()
    };
    assert!(!c.has_focus());
    c.sender = Some(":1.1".into());
    assert!(c.has_focus());

    let c = FocusCache {
        title: Some(String::new()),
        ..Default::default()
    };
    assert_eq!(c.best_title(), None);
    let c = FocusCache {
        title: Some("   ".into()),
        ..Default::default()
    };
    assert_eq!(c.best_title(), Some("   "));
    let c = FocusCache {
        title: Some("Doc".into()),
        ..Default::default()
    };
    assert_eq!(c.best_title(), Some("Doc"));
}

// 9 — apply_focus_update path/sender/title semantics
#[test]
fn apply_focus_update_path_sender_title_semantics() {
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
    assert_eq!(cache.path.as_deref(), Some("/a"));
    assert_eq!(cache.sender.as_deref(), Some(":1.1"));

    // Same sender, different path clears title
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

    // Different sender with title takes the update's title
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
}

// 10 — parse_focus_signal StateChanged and Window Activate
#[test]
fn parse_focus_signal_state_changed_and_window_activate() {
    // StateChanged: focused, detail1=1 -> gain
    let mut msg = focus_signal(
        "org.a11y.atspi.Event.Object",
        "StateChanged",
        "/a/b/1",
        ":1.1",
    );
    msg.append_all(("focused".to_string(), 1i32));
    let u = parse_focus_signal(&msg).expect("focused gain");
    assert_eq!(u.path, "/a/b/1");
    assert_eq!(u.sender, ":1.1");
    assert_eq!(u.title, None);

    // StateChanged case-insensitive detail
    let mut msg = focus_signal(
        "org.a11y.atspi.Event.Object",
        "StateChanged",
        "/a/b/2",
        ":1.1",
    );
    msg.append_all(("FOCUSED".to_string(), 1i32));
    assert!(parse_focus_signal(&msg).is_some());

    // StateChanged detail1=0 -> focus lost -> None
    let mut msg = focus_signal(
        "org.a11y.atspi.Event.Object",
        "StateChanged",
        "/a/b/3",
        ":1.1",
    );
    msg.append_all(("focused".to_string(), 0i32));
    assert!(parse_focus_signal(&msg).is_none());

    // Non-signal message type -> None
    let mut msg = Message::method_call(
        &dbus::strings::BusName::new(":1.1").unwrap(),
        &dbus::strings::Path::new("/a/b/1").unwrap(),
        &dbus::strings::Interface::new("org.a11y.atspi.Event.Object").unwrap(),
        &dbus::strings::Member::new("StateChanged").unwrap(),
    );
    msg.set_sender(Some(dbus::strings::BusName::new(":1.1").unwrap()));
    msg.append_all(("focused".to_string(), 1i32));
    assert_eq!(msg.msg_type(), MessageType::MethodCall);
    assert!(parse_focus_signal(&msg).is_none());

    // Window Activate with title
    let mut msg = focus_signal("org.a11y.atspi.Event.Window", "Activate", "/a/w/1", ":1.1");
    msg.append_all((
        "detail".to_string(),
        "/some/path".to_string(),
        "My Window".to_string(),
    ));
    let u = parse_focus_signal(&msg).expect("activate");
    assert_eq!(u.path, "/a/w/1");
    assert_eq!(u.title.as_deref(), Some("My Window"));

    // Window Activate blank title -> None title
    let mut msg = focus_signal("org.a11y.atspi.Event.Window", "Activate", "/a/w/2", ":1.1");
    msg.append_all((
        "detail".to_string(),
        "/some/path".to_string(),
        "   ".to_string(),
    ));
    let u = parse_focus_signal(&msg).expect("activate blank title");
    assert_eq!(u.title, None);

    // Missing sender -> None
    let mut msg = Message::new_signal("/a/b/1", "org.a11y.atspi.Event.Object", "StateChanged")
        .expect("signal");
    msg.append_all(("focused".to_string(), 1i32));
    assert!(parse_focus_signal(&msg).is_none());
}

// 11 — FOCUS_MATCH_RULES are the two distinct AT-SPI rules
#[test]
fn focus_match_rules_are_distinct_atspi_rules() {
    assert_eq!(FOCUS_MATCH_RULES.len(), 2);
    assert_eq!(
        FOCUS_MATCH_RULES[0],
        "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged'"
    );
    assert_eq!(
        FOCUS_MATCH_RULES[1],
        "type='signal',interface='org.a11y.atspi.Event.Window',member='Activate'"
    );
    assert_ne!(FOCUS_MATCH_RULES[0], FOCUS_MATCH_RULES[1]);
    assert!(FOCUS_MATCH_RULES[0].contains("StateChanged"));
    assert!(FOCUS_MATCH_RULES[1].contains("Activate"));
}

// 12 — ProbeResult available / summary_line constructed directly (no daemon)
#[test]
fn probe_result_available_and_summary_line_without_daemon() {
    let available = ProbeResult {
        address: Some("unix:path=/tmp/a11y".into()),
        enabled: Some(true),
        unavailable_reason: None,
    };
    assert!(available.available());
    assert!(available.summary_line().starts_with("available"));

    let disabled = ProbeResult {
        address: Some("unix:path=/tmp/a11y".into()),
        enabled: Some(false),
        unavailable_reason: None,
    };
    assert!(disabled.available());
    assert!(disabled.summary_line().contains("IsEnabled=false"));

    let unavailable = ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: Some("GetAddress failed: no bus".into()),
    };
    assert!(!unavailable.available());
    assert!(unavailable.summary_line().starts_with("unavailable"));
}
