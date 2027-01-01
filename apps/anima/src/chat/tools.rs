// SPDX-License-Identifier: MIT

//! Per-turn model tool permission.
//!
//! Tools are off by default. The switch is the only local grant: it discovers
//! the tools of peers explicitly started in Integrations, and only the names
//! checked for this send reach the runtime. Nothing here is stored as authority
//! or survives the turn or a conversation switch.

use crate::{State, theme};
use anima_runtime::chat::ToolGrant;
use anima_runtime::integrations::PeerState;
use rune::{El, col};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Tools {
    enabled: bool,
    loading: bool,
    generation: u64,
    discovered: Vec<String>,
    allowed: HashSet<String>,
}

impl Tools {
    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }
    /// The reviewed allowlist for one send, or `None` when this turn grants no
    /// tool. An enabled switch with nothing checked grants nothing.
    pub(super) fn grant(&self) -> Option<ToolGrant> {
        if !self.enabled {
            return None;
        }
        let names: Vec<String> = self
            .discovered
            .iter()
            .filter(|name| self.allowed.contains(*name))
            .cloned()
            .collect();
        (!names.is_empty()).then(|| ToolGrant::reviewed(names))
    }
}

fn discover(s: &mut State) {
    if s.chat.tools.loading {
        return;
    }
    s.chat.tools.generation = s.chat.tools.generation.wrapping_add(1);
    let generation = s.chat.tools.generation;
    s.chat.tools.loading = true;
    s.task(
        |runtime| async move {
            let mut tools = Vec::new();
            let Ok(peers) = runtime.mcp_peers().await else {
                return tools;
            };
            for peer in peers
                .into_iter()
                .filter(|peer| peer.state == PeerState::Running)
            {
                if let Ok(found) = runtime.mcp_tools(&peer.name).await {
                    tools.extend(
                        found
                            .into_iter()
                            .map(|tool| format!("{}::{}", peer.name, tool.name)),
                    );
                }
            }
            tools
        },
        move |s, tools| {
            if s.chat.tools.generation != generation {
                return;
            }
            s.chat.tools.loading = false;
            s.chat.tools.discovered = tools;
            let current = s.chat.tools.discovered.clone();
            s.chat.tools.allowed.retain(|name| current.contains(name));
        },
    );
}

fn toggle(s: &mut State) {
    if s.chat.tools.enabled {
        // Revoking drops the reviewed names with the switch.
        s.chat.tools = Tools::default();
        return;
    }
    s.chat.tools.enabled = true;
    discover(s);
}

pub(super) fn toggle_button(s: &State) -> El {
    let t = s.conversation_theme();
    let active = s.chat.tools.enabled;
    let label = if active {
        "Tools · On"
    } else {
        "Tools · Off"
    };
    theme::wrapping_button(t, "chat-tools-toggle", label, active, toggle)
        .role("switch")
        .label("Allow model tools for this send")
        .checked(active)
        .description("This send alone can use the tools you allow here. Nothing is saved.")
        .preserve_focus_on_press(true)
}

pub(super) fn notice(s: &State) -> Option<El> {
    let t = s.conversation_theme();
    if !s.chat.tools.enabled {
        // Off: desktop has the switch in the header, mobile in View.
        return None;
    }
    let mut panel = col()
        .key("chat-tools")
        .w_full()
        .min_w(0.)
        .gap(6.)
        .child(toggle_button(s));
    if s.chat.tools.loading {
        return Some(
            panel.child(
                theme::hint(t, "Looking for running tools…")
                    .key("chat-tools-loading")
                    .role("status"),
            ),
        );
    }
    if s.chat.tools.discovered.is_empty() {
        return Some(
            panel.child(
                theme::hint(
                    t,
                    "No running server offers tools. Start one in Integrations first.",
                )
                .key("chat-tools-empty")
                .role("status"),
            ),
        );
    }
    for name in &s.chat.tools.discovered {
        let checked = s.chat.tools.allowed.contains(name);
        let selected = name.clone();
        panel = panel.child(
            theme::wrapping_button(t, &format!("chat-tool-{name}"), name, checked, move |s| {
                if !s.chat.tools.allowed.remove(&selected) {
                    s.chat.tools.allowed.insert(selected.clone());
                }
            })
            .role("checkbox")
            .label(format!("Allow {name} for this send"))
            .checked(checked)
            .preserve_focus_on_press(true),
        );
    }
    Some(panel)
}
