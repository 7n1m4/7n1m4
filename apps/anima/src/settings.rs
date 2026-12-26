// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::sync::LazyLock;

use anima_core::settings::GeneralSettings;
use anima_runtime::provider_tools::ProviderCategory;
use regex::Regex;
use rune::{
    BackGestureEvent, Cx, El, LineCap, ScrollSpec, Shape, TextEdit, Tx, canvas, col, el, row, text,
};

use crate::theme::Selected;
use crate::{Screen, State, stage, theme};

pub(crate) mod appearance;
mod catalog;
mod profile;
mod search;

use appearance::{ThemeEditor, appearance};
use catalog::{DESTINATIONS, catalog};
pub(crate) use search::key;
use search::{SearchIndex, SearchItem, pick};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StagePage {
    Captions,
    Controls,
    Models,
    Stickers,
    Profile,
}

#[derive(Clone, Copy)]
struct StageRoute {
    page: StagePage,
    origin: Screen,
}

#[derive(Clone)]
enum Target {
    Screen(Screen),
    Stage(StagePage),
    General,
    ReduceMotion,
    StoryPreferences,
    Card(String),
    Provider { id: String, instance: String },
}

impl Target {
    fn icon_screen(&self) -> Screen {
        match self {
            Self::Screen(screen) => *screen,
            Self::Stage(StagePage::Profile) | Self::Card(_) => Screen::Cards,
            Self::Stage(_) => Screen::Stage,
            Self::General | Self::ReduceMotion => Screen::Settings,
            Self::StoryPreferences => Screen::Story,
            Self::Provider { .. } => Screen::Providers,
        }
    }
}

// Only the language, script and region identify a requested interface locale.
// Variants, extensions and private-use subtags must be well formed, but remain
// in the original preference rather than the display name.
static LOCALE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A([A-Za-z]{2,8})(?:-([A-Za-z]{4}))?(?:-([A-Za-z]{2}|[0-9]{3}))?",
        r"(?:-(?:[A-Za-z0-9]{5,8}|[0-9][A-Za-z0-9]{3}))*",
        r"(?:-[0-9A-WY-Za-wy-z](?:-[A-Za-z0-9]{2,8})+)*",
        r"(?:-[xX](?:-[A-Za-z0-9]{1,8})+)?\z",
    ))
    .expect("valid interface locale pattern")
});

fn locale_summary(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return "Requested: system default. Interface: English only.".into();
    }
    let Some(parts) = LOCALE_TAG.captures(value) else {
        return "Unrecognized language code. Using system default. Interface: English only.".into();
    };
    let script = parts.get(2);
    let region = parts.get(3);
    let end = region.or(script).map_or(parts[1].len(), |part| part.end());
    // The matched prefix is ASCII, including the separators between subtags.
    let mut locale = value[..end].to_ascii_lowercase();
    if let Some(script) = script {
        locale[script.start()..script.start() + 1].make_ascii_uppercase();
    }
    if let Some(region) = region {
        locale[region.range()].make_ascii_uppercase();
    }
    format!("Requested: {locale}. Interface: English only.")
}

const GENERAL_SAVE_FAILED_AWAY: &str =
    "Could not save general preferences. Open Settings to retry.";

#[derive(Clone, Copy, Eq, PartialEq)]
enum GeneralError {
    InvalidLanguage,
    SaveFailed,
}

#[derive(Default)]
struct GeneralEditor {
    baseline: Option<GeneralSettings>,
    unavailable: bool,
    locale: String,
    language: TextEdit,
    reduced_motion: bool,
    saving: bool,
    saved: bool,
    error: Option<GeneralError>,
}

impl GeneralEditor {
    fn editable(&self) -> bool {
        self.baseline.is_some() && !self.unavailable && !self.saving
    }

    fn can_save(&self) -> bool {
        self.editable() && (self.language_changed() || self.motion_changed())
    }

    fn language_changed(&self) -> bool {
        self.baseline
            .as_ref()
            .is_some_and(|base| self.language.text != base.language)
    }

    fn motion_changed(&self) -> bool {
        self.baseline
            .as_ref()
            .is_some_and(|base| self.reduced_motion != base.disable_transitions)
    }

    fn edited(&mut self) {
        self.saved = false;
        self.error = None;
    }

    fn discard(&mut self) {
        if let Some(base) = &self.baseline {
            self.language.replace_text(&base.language);
            self.reduced_motion = base.disable_transitions;
            self.edited();
        }
    }

    fn loaded(&mut self, general: GeneralSettings) {
        self.unavailable = false;
        if self.baseline.as_ref() == Some(&general) {
            return;
        }
        if self
            .baseline
            .as_ref()
            .is_none_or(|base| base.language != general.language)
        {
            self.locale = locale_summary(&general.language);
        }
        // A different window may have changed one preference while this one edits the other.
        if !self.language_changed() && self.language.text != general.language {
            self.language.replace_text(&general.language);
            self.saved = false;
        }
        if !self.motion_changed() && self.reduced_motion != general.disable_transitions {
            self.reduced_motion = general.disable_transitions;
            self.saved = false;
        }
        self.baseline = Some(general);
        if !self.language_changed() && !self.motion_changed() {
            self.error = None;
        }
    }
}

fn valid_locale(raw: &str) -> bool {
    // The editor accepts a short language code and multi-character subtags.
    // A pasted line break must not silently turn two fragments into one code.
    let value = raw.trim();
    let mut parts = value.split('-');
    !raw.contains(['\r', '\n'])
        && (value.is_empty()
            || (parts.next().is_some_and(|language| language.len() <= 3)
                && parts.all(|part| part.len() >= 2)
                && LOCALE_TAG.is_match(value)))
}

