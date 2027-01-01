// SPDX-License-Identifier: MIT
//! airi-a11y — AT-SPI2 (a11y bus) awareness for AIRI.
//!
//! Two layers, strictly on demand:
//!   1. discovery + focus tracking on the *accessibility bus* (not the session
//!      bus) — `org.a11y.Bus.GetAddress` / `org.a11y.Status.IsEnabled` on the
//!      session bus, then a separate connection to the a11y bus with focus
//!      match rules;
//!   2. a capped, redacted focused-subtree digest — computed only when the
//!      daemon asks (`capture_digest`), never pushed anywhere, never persisted
//!      by this crate.
//!
//! No password content crosses this boundary: role `password text`, a
//! `protected` state flag, or a case-insensitive credential-ish heuristic on
//! role/name/description all skip the node's line *and* its subtree. Caps:
//! 200 nodes, depth 8, 500 chars per node, 4000 chars per digest.
//!
//! Unit tests in this crate never touch a live bus; they exercise synthetic
//! in-memory trees (`digest`) and synthetic D-Bus messages (`focus`).

pub mod client;
pub mod digest;
pub mod discover;
pub mod focus;
pub mod redact;

pub use client::A11yClient;
pub use digest::{
    digest_from_tree, is_excluded_node, is_secretish, truncate_chars, FocusedDigest, TreeNode,
    WalkOptions,
};
pub use discover::{fetch_a11y_address, fetch_is_enabled, probe, ProbeResult};
pub use focus::{
    apply_focus_update, parse_focus_signal, FocusCache, FocusUpdate, FOCUS_MATCH_RULES,
};

#[cfg(test)]
mod tdd_w115_tests {
    use super::*;

    fn node(role: &str, name: &str) -> TreeNode {
        TreeNode {
            role: role.to_string(),
            name: name.to_string(),
            ..TreeNode::default()
        }
    }

    #[test]
    fn reexports_and_modules_agree_on_secretish_and_walk_defaults() {
        assert_eq!(
            crate::is_secretish("API_KEY=1"),
            crate::digest::is_secretish("API_KEY=1")
        );
        assert!(is_secretish("PaSsPhRaSe hint"));
        assert!(!is_secretish(""));
        assert!(!is_secretish("window control"));
        let o = WalkOptions::default();
        assert_eq!(
            (o.max_nodes, o.max_depth, o.max_line_len, o.max_total_chars),
            (200, 8, 500, 4000)
        );
        assert_eq!(crate::TreeNode::default(), TreeNode::default());
    }

    #[test]
    fn digest_none_root_is_empty_but_keeps_app_and_title() {
        let d = digest_from_tree("App", "Title", None, &WalkOptions::default());
        assert_eq!(d.app, "App");
        assert_eq!(d.title, "Title");
        assert!(d.lines.is_empty());
        assert_eq!(d.text_length, 0);
        assert_eq!(d.skipped_password_nodes, 0);
    }

    #[test]
    fn blank_role_defaults_to_object_and_label_is_trimmed() {
        let root = node("  ", "  Hello  ");
        let d = digest_from_tree("A", "T", Some(&root), &WalkOptions::default());
        assert_eq!(d.lines, vec!["object: Hello".to_string()]);
        assert_eq!(d.text_length, "object: Hello".chars().count());
    }

    #[test]
    fn label_falls_back_name_then_text_then_description() {
        let mut root = node("label", "");
        root.text = Some("  from text ".to_string());
        root.description = "from desc".to_string();
        let d = digest_from_tree("A", "T", Some(&root), &WalkOptions::default());
        assert_eq!(d.lines, vec!["label: from text".to_string()]);

        let mut root2 = node("label", "   ");
        root2.description = "from desc".to_string();
        let d2 = digest_from_tree("A", "T", Some(&root2), &WalkOptions::default());
        assert_eq!(d2.lines, vec!["label: from desc".to_string()]);
    }

    #[test]
    fn whitespace_only_node_emits_no_line_but_visits_children() {
        let mut root = node("group", "   ");
        root.children = vec![node("button", "OK")];
        let d = digest_from_tree("A", "T", Some(&root), &WalkOptions::default());
        assert_eq!(d.lines, vec!["button: OK".to_string()]);
    }

    #[test]
    fn line_exactly_at_total_cap_is_kept_next_line_stops_walk() {
        let mut root = node("group", "root");
        root.children = vec![node("button", "one"), node("button", "two")];
        // "group: root"=11, "button: one"=11 -> cap 22 keeps root+one, drops two.
        let opts = WalkOptions {
            max_total_chars: 22,
            ..WalkOptions::default()
        };
        let d = digest_from_tree("A", "T", Some(&root), &opts);
        assert_eq!(
            d.lines,
            vec!["group: root".to_string(), "button: one".to_string()]
        );
        assert_eq!(d.text_length, 22);
    }

    #[test]
    fn truncate_edge_caps() {
        assert_eq!(truncate_chars("abcd", 0), "");
        assert_eq!(truncate_chars("abcd", 1), "…");
        assert_eq!(truncate_chars("abcd", 2), "a…");
        assert_eq!(truncate_chars("ab", 2), "ab");
        assert_eq!(truncate_chars("", 0), "");
    }

