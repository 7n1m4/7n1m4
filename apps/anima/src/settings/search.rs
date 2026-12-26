// SPDX-License-Identifier: MIT
//! Settings search ranks the visible catalog and carries typed targets through selection.

use std::collections::HashSet;

use rune::{Chord, ChordKey, ChordMod, El, Key, KeyEvent, Tx, col, row, text_input};

use super::{Target, attention_needed, go_back, handles_back, open_stage, route_row};
use crate::{Screen, State, theme};

const SEARCH: &str = "settings-search";
pub(super) const EXTERNAL_TOOLS_RESULT: &str = "settings-search-result-external-tools";
const SEARCH_CHORD: Chord = Chord::new(ChordKey::Char('k')).with(ChordMod::Primary);
const FIND_CHORD: Chord = Chord::new(ChordKey::Char('f')).with(ChordMod::Primary);

pub(super) struct SearchItem {
    pub(super) id: String,
    title: String,
    category: String,
    description: String,
    route: String,
    pub(super) target: Target,
    title_folded: String,
    category_folded: String,
    description_folded: String,
    id_folded: String,
    route_folded: String,
    keywords: Vec<String>,
}

impl SearchItem {
    pub(super) fn new(
        id: &str,
        title: &str,
        category: &str,
        description: &str,
        keywords: &[&str],
        route: &str,
        target: Target,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            category: category.into(),
            description: description.into(),
            route: route.into(),
            title_folded: title.to_lowercase(),
            category_folded: category.to_lowercase(),
            // Account help joins several public fields with prose. Match the
            // explicit fields, not the prose or a phrase spanning two values.
            description_folded: match target {
                Target::Provider { .. } => String::new(),
                _ => description.to_lowercase(),
            },
            target,
            id_folded: id.to_lowercase(),
            route_folded: route.to_lowercase(),
            keywords: keywords.iter().map(|value| value.to_lowercase()).collect(),
        }
    }

    fn tier(&self, query: &str) -> Option<u8> {
        if self.title_folded.contains(query) {
            return Some(0);
        }
        let keyword = self.keywords.iter().any(|keyword| keyword.contains(query));
        if !(keyword
            || self.category_folded.contains(query)
            || self.description_folded.contains(query))
        {
            return None;
        }
        Some(
            if self.id_folded.contains(query) || self.route_folded.contains(query) {
                1
            } else if keyword
                || (self.category_folded == query && matches!(self.target, Target::Provider { .. }))
            {
                // Enter on a provider category should still open the saved account first.
                2
            } else {
                3
            },
        )
    }
}

#[derive(Default)]
pub(super) struct SearchIndex {
    items: Vec<SearchItem>,
}

impl SearchIndex {
    pub(super) fn new(mut items: Vec<SearchItem>) -> Self {
        let mut seen = HashSet::with_capacity(items.len());
        items.retain_mut(|item| {
            // The original, case-sensitive route is only needed during deduplication.
            seen.insert(if item.route.is_empty() {
                item.id.clone()
            } else {
                std::mem::take(&mut item.route)
            })
        });
        Self { items }
    }

    pub(super) fn search(&self, query: &str) -> Vec<&SearchItem> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return self.items.iter().take(8).collect();
        }
        // Keep only the bounded visible slice. Insertion after equal tiers preserves source order.
        let mut results: Vec<(u8, &SearchItem)> = Vec::with_capacity(12);
        for item in &self.items {
            let Some(tier) = item.tier(&query) else {
                continue;
            };
            let at = results.partition_point(|(existing, _)| *existing <= tier);
            if at < 12 {
                if results.len() == 12 {
                    results.pop();
                }
                results.insert(at, (tier, item));
            }
        }
        results.into_iter().map(|(_, item)| item).collect()
    }
}