fn save_general(s: &mut State) {
    if !s.interactive() || !s.settings.general.can_save() {
        return;
    }
    let editor = &mut s.settings.general;
    let language = if editor.language_changed() {
        if !valid_locale(&editor.language.text) {
            editor.error = Some(GeneralError::InvalidLanguage);
            return;
        }
        Some(editor.language.text.trim().to_owned())
    } else {
        None
    };
    let reduced_motion = editor.motion_changed().then_some(editor.reduced_motion);
    editor.saving = true;
    editor.edited();
    s.begin_preference_save();
    s.task(
        move |handle| async move {
            handle
                .update::<GeneralSettings>(move |general| {
                    if let Some(language) = language {
                        general.language = language;
                    }
                    if let Some(reduced_motion) = reduced_motion {
                        general.disable_transitions = reduced_motion;
                    }
                })
                .await
        },
        |s, result| {
            let editor = &mut s.settings.general;
            editor.saving = false;
            match result {
                Ok(saved) => {
                    editor.baseline = None;
                    editor.loaded(saved);
                    editor.saved = true;
                }
                Err(_) => {
                    editor.error = Some(GeneralError::SaveFailed);
                    if s.interactive()
                        && (s.screen != Screen::Settings
                            || s.settings.stage_route.is_some()
                            || s.settings.search_open)
                    {
                        s.notice = Some(GENERAL_SAVE_FAILED_AWAY.into());
                    }
                }
            }
        },
    );
}

#[derive(Clone, Copy)]
enum AboutPage {
    Overview,
    Notices,
    Reading(&'static Notice),
}

pub(crate) struct Settings {
    search: TextEdit,
    search_open: bool,
    reveal_general: Option<&'static str>,
    suppress_focus: bool,
    last_focus: String,
    focus_return: String,
    return_key: Option<(String, bool)>,
    selected: Option<&'static str>,
    scroll: f32,
    index: SearchIndex,
    provider_categories: Option<HashMap<String, ProviderCategory>>,
    stage_route: Option<StageRoute>,
    profile_editor: profile::ProfileEditor,
    general: GeneralEditor,
    theme: ThemeEditor,
    about: AboutPage,
    build: BuildInfo,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search: TextEdit::default(),
            search_open: false,
            reveal_general: None,
            suppress_focus: false,
            last_focus: "settings-back".into(),
            focus_return: "settings-back".into(),
            return_key: None,
            selected: None,
            scroll: 0.0,
            index: SearchIndex::default(),
            provider_categories: None,
            stage_route: None,
            profile_editor: profile::ProfileEditor::default(),
            general: GeneralEditor::default(),
            theme: ThemeEditor::default(),
            about: AboutPage::Overview,
            build: BuildInfo::compiled(),
        }
    }
}