    #[test]
    fn excluded_node_role_match_is_trimmed_and_case_insensitive() {
        assert!(is_excluded_node("  Password Text ", "", ""));
        assert!(is_excluded_node("PASSWORD-TEXT", "", ""));
        assert!(is_excluded_node("label", "", "enter your Token here"));
        assert!(!is_excluded_node("button", "Submit", "Send the form"));
    }

    #[test]
    fn focus_cache_best_title_and_has_focus_edges() {
        let mut c = FocusCache::default();
        assert_eq!(c.best_title(), None);
        assert!(!c.has_focus());
        c.title = Some(String::new());
        assert_eq!(c.best_title(), None);
        c.title = Some("  padded  ".to_string());
        assert_eq!(c.best_title(), Some("  padded  "));
        c.path = Some("/a".to_string());
        assert!(!c.has_focus());
        c.sender = Some("org.example.App".to_string());
        assert!(c.has_focus());
        assert_eq!(FOCUS_MATCH_RULES.len(), 2);
        assert_eq!(FOCUS_MATCH_RULES[0], focus::FOCUS_MATCH_OBJECT);
        assert_eq!(FOCUS_MATCH_RULES[1], focus::FOCUS_MATCH_WINDOW);
    }

    #[test]
    fn focus_update_same_path_different_sender_clears_title() {
        let mut c = FocusCache {
            app: Some("Old".to_string()),
            title: Some("Old title".to_string()),
            path: Some("/a".to_string()),
            sender: Some(":1.1".to_string()),
        };
        let u = FocusUpdate {
            path: "/a".to_string(),
            sender: ":1.2".to_string(),
            title: None,
        };
        apply_focus_update(&mut c, &u);
        assert_eq!(c.title, None);
        assert_eq!(c.app, None);
        assert_eq!(c.sender.as_deref(), Some(":1.2"));
        assert!(c.has_focus());
    }
}

#[cfg(test)]
mod tdd_w115_root_tests {
    #[test]
    fn root_probe_result_available_enabled_true() {
        let p = crate::ProbeResult {
            address: Some("unix:path=/run/user/1000/at-spi/bus".to_string()),
            enabled: Some(true),
            unavailable_reason: None,
        };
        assert!(p.available());
        assert_eq!(
            p.summary_line(),
            "available (a11y bus address fetched; apps are asked to build trees)"
        );
    }

    #[test]
    fn root_probe_result_unavailable_ignores_enabled_and_address() {
        let p = crate::ProbeResult {
            address: Some("unix:path=/run/user/1000/at-spi/bus".to_string()),
            enabled: None,
            unavailable_reason: Some("no a11y bus".to_string()),
        };
        assert!(!p.available());
        assert_eq!(p.summary_line(), "unavailable (no a11y bus)");

        let q = crate::ProbeResult {
            address: None,
            enabled: Some(true),
            unavailable_reason: Some("boom".to_string()),
        };
        assert!(!q.available());
        assert_eq!(q.summary_line(), "unavailable (boom)");
    }

    #[test]
    fn root_focus_cache_default_then_apply_update_with_title() {
        let mut cache = crate::FocusCache::default();
        assert_eq!(cache.best_title(), None);
        assert!(!cache.has_focus());

        let update = crate::FocusUpdate {
            path: "/org/a11y/atspi/accessible/42".to_string(),
            sender: ":1.77".to_string(),
            title: Some("Editor - notes.txt".to_string()),
        };
        crate::apply_focus_update(&mut cache, &update);
        // FocusUpdate has no `focused` field (fields: path/sender/title);
        // has_focus() is path.is_some() && sender.is_some() after apply.
        assert_eq!(cache.best_title(), Some("Editor - notes.txt"));
        assert!(cache.has_focus());
        assert_eq!(cache.path.as_deref(), Some("/org/a11y/atspi/accessible/42"));
        assert_eq!(cache.sender.as_deref(), Some(":1.77"));
    }

    #[test]
    fn root_focus_match_rules_exact_strings() {
        assert_eq!(crate::FOCUS_MATCH_RULES.len(), 2);
        assert_eq!(
            crate::FOCUS_MATCH_RULES,
            &[
                "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged'",
                "type='signal',interface='org.a11y.atspi.Event.Window',member='Activate'",
            ]
        );
    }

    #[test]
    fn root_parse_focus_signal_rejects_non_signal_message() {
        // Mirror focus.rs test helper: signals use Message::new_signal; a
        // method-call message (not MessageType::Signal) must be dropped.
        let mut msg = dbus::Message::new_method_call(
            "org.example.App",
            "/org/a11y/atspi/accessible/1",
            "org.a11y.atspi.Event.Object",
            "StateChanged",
        )
        .expect("method call");
        msg.set_sender(Some(
            dbus::strings::BusName::new("org.example.App").expect("sender"),
        ));
        msg.append_all(("focused".to_string(), 1i32));
        assert!(crate::parse_focus_signal(&msg).is_none());

        // Unknown signal interface/member also dropped via root path.
        let mut sig = dbus::Message::new_signal(
            "/org/a11y/atspi/accessible/1",
            "org.example.Other",
            "SomethingElse",
        )
        .expect("signal");
        sig.set_sender(Some(
            dbus::strings::BusName::new("org.example.App").expect("sender"),
        ));
        assert!(crate::parse_focus_signal(&sig).is_none());
    }
}