pub(super) fn pick(s: &mut State, tx: &mut Tx, target: Target, key: String) {
    if matches!(target, Target::ChatProvider) && !s.providers.list_active() {
        // Preserve search and any open provider draft if the list changed since indexing.
        super::refresh(s);
        return;
    }
    let tools = matches!(target, Target::ExternalTools);
    if tools && !crate::integrations::show_mcp(s) {
        s.notice =
            Some("Open Integrations & Permissions to finish the current action first.".into());
        super::refresh(s);
        return;
    }
    // Restore the tool query to its hit, not a text input that summons a phone keyboard.
    let key = if tools {
        EXTERNAL_TOOLS_RESULT.into()
    } else if key == SEARCH && s.mobile {
        "settings-back".into()
    } else {
        key
    };
    s.settings.return_key = match target {
        // Stage and Chat clear the shell stack; reopening Settings there is
        // a new visit, not a return from the selected search result.
        Target::Screen(Screen::Stage | Screen::Chat)
        | Target::General
        | Target::ReduceMotion
        | Target::Login => None,
        _ => Some((key, tx.by_keys())),
    };
    if !tools {
        s.settings.dismiss_search();
    }
    match target {
        Target::ExternalTools => s.navigate(Screen::Integrations),
        Target::Screen(Screen::Story) => {
            s.navigate(Screen::Story);
            crate::story::open_scene(s);
        }
        Target::StoryPreferences => {
            s.navigate(Screen::Story);
            crate::story::open_preferences(s);
        }
        Target::Screen(screen) => s.navigate(screen),
        Target::ChatProvider => {
            s.navigate(Screen::Providers);
            tx.scroll_into_view(if crate::providers::accounts(s).is_empty() {
                "providers-new"
            } else {
                "provider-chat-picker"
            });
        }
        Target::Voice(panel) => {
            s.navigate(Screen::Voice);
            s.voice.open_provider(panel);
        }
        Target::Stage(page) => open_stage(s, page),
        Target::General => s.settings.reveal_preferences("general-language"),
        Target::ReduceMotion => s.settings.reveal_preferences("general-reduce-motion"),
        Target::Login => s.settings.reveal_preferences("general-login"),
        Target::Card(id) => {
            s.navigate(Screen::Cards);
            crate::library::edit_card(s, id);
        }
        Target::Provider { id, instance } => {
            s.navigate(Screen::Providers);
            crate::providers::edit_provider(s, id, instance);
        }
    }
}

fn first_result(s: &mut State, tx: &mut Tx) {
    let target = s
        .settings
        .index
        .search(&s.settings.search.text)
        .first()
        .map(|item| item.target.clone());
    if let Some(target) = target {
        pick(s, tx, target, SEARCH.into());
    }
}

/// A profile refresh can remove the originating control while results or an editor are open.
pub(super) fn focus_target<'a>(s: &State, key: &'a str) -> &'a str {
    let general = &s.settings.general;
    let available = match key {
        "settings-attention-character" => attention_needed(s, Screen::Cards),
        "settings-attention-provider" => attention_needed(s, Screen::Providers),
        "general-retry" => general.unavailable,
        "general-save" => general.can_save(),
        "general-reduce-motion" => general.editable(),
        "general-login" | "general-login-retry" | "general-login-status" => {
            return s.settings.login.focus_key();
        }
        "general-discard" => general.error == Some(super::GeneralError::SaveFailed),
        "dismiss-notice" => s.notice.is_some(),
        _ => true,
    };
    if available { key } else { "settings-back" }
}

fn show_search(s: &mut State, origin: Option<&str>) {
    if !s.settings.search_open {
        // A shortcut arrives with the actual focused control. Pointer focus has
        // already moved to the field by the time its focus callback runs.
        let origin = origin.unwrap_or(&s.settings.last_focus);
        if origin.starts_with("settings-filter-") {
            // Opening search unmounts the area chooser, not its opener.
            "settings-areas".clone_into(&mut s.settings.focus_return);
        } else if origin != SEARCH {
            origin.clone_into(&mut s.settings.focus_return);
        }
        s.settings.area_open = false;
        s.settings.search_open = true;
    }
}