impl Settings {
    #[cfg(feature = "ui-test")]
    pub(crate) fn set_search(&mut self, query: &str) {
        self.search.replace_text(query);
        self.search_open = true;
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn search_ready(&self) -> bool {
        self.search_open
            && self.stage_route.is_none()
            && !self.search.text.trim().is_empty()
            && self
                .index
                .search(&self.search.text)
                .first()
                .is_some_and(|item| matches!(item.target, Target::Screen(Screen::Story)))
    }

    fn dismiss_search(&mut self) {
        self.search_open = false;
        self.reveal_general = None;
        self.search.focused = false;
        self.suppress_focus = false;
        self.search.replace_text("");
    }
}

pub(crate) fn open_stage(s: &mut State, page: StagePage) {
    if !s.interactive() {
        return;
    }
    let origin = s
        .settings
        .stage_route
        .map_or(s.screen, |route| route.origin);
    close_editor(s);
    // Set the destination before the shell activates Settings so a direct
    // menu entry does not build an index for an invisible hub.
    s.settings.stage_route = Some(StageRoute { page, origin });
    if s.screen != Screen::Settings {
        s.settings.return_key = None;
        s.navigate(Screen::Settings);
    } else if origin == Screen::Settings {
        s.settings.selected = Some(page.destination().id);
    }
    match page {
        StagePage::Captions => stage::caption_settings::open(s),
        StagePage::Controls => stage::strip::open(s),
        StagePage::Models => stage::customizer::open(s),
        StagePage::Stickers => stage::stickers::open(s),
        StagePage::Profile => profile::open(s),
    }
}

fn close_editor(s: &mut State) {
    let Some(route) = s.settings.stage_route.take() else {
        return;
    };
    match route.page {
        StagePage::Captions => stage::caption_settings::leave(s),
        StagePage::Controls => stage::strip::leave(s),
        StagePage::Models => stage::customizer::leave(s),
        StagePage::Stickers => stage::stickers::leave(s),
        StagePage::Profile => profile::leave(s),
    }
}

pub(crate) fn leave(s: &mut State) {
    if s.settings.stage_route.is_some() {
        close_editor(s);
        s.settings.return_key = None;
    }
    s.settings.dismiss_search();
}

/// Remember which editors had an accepted write when Quit started draining.
#[derive(Clone, Copy, Default)]
pub(crate) struct PreferenceSaves {
    general: bool,
    appearance: bool,
}

pub(crate) fn preference_saves(s: &State) -> PreferenceSaves {
    PreferenceSaves {
        general: s.settings.general.saving,
        appearance: s.settings.theme.saving,
    }
}

pub(crate) fn saving_preferences(s: &State) -> bool {
    let pending = preference_saves(s);
    pending.general || pending.appearance
}

/// A validation warning, failed read or older rejection must not redirect Quit.
pub(crate) fn failed_preference(s: &State, interrupted: PreferenceSaves) -> Option<Screen> {
    if interrupted.general && s.settings.general.error == Some(GeneralError::SaveFailed) {
        Some(Screen::Settings)
    } else if interrupted.appearance && s.settings.theme.save_failed() {
        Some(Screen::Appearance)
    } else {
        None
    }
}

pub(crate) fn recover_preference(s: &mut State, target: Screen) {
    if target == Screen::Settings {
        leave(s);
        s.settings.return_key = None;
        s.settings.reveal_general = Some("general-save");
    }
}

pub(crate) fn saving_profile(s: &State) -> bool {
    s.settings.profile_editor.saving()
}

/// An accepted Save can still be waiting for the profile writer after Back.
/// Drain every editor, not just the currently visible one.
pub(crate) fn committing(s: &State) -> bool {
    saving_preferences(s)
        || saving_profile(s)
        || stage::caption_settings::committing(s)
        || stage::strip::committing(s)
        || stage::customizer::committing(s)
}

/// An inline editor has no shell stack entry. Direct menu entries do, so after
/// dismissing any nested action let the shell pop the original Stage or Chat.
pub(crate) fn back(s: &mut State) -> bool {
    let Some(route) = s.settings.stage_route else {
        return false;
    };
    match route.page {
        StagePage::Models if stage::customizer::back(s) => return true,
        StagePage::Stickers if stage::stickers::back(s) => return true,
        _ => {}
    }
    if route.origin != Screen::Settings {
        return false;
    }
    close_editor(s);
    refresh(s);
    true
}

#[cfg(feature = "ui-test")]
pub(crate) fn studio_ready(s: &State) -> bool {
    match s.settings.stage_route.map(|route| route.page) {
        Some(StagePage::Captions) => s.stage.caption_editor.ready(),
        Some(StagePage::Controls) => stage::strip::ready(s),
        Some(StagePage::Models) => stage::customizer::ready(s),
        Some(StagePage::Stickers) => s.stage.stickers.ready("stickers"),
        Some(StagePage::Profile) => profile::ready(s),
        None => false,
    }
}

pub(crate) fn refresh(s: &mut State) {
    if s.screen != Screen::Settings || s.settings.stage_route.is_some() {
        return;
    }
    let providers = crate::providers::accounts(s);
    let need_categories = !providers.is_empty() && s.settings.provider_categories.is_none();
    let mut entries = Vec::with_capacity(s.cards.len() + catalog::CATALOG_LEN + providers.len());
    for card in &s.cards {
        // Identifiers are carried as typed values, never interpolated into a URL and reparsed.
        let (title, help) = if card.name.trim().is_empty() {
            ("Unnamed Character", "Edit the Unnamed Character card.")
        } else {
            (card.name.as_str(), "Edit this character card.")
        };
        entries.push(SearchItem::new(
            &format!("card-{}", card.id),
            title,
            "Character Cards",
            help,
            &[&card.id],
            &format!("card:{}", card.id),
            Target::Card(card.id.clone()),
        ));
    }
    entries.extend(catalog());
    for provider in providers {
        let instance = provider.instance_id.as_deref().unwrap_or("");
        let title = provider
            .label
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(&provider.id);
        // The account's kind is a protocol, not its task. Only use the compiled
        // registry for categories, never endpoint strings or opaque config.
        let (category, task) = match s
            .settings
            .provider_categories
            .as_ref()
            .and_then(|map| map.get(&provider.id))
        {
            Some(ProviderCategory::Chat) => ("Providers (Chat)", "conversation"),
            Some(ProviderCategory::Speech) => ("Providers (Speech)", "synthesis"),
            Some(ProviderCategory::Transcription) => ("Providers (Hearing)", "transcription"),
            None => ("Providers", ""),
        };
        let mut help = String::from("Edit this provider account.");
        if title != provider.id.as_str() {
            help.push(' ');
            help.push_str(&provider.id);
        }
        if !provider.model.is_empty() {
            help.push_str(" · ");
            help.push_str(&provider.model);
        }
        entries.push(SearchItem::new(
            &format!("prov-{}:{instance}", provider.id),
            title,
            category,
            &help,
            &[&provider.id, &provider.kind, &provider.model, task],
            &format!("provider:{}:{}{instance}", provider.id.len(), provider.id),
            Target::Provider {
                id: provider.id.clone(),
                instance: instance.into(),
            },
        ));
    }
    s.settings.index = SearchIndex::new(entries);
    if need_categories && s.interactive() {
        // The registry is immutable and profile-independent. Load it once, only
        // for saved accounts. A late result enriches the *current* account list.
        s.settings.provider_categories = Some(HashMap::new());
        s.task(
            |handle| async move {
                handle
                    .provider_definitions()
                    .await
                    .map(|rows| rows.into_iter().map(|row| (row.id, row.category)).collect())
            },
            |s, result| {
                s.settings.provider_categories = result.ok();
                if s.settings.provider_categories.is_some() {
                    refresh(s);
                }
            },
        );
    }
}

/// The shell fences overlapping saves and supplies each section independently.
/// Preserve both the last good baseline and any draft when a read fails.
pub(crate) fn apply_general(s: &mut State, general: Option<GeneralSettings>) {
    let editor = &mut s.settings.general;
    if let Some(general) = general {
        editor.loaded(general);
    } else {
        editor.unavailable = true;
        editor.saved = false;
    }
}

pub(crate) fn apply_theme(s: &mut State, loaded: bool) {
    if loaded {
        s.settings.theme.loaded(s.theme_settings.clone());
    } else {
        s.settings.theme.unavailable();
    }
}

/// A partial refresh may repair the last unavailable section by itself.
pub(crate) fn preferences_unavailable(s: &State) -> bool {
    s.settings.general.unavailable || s.settings.theme.read_unavailable()
}

pub(crate) fn apply_snapshot(s: &mut State) {
    if s.settings.editing_profile() {
        profile::refresh(s);
    }
    refresh(s);
}

pub(crate) fn activate(s: &mut State, target: Screen) {
    if target != Screen::Settings {
        s.settings.search.focused = false;
        s.settings.search_open = false;
    }
    if target == Screen::Settings {
        refresh(s);
    } else if target == Screen::About {
        s.settings.about = AboutPage::Overview;
    }
}

fn handles_back(s: &State) -> bool {
    match s.screen {
        // Returning from a result can restore the closed field's focus. Back
        // must not dismiss a second, invisible layer before leaving the hub.
        Screen::Settings => s.settings.stage_route.is_none() && s.settings.search_open,
        Screen::About => !matches!(s.settings.about, AboutPage::Overview),
        Screen::Appearance => true,
        _ => false,
    }
}

fn go_back(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Settings && handles_back(s) {
        s.settings.dismiss_search();
        tx.scroll_to_instant("settings-scroll", 0.0, s.settings.scroll);
        tx.focus(
            search::focus_target(s, &s.settings.focus_return).to_owned(),
            tx.by_keys(),
        );
        return;
    }
    if s.screen == Screen::About {
        match s.settings.about {
            AboutPage::Reading(notice) => {
                tx.clear_text_selection();
                open_notices(s);
                tx.scroll_into_view(notice.key);
                tx.focus(notice.key, true);
                return;
            }
            AboutPage::Notices => {
                s.settings.about = AboutPage::Overview;
                tx.scroll_into_view("about-notices");
                tx.focus("about-notices", true);
                return;
            }
            AboutPage::Overview => {}
        }
    }
    s.back();
}

fn header(s: &State, title: &str) -> El {
    row()
        .w_full()
        .min_h(44.0)
        .center_y()
        .gap(16.0)
        .child(
            theme::tx_button(s.page_theme(), "settings-back", "Back", go_back)
                .tab_index(i32::from(s.settings.search_open))
                .on_focus_change(|s: &mut State, focused, _| {
                    if focused && s.screen == Screen::Settings && s.settings.stage_route.is_none() {
                        s.settings.last_focus = "settings-back".into();
                    }
                }),
        )
        .child(
            theme::title(s.page_theme(), title)
                .wrap_anywhere()
                .grow(1.0)
                .min_w(0.0)
                .key(if s.settings.stage_route.is_some() {
                    "settings-stage-title"
                } else {
                    "settings-title"
                }),
        )
}

fn icon(t: &theme::Theme, screen: Screen) -> El {
    let path = match screen {
        Screen::Cards => "M8 9a4 4 0 1 0 8 0a4 4 0 1 0-8 0M5 21v-2a7 7 0 0 1 14 0v2",
        Screen::Providers => "M8 8h8v8H8zM12 2v6M12 16v6M2 12h6M16 12h6",
        Screen::Memory => "M8 3h8v18H8zM8 7H5v10h3M16 7h3v10h-3M11 7h2M11 11h2M11 15h2",
        Screen::Data => "M4 6h16v14H4zM3 3h18v3H3zM9 10h6",
        Screen::Voice => {
            "M9 4a3 3 0 0 1 6 0v8a3 3 0 0 1-6 0zM6 11v1a6 6 0 0 0 12 0v-1M12 18v4M8 22h8"
        }
        Screen::Appearance => "M12 3a9 9 0 1 0 9 9h-5a4 4 0 0 1-4-4z",
        Screen::About => "M12 11v7M12 7v1M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0",
        _ => "M4 4h16v13H9l-5 4zM8 8h8M8 12h5",
    };
    canvas(
        Shape::new()
            .view_box(24.0, 24.0)
            .stroke_svg(path, 1.6, LineCap::Round, t.accent),
    )
    .size(24.0, 24.0)
    .a11y_hidden()
}

fn route_row(
    t: &theme::Theme,
    key: &str,
    title: &str,
    help: &str,
    screen: Screen,
    selected: bool,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let focus_key = key.to_owned();
    row()
        .key(key)
        .role("button")
        .label(title)
        .description(help)
        .focusable(true)
        .focus_on_press()
        .press_on_return()
        .on_focus_change(move |s: &mut State, focused, _| {
            if focused && s.screen == Screen::Settings && !s.settings.search_open {
                s.settings.last_focus = focus_key.clone();
            }
        })
        .min_h(72.0)
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .radius(12.0)
        .fill(if selected { t.subtle } else { t.surface })
        .border(1.0, t.border)
        .focus_border(t.accent)
        .hover_fill(t.subtle)
        .press_fill(t.subtle)
        .press_scale(if t.reduced_motion { 1.0 } else { 0.95 })
        .selected(selected)
        .on_press(press)
        .child(icon(t, screen))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .child(
                    text(title)
                        .font(t.kit.ty.ui_medium)
                        .color(t.text)
                        .wrap_anywhere(),
                )
                .child(theme::hint(t, help).wrap_anywhere()),
        )
        .child(
            canvas(Shape::new().view_box(16.0, 16.0).stroke_svg(
                "M6 3l5 5-5 5",
                1.5,
                LineCap::Round,
                t.muted,
            ))
            .size(16.0, 16.0)
            .a11y_hidden(),
        )
}

