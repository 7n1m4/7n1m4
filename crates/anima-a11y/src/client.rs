// SPDX-License-Identifier: GPL-3.0-or-later
//! Live AT-SPI2 client: a11y bus connection, focus match rules, and the
//! on-demand focused-subtree walk.
//!
//! `dbus::blocking::Connection::new_address` is the only custom-address
//! constructor in dbus 0.9 — it connects *and* registers on the bus (Hello).
//! There is no `new_custom`; do not invent one.
//!
//! Everything returned by the bus is untrusted input. All reply parsing is
//! shape-checked and every failure degrades to `Err` with a short reason —
//! never to a guess, never to a panic.

use std::cell::OnceCell;
use std::time::{Duration, Instant};

use dbus::arg::Variant;
use dbus::blocking::Connection;
use dbus::Message;

use crate::digest::{digest_from_tree, FocusedDigest, TreeNode, WalkOptions};
use crate::focus::{parse_focus_signal, FocusUpdate, FOCUS_MATCH_RULES};

const CALL_TIMEOUT: Duration = Duration::from_millis(500);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(1);

const ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const TEXT_IFACE: &str = "org.a11y.atspi.Text";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";

/// A connected accessibility bus (a11y bus, NOT the session bus).
pub struct A11yClient {
    conn: Connection,
}

impl A11yClient {
    /// Connect to the a11y bus at `address` (from `org.a11y.Bus.GetAddress`).
    pub fn connect(address: &str) -> Result<Self, String> {
        let conn = Connection::new_address(address)
            .map_err(|e| format!("cannot connect to the a11y bus at {address}: {e}"))?;
        Ok(A11yClient { conn })
    }

    /// Install the focus match rules. Returns one result per rule; the caller
    /// decides whether partial coverage still counts as available.
    pub fn add_focus_match_rules(&self) -> Vec<(&'static str, Result<(), String>)> {
        FOCUS_MATCH_RULES
            .iter()
            .map(|rule| {
                (
                    *rule,
                    self.conn
                        .add_match_no_cb(rule)
                        .map_err(|e| format!("match rule rejected: {e}")),
                )
            })
            .collect()
    }