fn search_shortcut(event: &KeyEvent, tx: &Tx) -> bool {
    // Rune also accepts an already-resolved logical Command without physical modifiers.
    if event.mods.is_empty() {
        return event.is_command('k') || event.is_command('f');
    }
    SEARCH_CHORD.matches_tx(event, tx) || FIND_CHORD.matches_tx(event, tx)
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    // The focused input hears this before the shell's window-level handler.
    if !s.interactive() || s.window_hidden() || tx.key_repeat() {
        return false;
    }
    if matches!(event.key, Key::Escape | Key::BrowserBack) && handles_back(s) {
        go_back(s, tx);
        return true;
    }
    if s.screen != Screen::Settings
        || s.settings.stage_route.is_some()
        || s.settings.search.is_composing()
    {
        return false;
    }
    let focused = tx.focused() == Some(SEARCH);
    if focused && s.settings.search_open && matches!(event.key, Key::Enter) && !event.mods.shift {
        first_result(s, tx);
        return true;
    }
    if (!tx.text_focused() || focused) && search_shortcut(event, tx) {
        show_search(s, tx.focused());
        let query = &mut s.settings.search;
        query.set_selection(0, query.text.len());
        tx.focus(SEARCH, true);
        return true;
    }
    false
}

pub(super) fn search_row(s: &State) -> El {
    let t = &s.theme;
    let search = text_input(&s.settings.search, t.kit.ty.ui)
        .key(SEARCH)
        // Back, the field and results share document order ahead of Clear.
        // A single Tab reaches the first hit without trapping Shift+Tab.
        .tab_index(i32::from(s.settings.search_open))
        .label("Search settings")
        .placeholder("Search settings…", t.muted)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(48.0)
        .px(12.0)
        .radius(8.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .focus_border(t.accent)
        .color(t.text)
        .on_edit(|s: &mut State| &mut s.settings.search)
        .on_input_change(|s: &mut State, tx| {
            // Returning from a keyboard selection restores a closed search box.
            // Start a new search on the next real edit, including paste or IME.
            s.settings.search_open = true;
            tx.scroll_to_instant("settings-results-scroll", 0.0, 0.0);
        })
        .on_press(|s: &mut State| show_search(s, None))
        .on_focus_change(|s: &mut State, focused, _| {
            if focused && !std::mem::take(&mut s.settings.suppress_focus) {
                show_search(s, None);
            }
        })
        .on_input_key(key);
    let mut search_row = row().w_full().center_y().gap(8.0).child(search);
    if !s.settings.search.text.is_empty() {
        search_row = search_row.child(
            theme::tx_button(t, "settings-search-clear", "Clear search", |s, tx| {
                s.settings.search.replace_text("");
                s.settings.search_open = true;
                tx.scroll_to_instant("settings-results-scroll", 0.0, 0.0);
                tx.focus(SEARCH, false);
            })
            .tab_always(true),
        );
    }
    search_row
}

pub(super) fn results(s: &State, results: Vec<&SearchItem>) -> El {
    let t = &s.theme;
    let mut content = col().w_full().gap(16.0).child(theme::title(
        t,
        if s.settings.search.text.trim().is_empty() {
            "Suggestions"
        } else {
            "Search results"
        },
    ));
    if results.is_empty() {
        content = content.child(
            theme::hint(t, "No results")
                .key("settings-search-empty")
                .role("status"),
        );
    }
    for item in results {
        let target = item.target.clone();
        let help = format!("{} · {}", item.category, item.description);
        content = content.child(
            route_row(
                t,
                &format!("settings-search-result-{}", item.id),
                &item.title,
                &help,
                super::icon(t, target.icon_screen()),
                false,
                move |s, tx| pick(s, tx, target.clone(), SEARCH.into()),
            )
            .tab_index(1)
            .tab_always(true),
        );
    }
    content
}