fn general_preferences(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.general;
    let enabled = s.interactive() && editor.editable();
    let mut body = col()
        .key("general-preferences")
        // Search results replace the scroll view. Resolve the requested control
        // on the returning view, without opening a keyboard for Reduce motion.
        .on_mount(|s: &mut State, tx| {
            if s.notice.as_deref() == Some(GENERAL_SAVE_FAILED_AWAY) {
                s.notice = None;
                s.settings.reveal_general.get_or_insert("general-save");
            }
            if let Some(target) = s.settings.reveal_general.take() {
                let key = if s.settings.general.unavailable {
                    "general-retry"
                } else {
                    target
                };
                tx.scroll_center_in_instant("settings-scroll", key);
                tx.focus_when_shown_in("general-preferences", key, true);
            }
        })
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.surface)
        .child(theme::title(t, "General Preferences"));
    if editor.baseline.is_some() {
        let language = theme::id_field_changed(
            t,
            "general-language",
            "Language code",
            &editor.language,
            |s| &mut s.settings.general.language,
            |s, _| s.settings.general.edited(),
        );
        body = body
            .child(theme::hint(t, &editor.locale).key("general-locale"))
            .child(theme::hint(
                t,
                "Leave the language code blank to follow your system.",
            ))
            .child(if enabled {
                language
            } else {
                language.disabled(true).inert()
            })
            .child(
                theme::button(
                    t,
                    "general-reduce-motion",
                    if editor.reduced_motion {
                        "Reduce motion · On"
                    } else {
                        "Reduce motion · Off"
                    },
                    |s| {
                        let editor = &mut s.settings.general;
                        editor.reduced_motion = !editor.reduced_motion;
                        editor.edited();
                    },
                )
                .role("switch")
                .checked(editor.reduced_motion)
                .disabled(!enabled),
            )
            .child(theme::hint(
                t,
                "Turn off animated transitions and keep dynamic hue still.",
            ));
    } else if editor.unavailable {
        body = body.child(
            theme::hint(
                t,
                "Language preference unavailable. Using system default. Interface: English only.",
            )
            .key("general-locale"),
        );
    }
    if editor.unavailable {
        body = body
            .child(
                theme::hint(
                    t,
                    "Could not read general preferences. Retry before saving changes.",
                )
                .key("general-load-error")
                .role("alert")
                .color(t.danger),
            )
            .child(theme::button(
                t,
                "general-retry",
                "Retry general preferences",
                State::refresh,
            ));
    } else if editor.baseline.is_none() {
        body = body.child(theme::hint(t, "Loading general preferences…").role("status"));
    } else if let Some(error) = editor.error {
        let message = match error {
            GeneralError::InvalidLanguage => {
                "Use a language code such as en or zh-Hant, or leave it blank for the system default."
            }
            GeneralError::SaveFailed => {
                "Could not save general preferences. Your edits are still here. Try saving again."
            }
        };
        body = body.child(
            theme::hint(t, message)
                .key("general-error")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.saved {
        body = body.child(
            theme::hint(t, "General preferences saved.")
                .key("general-saved")
                .role("status"),
        );
    }
    body = body.child(
        theme::primary(
            t,
            "general-save",
            if editor.saving {
                "Saving…"
            } else {
                "Save general"
            },
            save_general,
        )
        .disabled(!s.interactive() || !editor.can_save()),
    );
    if editor.error == Some(GeneralError::SaveFailed) {
        body = body.child(theme::button(
            t,
            "general-discard",
            "Discard changes",
            |s| {
                s.settings.general.discard();
            },
        ));
    }
    body
}

fn attention_needed(s: &State, screen: Screen) -> bool {
    s.ready()
        && match screen {
            Screen::Cards => s.cards.is_empty(),
            Screen::Providers => crate::providers::accounts(s).is_empty(),
            _ => false,
        }
}

fn hub(s: &State, wide: bool) -> El {
    let t = &s.theme;
    let content = if s.settings.search_open {
        search::results(s)
    } else {
        let mut content = col().w_full().gap(16.0);
        let columns = || {
            if wide { row().items_start() } else { col() }
                .w_full()
                .gap(16.0)
        };
        let column = |view: El| {
            if wide {
                view.grow(1.0).min_w(0.0)
            } else {
                view.w_full()
            }
        };
        let needs_character = attention_needed(s, Screen::Cards);
        let needs_provider = attention_needed(s, Screen::Providers);
        if needs_character || needs_provider {
            let mut attention = columns();
            for (needed, key, title, help, screen) in [
                (
                    needs_character,
                    "settings-attention-character",
                    "Create your first character",
                    "Choose who you would like to spend time with.",
                    Screen::Cards,
                ),
                (
                    needs_provider,
                    "settings-attention-provider",
                    "Set up an inference provider",
                    "Choose a language model before sending your first message.",
                    Screen::Providers,
                ),
            ] {
                if needed {
                    attention = attention.child(column(route_row(
                        t,
                        key,
                        title,
                        help,
                        screen,
                        false,
                        move |s, tx| pick(s, tx, Target::Screen(screen), key.into()),
                    )));
                }
            }
            content = content
                .child(theme::title(t, "Needs attention"))
                .child(attention);
        }
        let mut studio = col()
            .key("settings-studio")
            .gap(12.0)
            .child(theme::title(t, catalog::STUDIO));
        for page in StagePage::ALL {
            studio = studio.child(page.destination().row(s));
        }
        let mut places = col()
            .key("settings-destinations")
            .gap(12.0)
            .child(theme::title(t, "Explore"));
        for item in DESTINATIONS {
            places = places.child(item.row(s));
        }
        if wide {
            studio = studio.child(general_preferences(s));
        }
        content = content.child(columns().child(column(studio)).child(column(places)));
        if !wide {
            content = content.child(general_preferences(s));
        }
        content
    };
    col()
        .key("settings-page")
        // Restore once on the actual hub mount, never via a queued update that
        // could later steal focus from a different editor on the same Screen.
        .on_mount(|s: &mut State, tx| {
            if let Some((key, by_keys)) = s.settings.return_key.take() {
                s.settings.suppress_focus = key == "settings-search";
                tx.scroll_to_instant("settings-scroll", 0.0, s.settings.scroll);
                tx.return_focus(search::focus_target(s, &key).to_owned(), by_keys);
            }
        })
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header(s, "Settings"))
        // The search stays outside the scroll viewport on both phone and desktop.
        .child(search::search_row(s))
        .child(
            col()
                .key(if s.settings.search_open {
                    "settings-results-scroll"
                } else {
                    "settings-scroll"
                })
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .on_scroll_offset_state(|s: &mut State, position, tx| {
                    if !s.settings.search_open {
                        s.settings.scroll = position.offset[1];
                    }
                    tx.live_only();
                })
                .child(content),
        )
}