    /// Remove the focus match rules (probe cleanup for `--selftest`).
    /// Best-effort: returns the first error, or `Ok(())`.
    pub fn remove_focus_match_rules(&self) -> Result<(), String> {
        let mut first_err: Option<String> = None;
        for rule in FOCUS_MATCH_RULES {
            if let Err(e) = self.conn.remove_match_no_cb(rule) {
                first_err.get_or_insert(format!("remove {rule}: {e}"));
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Zero-wait poll for a focus event. `Ok(None)` = nothing pending.
    /// `Err` = the a11y bus is sick — caller should disarm the source.
    pub fn poll_focus(&self) -> Result<Option<FocusUpdate>, String> {
        match self
            .conn
            .channel()
            .blocking_pop_message(Duration::from_millis(0))
        {
            Ok(Some(msg)) => Ok(parse_focus_signal(&msg)),
            Ok(None) => Ok(None),
            Err(e) => Err(format!("a11y bus read error: {e}")),
        }
    }

    /// Resolve the application without retaining metadata across focus events.
    pub fn resolve_app_name(&self, dest: &str, path: &str) -> Result<String, String> {
        Capture::new(&self.conn, dest, path).resolve_app_name(dest, path)
    }

    /// Find the closest named window, falling back to the accessible's name.
    pub fn resolve_title(&self, dest: &str, path: &str) -> Option<String> {
        Capture::new(&self.conn, dest, path).resolve_title(dest, path)
    }

    /// Resolve fresh metadata and walk the subtree within one shared deadline.
    pub fn capture_digest(
        &self,
        dest: &str,
        path: &str,
        cached_title: Option<&str>,
        opts: &WalkOptions,
    ) -> Result<FocusedDigest, String> {
        Capture::new(&self.conn, dest, path).digest(cached_title, opts)
    }
}

trait Bus {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn request(&self, msg: Message, timeout: Duration) -> Result<Message, String>;
}

impl Bus for Connection {
    fn request(&self, msg: Message, timeout: Duration) -> Result<Message, String> {
        self.channel()
            .send_with_reply_and_block(msg, timeout)
            .map_err(|e| e.to_string())
    }
}

struct Capture<'a, B> {
    bus: &'a B,
    deadline: Instant,
    root: (&'a str, &'a str),
    role: OnceCell<Result<String, String>>,
    name: OnceCell<Result<String, String>>,
}

impl<'a, B: Bus> Capture<'a, B> {
    fn new(bus: &'a B, dest: &'a str, path: &'a str) -> Self {
        Self {
            bus,
            deadline: bus.now() + CAPTURE_TIMEOUT,
            root: (dest, path),
            role: OnceCell::new(),
            name: OnceCell::new(),
        }
    }

    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(self.bus.now())
    }

    /// Resolve the accessible that owns `path` to its application root
    /// (`GetApplication`), returning (app_bus_name, app_root_path).
    fn get_application(&self, dest: &str, path: &str) -> Result<(String, String), String> {
        let reply = self.call(dest, path, ACCESSIBLE_IFACE, "GetApplication", ())?;
        let mut it = reply.iter_init();
        let app: (String, dbus::strings::Path<'_>) = it
            .read()
            .map_err(|_| "GetApplication did not return (so)".to_string())?;
        Ok((app.0, app.1.to_string()))
    }

    /// Resolve `(bus_name, path)` of the parent accessible via the `Parent`
    /// property. `Err` when the accessible has no parent (it is the root).
    fn get_parent(&self, dest: &str, path: &str) -> Result<(String, String), String> {
        let reply = self.call(
            dest,
            path,
            PROPERTIES_IFACE,
            "Get",
            (ACCESSIBLE_IFACE.to_string(), "Parent".to_string()),
        )?;
        let mut it = reply.iter_init();
        let parent: Variant<(String, dbus::strings::Path<'_>)> = it
            .read()
            .map_err(|_| "Parent property missing".to_string())?;
        Ok((parent.0 .0, parent.0 .1.to_string()))
    }

    fn get_role_name(&self, dest: &str, path: &str) -> Result<String, String> {
        let fetch = || {
            let reply = self.call(dest, path, ACCESSIBLE_IFACE, "GetRoleName", ())?;
            reply
                .read1::<String>()
                .map_err(|_| "GetRoleName did not return s".to_string())
        };
        if (dest, path) == self.root {
            self.role.get_or_init(fetch).clone()
        } else {
            fetch()
        }
    }

    fn get_property_string(
        &self,
        dest: &str,
        path: &str,
        property: &str,
    ) -> Result<String, String> {
        let fetch = || {
            let reply = self.call(
                dest,
                path,
                PROPERTIES_IFACE,
                "Get",
                (ACCESSIBLE_IFACE, property),
            )?;
            reply
                .read1::<Variant<String>>()
                .map(|v| v.0)
                .map_err(|_| format!("property {property} missing or not s"))
        };
        if property == "Name" && (dest, path) == self.root {
            self.name.get_or_init(fetch).clone()
        } else {
            fetch()
        }
    }

    fn get_interfaces(&self, dest: &str, path: &str) -> Result<Vec<String>, String> {
        let reply = self.call(dest, path, ACCESSIBLE_IFACE, "GetInterfaces", ())?;
        let mut it = reply.iter_init();
        it.read::<Vec<String>>()
            .map_err(|_| "GetInterfaces did not return as".to_string())
    }

    fn get_text(&self, dest: &str, path: &str, limit: usize) -> Result<String, String> {
        // One extra character lets the digest signal truncation with an ellipsis.
        let end = i32::try_from(limit.saturating_add(1)).unwrap_or(i32::MAX);
        let reply = self.call(dest, path, TEXT_IFACE, "GetText", (0i32, end))?;
        let mut it = reply.iter_init();
        it.read::<String>()
            .map_err(|_| "Text.GetText did not return s".to_string())
    }

    fn get_children(&self, dest: &str, path: &str) -> Result<Vec<(String, String)>, String> {
        let reply = self.call(dest, path, ACCESSIBLE_IFACE, "GetChildren", ())?;
        let mut it = reply.iter_init();
        let kids: Vec<(String, dbus::strings::Path<'_>)> = it
            .read()
            .map_err(|_| "GetChildren did not return a(so)".to_string())?;
        Ok(kids.into_iter().map(|(d, p)| (d, p.to_string())).collect())
    }

    /// One D-Bus round trip with shape-checked reply. The reply message type
    /// is checked (an `Error` reply becomes `Err`).
    fn call(
        &self,
        dest: &str,
        path: &str,
        interface: &str,
        member: &str,
        args: impl dbus::arg::AppendAll,
    ) -> Result<Message, String> {
        let timeout = self.remaining().min(CALL_TIMEOUT);
        if timeout.as_millis() == 0 {
            return Err("accessibility capture deadline reached".into());
        }
        let msg = Message::call_with_args(dest, path, interface, member, args);
        let reply = self
            .bus
            .request(msg, timeout)
            .map_err(|e| format!("{interface}.{member} call failed: {e}"))?;
        if reply.msg_type() == dbus::MessageType::Error {
            let mut it = reply.iter_init();
            let detail: String = it.read().unwrap_or_else(|_| "no detail".to_string());
            return Err(format!("{interface}.{member} returned error: {detail}"));
        }
        Ok(reply)
    }

    /// Application name via a bounded Parent walk, stopping at the node with
    /// role `application` — never crossing into the a11y registry's desktop
    /// frame (the registry sits *above* application roots on this bus).
    fn app_name_via_parent_walk(&self, dest: &str, path: &str) -> Result<String, String> {
        let mut cur = (dest.to_string(), path.to_string());
        for _ in 0..16 {
            match self.get_role_name(&cur.0, &cur.1) {
                Ok(role) if role.to_lowercase().trim().starts_with("application") => {
                    return self
                        .get_property_string(&cur.0, &cur.1, "Name")
                        .ok()
                        .filter(|n| !n.trim().is_empty())
                        .or_else(|| Some(cur.0.clone()))
                        .ok_or_else(|| "application accessible has no name".to_string());
                }
                _ => match self.get_parent(&cur.0, &cur.1) {
                    Ok(parent) => cur = parent,
                    Err(e) => return Err(format!("no application ancestor found: {e}")),
                },
            }
        }
        Err("application ancestor chain exceeded 16 levels".to_string())
    }

    /// Best-effort application name for `dest` at `path`. An application root
    /// resolves to itself first (never to the registry above it); otherwise
    /// `GetApplication` — verified to reference an application-role node, or
    /// distrusted in favor of the parent walk (the registry's desktop frame
    /// is a common wrong answer on this bus).
    fn resolve_app_name(&self, dest: &str, path: &str) -> Result<String, String> {
        if let Ok(role) = self.get_role_name(dest, path) {
            if role.to_lowercase().trim().starts_with("application") {
                if let Ok(name) = self.get_property_string(dest, path, "Name") {
                    if !name.trim().is_empty() {
                        return Ok(name);
                    }
                }
                return Ok(dest.to_string());
            }
        }
        match self.get_application(dest, path) {
            Ok((app_dest, app_path)) => {
                // Trust but verify: the reference must name an application root.
                let is_application = self
                    .get_role_name(&app_dest, &app_path)
                    .map(|r| r.to_lowercase().trim().starts_with("application"))
                    .unwrap_or(false);
                if !is_application {
                    return self.app_name_via_parent_walk(dest, path);
                }
                if let Ok(name) = self.get_property_string(&app_dest, &app_path, "Name") {
                    if !name.trim().is_empty() {
                        return Ok(name);
                    }
                }
                Ok(app_dest) // nameless application: bus name still identifies the app
            }
            Err(_) => self.app_name_via_parent_walk(dest, path),
        }
    }

    /// Window-ish title for `dest` at `path`: nearest ancestor (or self) with
    /// an exact role of window/frame/dialog/alert carrying a non-empty Name;
    /// the walk stops at the application root (never crossing into the
    /// registry's desktop frame). Falls back to the node's own Name.
    fn resolve_title(&self, dest: &str, path: &str) -> Option<String> {
        const WINDOWISH: [&str; 4] = ["window", "frame", "dialog", "alert"];
        let mut cur = (dest.to_string(), path.to_string());
        let mut own_name: Option<String> = None;
        for _ in 0..16 {
            let role = self
                .get_role_name(&cur.0, &cur.1)
                .map(|r| r.trim().to_lowercase())
                .unwrap_or_default();
            let name = self
                .get_property_string(&cur.0, &cur.1, "Name")
                .ok()
                .filter(|n| !n.trim().is_empty());
            if own_name.is_none() {
                own_name = name.clone();
            }
            if WINDOWISH.contains(&role.as_str()) {
                if let Some(n) = name {
                    return Some(n);
                }
            }
            if role.starts_with("application") {
                // Application roots have the registry's desktop frame as their
                // parent — the title of "main" there is not this app's window.
                break;
            }
            match self.get_parent(&cur.0, &cur.1) {
                Ok(parent) => cur = parent,
                Err(_) => break,
            }
        }
        own_name
    }

    /// Build the live subtree for `dest` at `path` with the node budget already
    /// spent down through the recursion. Excluded subtrees are not descended
    /// into (saves D-Bus round trips inside password managers).
    fn build_tree(
        &self,
        dest: &str,
        path: &str,
        depth: usize,
        opts: &WalkOptions,
        budget: &mut usize,
    ) -> Option<TreeNode> {
        if depth > opts.max_depth || *budget == 0 || self.remaining().as_millis() == 0 {
            return None;
        }
        *budget -= 1;
        let role = self
            .get_role_name(dest, path)
            .unwrap_or_else(|_| "unknown".to_string());
        let name = self
            .get_property_string(dest, path, "Name")
            .unwrap_or_default();
        let description = self
            .get_property_string(dest, path, "Description")
            .unwrap_or_default();

        // Exclusion decision — stop here, do not recurse into the subtree.
        if crate::digest::is_excluded_node(&role, &name, &description) {
            return Some(TreeNode {
                role,
                name,
                description,
                text: None,
                protected_state: false,
                children: Vec::new(),
            });
        }

        // Digest labels prefer names. Avoid requesting text that cannot be used.
        let text = if name.trim().is_empty()
            && opts.max_line_len > 0
            && self
                .get_interfaces(dest, path)
                .is_ok_and(|ifaces| ifaces.iter().any(|i| i == TEXT_IFACE))
        {
            self.get_text(dest, path, opts.max_line_len)
                .ok()
                .filter(|t| !t.is_empty())
        } else {
            None
        };

        let mut children = Vec::new();
        if depth < opts.max_depth && *budget > 0 {
            if let Ok(kids) = self.get_children(dest, path) {
                for (cdest, cpath) in kids {
                    if *budget == 0 || self.remaining().as_millis() == 0 {
                        break;
                    }
                    if let Some(child) = self.build_tree(&cdest, &cpath, depth + 1, opts, budget) {
                        children.push(child);
                    }
                }
            }
        }
        Some(TreeNode {
            role,
            name,
            description,
            text,
            protected_state: false,
            children,
        })
    }

    fn digest(
        &self,
        cached_title: Option<&str>,
        opts: &WalkOptions,
    ) -> Result<FocusedDigest, String> {
        let (dest, path) = self.root;
        let app = self.resolve_app_name(dest, path)?;
        let title = cached_title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| self.resolve_title(dest, path))
            .unwrap_or_else(|| "untitled".to_string());
        let mut budget = opts.max_nodes;
        let tree = self.build_tree(dest, path, 0, opts, &mut budget);
        if self.remaining().as_millis() == 0 {
            return Err("accessibility capture deadline reached".into());
        }
        Ok(digest_from_tree(&app, &title, tree.as_ref(), opts))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    struct Fixture {
        clock: Cell<Instant>,
        latency: Duration,
        root_roles: Cell<usize>,
        root_names: Cell<usize>,
        text_end: Cell<Option<i32>>,
    }

    impl Fixture {
        fn new(latency: Duration) -> Self {
            Self {
                clock: Cell::new(Instant::now()),
                latency,
                root_roles: Cell::new(0),
                root_names: Cell::new(0),
                text_end: Cell::new(None),
            }
        }
    }

    impl Bus for Fixture {
        fn now(&self) -> Instant {
            self.clock.get()
        }

        fn request(&self, msg: Message, timeout: Duration) -> Result<Message, String> {
            self.clock.set(self.now() + self.latency.min(timeout));
            if timeout < self.latency {
                return Err("timeout".into());
            }
            let reply = Message::new_signal("/fixture", "org.example.Fixture", "Reply").unwrap();
            let root = msg.path().as_deref() == Some("/root");
            let unnamed = msg.path().as_deref() == Some("/unnamed");
            match msg.member().as_deref().unwrap() {
                "GetRoleName" => {
                    if root {
                        self.root_roles.set(self.root_roles.get() + 1);
                    }
                    Ok(reply.append1(if root { "application" } else { "text" }))
                }
                "Get" => {
                    let (_, key) = msg.read2::<String, String>().unwrap();
                    if root && key == "Name" {
                        self.root_names.set(self.root_names.get() + 1);
                    }
                    let value = if key == "Name" && !unnamed {
                        "Editor"
                    } else {
                        ""
                    };
                    Ok(reply.append1(Variant(value)))
                }
                "GetChildren" => {
                    let count = if root { 199 } else { 0 };
                    let children = (0..count)
                        .map(|i| (":1.1", dbus::Path::new(format!("/item{i}")).unwrap()))
                        .collect::<Vec<_>>();
                    Ok(reply.append1(children))
                }
                "GetInterfaces" => {
                    assert!(unnamed, "a named node should use its label immediately");
                    Ok(reply.append1(vec![TEXT_IFACE]))
                }
                "GetText" => {
                    let (begin, end) = msg.read2::<i32, i32>().unwrap();
                    assert_eq!(begin, 0);
                    self.text_end.set(Some(end));
                    Ok(reply.append1("abcdef"))
                }
                other => panic!("unexpected request {other}"),
            }
        }
    }

    #[test]
    fn capture_reuses_root_and_caps_slow_walk() {
        let bus = Fixture::new(Duration::from_millis(73));
        let start = bus.now();
        let capture = Capture::new(&bus, ":1.1", "/root");
        let err = capture.digest(None, &WalkOptions::default()).unwrap_err();
        assert!(err.contains("deadline"));
        assert_eq!(bus.now() - start, CAPTURE_TIMEOUT);
        assert_eq!(bus.root_roles.get(), 1);
        assert_eq!(bus.root_names.get(), 1);
    }

    #[test]
    fn capture_skips_named_text_and_limits_unnamed_text() {
        let bus = Fixture::new(Duration::ZERO);
        let capture = Capture::new(&bus, ":1.1", "/root");
        let opts = WalkOptions {
            max_nodes: 1,
            max_line_len: 5,
            ..Default::default()
        };
        let digest = capture.digest(None, &opts).unwrap();
        assert_eq!(digest.lines, ["application: Edit…"]);
        assert_eq!(bus.text_end.get(), None);
        let mut budget = 1;
        let unnamed = capture
            .build_tree(":1.1", "/unnamed", 0, &opts, &mut budget)
            .unwrap();
        assert_eq!(bus.text_end.get(), Some(6));
        assert_eq!(
            digest_from_tree("Editor", "", Some(&unnamed), &opts).lines,
            ["text: abcd…"]
        );
    }

    #[test]
    fn capture_stops_mid_sibling_at_node_budget() {
        let bus = Fixture::new(Duration::ZERO);
        let capture = Capture::new(&bus, ":1.1", "/root");
        let opts = WalkOptions {
            max_nodes: 3,
            ..Default::default()
        };
        let digest = capture.digest(None, &opts).unwrap();
        assert_eq!(
            digest.lines,
            ["application: Editor", "text: Editor", "text: Editor"]
        );
        let mut budget = 3;
        let root = capture
            .build_tree(":1.1", "/root", 0, &opts, &mut budget)
            .unwrap();
        assert_eq!(root.children.len(), 2);
        assert_eq!(budget, 0);
    }
}