struct BuildInfo {
    version: String,
    branch: String,
    commit: String,
    built_on: String,
}

impl BuildInfo {
    fn resolve<'a>(lookup: impl Fn(&str) -> &'a str) -> Self {
        fn stamp(value: &str, fallback: &str) -> String {
            let value = value.trim();
            if value.is_empty() {
                fallback.into()
            } else {
                value.into()
            }
        }
        Self {
            version: stamp(lookup("VERSION"), "unspecified"),
            branch: stamp(lookup("BRANCH"), "unspecified"),
            commit: stamp(lookup("COMMIT"), "unspecified"),
            built_on: stamp(lookup("BUILT_ON"), "bundled build (no build stamps)"),
        }
    }

    fn compiled() -> Self {
        Self::resolve(|key| match key {
            "VERSION" => option_env!("VERSION").unwrap_or(""),
            "BRANCH" => option_env!("BRANCH").unwrap_or(""),
            "COMMIT" => option_env!("COMMIT").unwrap_or(""),
            "BUILT_ON" => option_env!("BUILT_ON").unwrap_or(""),
            _ => "",
        })
    }
}

fn build_card(t: &theme::Theme, info: &BuildInfo) -> El {
    col()
        .key("about-build")
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(t.surface)
        .child(theme::title(t, "Build info"))
        .child(theme::hint(t, &format!("Version: {}", info.version)))
        .child(theme::hint(t, &format!("Branch: {}", info.branch)))
        .child(theme::hint(t, &format!("Commit: {}", info.commit)))
        .child(theme::hint(t, &format!("Built on: {}", info.built_on)))
}

// A row carries the document itself, never a filename to resolve against the
// filesystem. Source names identify the bundled originals on every platform.
struct Notice {
    key: &'static str,
    title: &'static str,
    source: &'static str,
    covers: Option<&'static str>,
    text: &'static str,
}

const DISTRIBUTION: Notice = Notice {
    key: "about-distribution",
    title: "Distribution notice set",
    source: "THIRD_PARTY_NOTICES.md",
    covers: None,
    text: include_str!("../../../THIRD_PARTY_NOTICES.md"),
};
const LIVE2D_POLICY: Notice = Notice {
    key: "about-live2d",
    title: "Live2D release policy",
    source: "docs/design-live2d-legal-gate.md",
    covers: None,
    text: include_str!("../../../docs/design-live2d-legal-gate.md"),
};

// Keep the displayed basename, source and compiled bytes tied to one literal.
macro_rules! license {
    ($file:literal, $covers:literal) => {
        Notice {
            key: concat!("about-license-", $file),
            title: $file,
            source: concat!("LICENSES/", $file),
            covers: Some($covers),
            text: include_str!(concat!("../../../LICENSES/", $file)),
        }
    };
}

const LICENSES: &[Notice] = &[
    license!("MIT.txt", "Anima source code and MIT-licensed components."),
    license!(
        "BSD-3-Clause.txt",
        "BSD-licensed components; retained notices for the Flutter SDK."
    ),
    license!(
        "Apache-2.0.txt",
        "Apache-2.0 components, including a2ui_core in the Flutter client."
    ),
    license!(
        "MPL-2.0.txt",
        "MPL-2.0 components, including the dbus package in the Flutter client."
    ),
    license!(
        "ISC.txt",
        "ISC components, including the legacy yaml package."
    ),
    license!(
        "OFL-1.1.txt",
        "Bundled fonts; individual copyright notices are in the distribution notice set."
    ),
    license!(
        "Spine-Runtimes-License-Agreement-2025-04-05.txt",
        "Spine Runtimes 4.2; Copyright 2013–2025 Esoteric Software LLC."
    ),
    license!(
        "Spine-Runtimes-License-Agreement-2019-05-01.txt",
        "Spine Runtimes 4.0 and 4.1; Copyright 2013–2019 Esoteric Software LLC."
    ),
    license!(
        "GPL-3.0-or-later.txt",
        "Alternative license for JSZip in the former web client."
    ),
];

/// Open the offline catalog from the About overview.
pub(crate) fn open_notices(s: &mut State) {
    s.settings.about = AboutPage::Notices;
}

#[cfg(feature = "ui-test")]
pub(crate) fn notices_ready(s: &State) -> bool {
    s.screen == Screen::About && matches!(s.settings.about, AboutPage::Notices)
}

fn notice_row(t: &theme::Theme, notice: &'static Notice) -> El {
    route_row(
        t,
        notice.key,
        notice.title,
        notice.covers.unwrap_or(notice.source),
        Screen::About,
        false,
        move |s, tx| {
            s.settings.about = AboutPage::Reading(notice);
            tx.scroll_to_instant("about-scroll", 0.0, 0.0);
            tx.focus("settings-back", true);
        },
    )
}

fn notice_reader(t: &theme::Theme, notice: &Notice) -> El {
    let mut body = col().w_full().gap(12.0).child(
        theme::hint(t, notice.source)
            .key("about-source")
            .wrap_anywhere(),
    );
    let text_key = if let Some(covers) = notice.covers {
        body = body.child(theme::hint(t, covers).key("about-coverage"));
        "about-license-text"
    } else {
        "about-notice-text"
    };
    body.child(
        text(notice.text)
            .key(text_key)
            .font(t.kit.ty.body)
            .color(t.text)
            .w_full()
            .wrap_anywhere()
            .selectable(true)
            .caret_browsing(true),
    )
}

fn about(s: &State) -> El {
    let t = &s.theme;
    let (title, body) = match s.settings.about {
        AboutPage::Overview => {
            let mut body = col().w_full().gap(16.0)
                .child(theme::title(t, "Anima"))
                .child(theme::hint(t, "A personal companion, built with Rust and Rune. Your profile and application state belong to one local runtime."))
                .child(theme::hint(t, "MIT · Anima source code"))
                .child(build_card(t, &s.settings.build))
                .child(theme::title(t, "Links"));
            for (key, label, url) in [
                (
                    "about-docs",
                    "Documentation",
                    "https://github.com/7n1m4/7n1m4/tree/main/docs",
                ),
                ("about-github", "GitHub", "https://github.com/7n1m4/7n1m4"),
            ] {
                body = body.child(
                    route_row(t, key, label, url, Screen::About, false, move |s, tx| {
                        if tx
                            .open_url_then(url, |s: &mut State, result, _| {
                                if result.is_err() {
                                    s.notice = Some(
                                        "The link could not be opened. Please try again.".into(),
                                    );
                                }
                            })
                            .is_err()
                        {
                            s.notice =
                                Some("The link could not be opened. Please try again.".into());
                        }
                    })
                    .role("link"),
                );
            }
            body = body.child(route_row(
                t,
                "about-notices",
                "Third-party notices",
                "Bundled license texts and distribution notices",
                Screen::About,
                false,
                |s, tx| {
                    open_notices(s);
                    tx.scroll_to_instant("about-scroll", 0.0, 0.0);
                    tx.focus("settings-back", true);
                },
            ));
            ("About", body)
        }
        AboutPage::Notices => {
            let mut body = col().w_full().gap(16.0)
                 .child(theme::hint(t, "Every user of a build that embeds the Spine Runtimes must hold their own Spine Editor license. Redistribution must include the copyright notice and full agreement.").key("about-spine"))
                 .child(theme::hint(t, "No character model is bundled. Character assets are user-supplied, and you are responsible for the license of every asset you load.").key("about-models"))
                 .child(theme::hint(t, "Cubism Core is not bundled. Live2D requires a user-supplied Core and the maintainer’s legal review before release. Live2D and Cubism notices are not shipped.").key("about-cubism"))
                 .child(notice_row(t, &DISTRIBUTION))
                 .child(notice_row(t, &LIVE2D_POLICY))
                 .child(theme::title(t, "License texts"))
                 .child(theme::hint(t, "Read or copy these files from LICENSES/ offline. Some notices cover earlier versions of Anima.").key("about-sources"));
            for license in LICENSES {
                body = body.child(notice_row(t, license));
            }
            ("Third-party notices", body)
        }
        AboutPage::Reading(notice) => (notice.title, notice_reader(t, notice)),
    };
    col()
        .key("about-page")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header(s, title))
        .child(
            col()
                .key("about-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
}

fn stage_pane(s: &State, route: StageRoute) -> El {
    let item = route.page.destination();
    let body = match route.page {
        StagePage::Captions => stage::caption_settings::view(s),
        StagePage::Controls => stage::strip::view(s),
        StagePage::Models => stage::customizer::view(s),
        StagePage::Stickers => stage::stickers::view(s),
        StagePage::Profile => profile::view(s),
    };
    col()
        .key(format!("settings-page-{}", item.id))
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(s.theme.bg)
        .on_mount(|s: &mut State, tx| {
            tx.scroll_to_instant("settings-stage-scroll", 0.0, 0.0);
            let by_keys = s
                .settings
                .return_key
                .as_ref()
                .is_some_and(|(_, by_keys)| *by_keys);
            tx.focus("settings-back", by_keys);
        })
        .on_unmount(move |s: &mut State, tx| {
            if s.interactive()
                && s.screen == route.origin
                && (s.screen == Screen::Stage || (s.mobile && s.screen == Screen::Chat))
            {
                tx.return_focus(stage::menu_key(s), tx.focus_visible());
            }
        })
        .child(header(s, item.title))
        .child(
            col()
                .key("settings-stage-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let mut page = match s.screen {
        Screen::Appearance => appearance(s, cx.window_size().0 - left - right),
        Screen::About => about(s),
        _ => match s.settings.stage_route {
            Some(route) => stage_pane(s, route),
            None => hub(s, cx.window_size().0 - left - right >= 768.0),
        },
    }
    // Replace the entire route immediately without suppressing later in-page motion.
    .transition(rune::Transition::none())
    .mount_whole();
    if handles_back(s) {
        page = page.on_back_gesture(|s: &mut State, event, tx| {
            if matches!(event, BackGestureEvent::Committed) {
                go_back(s, tx);
            }
            true
        });
    }
    if !s.mobile {
        return page;
    }
    el().w_full().h_full().fill(s.page_theme().bg).child(
        el().pin(
            Some(left),
            Some(top),
            Some(right),
            Some(bottom.max(cx.keyboard_inset())),
        )
        .child(page),
    )
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;

    fn item(
        id: &str,
        title: &str,
        description: &str,
        keywords: &[&str],
        route: &str,
    ) -> SearchItem {
        SearchItem::new(
            id,
            title,
            "Preferences",
            description,
            keywords,
            route,
            Target::Screen(Screen::Appearance),
        )
    }

    fn ids<'a>(items: &[&'a SearchItem]) -> Vec<&'a str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    #[test]
    fn visible_match_ranking_is_stable_and_internal_ids_cannot_create_hits() {
        let index = SearchIndex::new(vec![
            item(
                "description-first",
                "Alpha",
                "openai-compatible endpoint",
                &[],
                "/alpha",
            ),
            item(
                "description-second",
                "Beta",
                "openai-compatible endpoint",
                &[],
                "/beta",
            ),
            item("keyword", "Bridge", "", &["openai"], "/bridge"),
            item(
                "route",
                "Compat",
                "openai-compatible endpoint",
                &[],
                "/openai-compat",
            ),
            item("title", "OpenAI", "", &[], "/title"),
            item("prov-secret-id", "Kira", "", &[], "/private-route-only"),
        ]);
        assert_eq!(
            ids(&index.search(" OPENAI ")),
            [
                "title",
                "route",
                "keyword",
                "description-first",
                "description-second"
            ]
        );
        assert_eq!(ids(&index.search("openai")), ids(&index.search("OPENAI")));
        assert!(index.search("prov-").is_empty());
        assert!(index.search("private-route-only").is_empty());
        assert_eq!(ids(&index.search("kira")), ["prov-secret-id"]);
    }

    #[test]
    fn search_budgets_dedupe_first_source_and_treat_punctuation_literally() {
        let mut items = vec![
            item("card-first", "Kira", "", &[], "/card/kira/&alt"),
            item("card-copy", "Kira Copy", "", &[], "/card/kira/&alt"),
            item("literal", "[theme].*", "", &[], "/literal"),
            item("other", "theme", "", &[], "/other"),
            item("no-route-a", "No route A", "", &[], ""),
            item("no-route-b", "No route B", "", &[], ""),
            item(
                "account-first",
                "Account First",
                "",
                &[],
                "/account/duplicate",
            ),
            item(
                "account-copy",
                "Account Copy",
                "",
                &[],
                "/account/duplicate",
            ),
        ];
        for i in 0..20 {
            items.push(item(
                &format!("p{i}"),
                &format!("Provider {i}"),
                "",
                &[],
                &format!("/provider/{i}"),
            ));
        }
        let index = SearchIndex::new(items);
        assert_eq!(ids(&index.search("kira")), ["card-first"]);
        assert_eq!(ids(&index.search("account")), ["account-first"]);
        assert_eq!(ids(&index.search("[theme].*")), ["literal"]);
        assert!(index.search(r"\d+").is_empty());
        assert!(index.search("(theme|provider)").is_empty());
        assert_eq!(
            ids(&index.search("")),
            [
                "card-first",
                "literal",
                "other",
                "no-route-a",
                "no-route-b",
                "account-first",
                "p0",
                "p1"
            ]
        );
        assert_eq!(ids(&index.search(" \t ")), ids(&index.search("")));
        assert_eq!(
            ids(&index.search("provider")),
            [
                "p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11"
            ]
        );
        assert!(index.search("zzzz_nonexistent_xyz").is_empty());
    }

    #[test]
    fn about_build_card_renders_trimmed_stamps_and_independent_fallbacks() {
        use anima_core::settings::ThemeSettings;
        use rune::{Env, Runtime};
        fn card(info: &BuildInfo, _: &mut rune::Cx<BuildInfo>) -> El {
            build_card(
                &crate::theme::Theme::new(&ThemeSettings::default(), true),
                info,
            )
        }
        let stamped = BuildInfo::resolve(|key| match key {
            "VERSION" => " 1.2.3 ",
            "BRANCH" => "feature/build-stamp",
            "COMMIT" => "0c0ffee1",
            "BUILT_ON" => "2026-11-26T03:04:05Z",
            _ => "",
        });
        let mut rt = Runtime::new(stamped, card, (900.0, 700.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        for expected in [
            "Version: 1.2.3",
            "Branch: feature/build-stamp",
            "Commit: 0c0ffee1",
            "Built on: 2026-11-26T03:04:05Z",
        ] {
            assert!(tree.contains(expected), "missing build field: {expected}");
        }
        let blank = BuildInfo::resolve(|key| if key == "COMMIT" { " deadbeef " } else { " " });
        let mut rt = Runtime::new(blank, card, (900.0, 700.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        for expected in [
            "Version: unspecified",
            "Branch: unspecified",
            "Commit: deadbeef",
            "Built on: bundled build (no build stamps)",
        ] {
            assert!(tree.contains(expected), "missing fallback: {expected}");
        }
        rt.update(|info, _| *info = BuildInfo::resolve(|_| ""));
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        for expected in [
            "Version: unspecified",
            "Branch: unspecified",
            "Commit: unspecified",
            "Built on: bundled build (no build stamps)",
        ] {
            assert!(
                tree.contains(expected),
                "missing unstamped value: {expected}"
            );
        }
    }
}
