// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::sync::LazyLock;

use anima_core::settings::GeneralSettings;
use anima_runtime::login::{LoginError, LoginState};
use anima_runtime::provider_tools::ProviderCategory;
use regex::Regex;
use rune::{
    BackGestureEvent, Cx, El, LineCap, ScrollSpec, Shape, TextEdit, Tx, canvas, col, el, row, text,
};

use crate::providers::AccountStatus;
use crate::theme::Selected;
use crate::{Screen, State, stage, theme};

pub(crate) mod appearance;
mod catalog;
mod chat_preferences;
pub(crate) mod discover;
mod display;
mod emotions;
mod factorio;
mod health;
mod local_inference;
mod profile;
mod render_options;
mod search;
mod signals;
mod vision;

use appearance::{ThemeEditor, appearance};
use catalog::{DESTINATIONS, SHORTCUTS, catalog};
pub(crate) use chat_preferences::{save_send_key, send_key_hint, send_key_issue, send_key_review};
pub(crate) use search::key;
use search::{SearchIndex, SearchItem, pick};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StagePage {
    Captions,
    Controls,
    Models,
    Stickers,
    Profile,
    Display,
    Discover,
    Emotions,
    Signals,
    Vision,
    ChatPreferences,
    LocalInference,
    RenderOptions,
    Factorio,
}

#[derive(Clone, Copy)]
struct StageRoute {
    page: StagePage,
    origin: Screen,
    reviewing_discovery: bool,
}

#[derive(Clone)]
enum Target {
    Screen(Screen),
    Stage(StagePage),
    General,
    ReduceMotion,
    Login,
    StoryPreferences,
    ExternalTools,
    Voice(crate::voice::Panel),
    ChatProvider,
    Card(String),
    Provider { id: String, instance: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Area {
    Cards,
    Models,
    Memory,
    Modules,
    Providers,
    Sessions,
    Data,
    System,
    Stage,
}

impl Area {
    const ALL: [Self; 9] = [
        Self::Cards,
        Self::Models,
        Self::Memory,
        Self::Modules,
        Self::Providers,
        Self::Sessions,
        Self::Data,
        Self::System,
        Self::Stage,
    ];

    fn entry(self) -> (&'static str, &'static str) {
        match self {
            Self::Cards => ("area-card", "Cards"),
            Self::Models => ("area-models", "Models"),
            Self::Memory => ("area-memory", "Memory"),
            Self::Modules => ("area-modules", "Modules"),
            Self::Providers => ("area-providers", "Providers"),
            Self::Sessions => ("area-sessions", "Sessions"),
            Self::Data => ("area-data", "Data"),
            Self::System => ("area-system", "System"),
            Self::Stage => ("area-stage", "Stage"),
        }
    }
}

fn area_choice(area: Option<Area>) -> (&'static str, &'static str) {
    area.map_or(("hub", "All"), Area::entry)
}

impl Target {
    fn area(&self) -> Area {
        match self {
            Self::Screen(Screen::Cards) | Self::Card(_) | Self::Stage(StagePage::Stickers) => {
                Area::Cards
            }
            Self::Stage(
                StagePage::Models
                | StagePage::Display
                | StagePage::Discover
                | StagePage::Emotions
                | StagePage::RenderOptions,
            ) => Area::Models,
            Self::Screen(Screen::Memory) | Self::Stage(StagePage::Signals) => Area::Memory,
            Self::Screen(Screen::Voice | Screen::Story | Screen::Integrations)
            | Self::Stage(StagePage::ChatPreferences | StagePage::Factorio)
            | Self::ExternalTools
            | Self::Voice(_)
            | Self::StoryPreferences => Area::Modules,
            Self::Screen(Screen::Providers)
            | Self::ChatProvider
            | Self::Stage(StagePage::LocalInference)
            | Self::Provider { .. } => Area::Providers,
            Self::Screen(Screen::Sessions | Screen::Chat) => Area::Sessions,
            Self::Screen(Screen::Data) => Area::Data,
            Self::Screen(
                Screen::Settings | Screen::Appearance | Screen::About | Screen::Onboarding,
            )
            | Self::Stage(StagePage::Vision | StagePage::Profile)
            | Self::General
            | Self::ReduceMotion
            | Self::Login => Area::System,
            Self::Screen(Screen::Stage)
            | Self::Stage(StagePage::Controls | StagePage::Captions) => Area::Stage,
        }
    }

    fn icon_screen(&self) -> Screen {
        match self {
            Self::Screen(screen) => *screen,
            Self::Stage(StagePage::Profile) | Self::Card(_) => Screen::Cards,
            Self::Stage(StagePage::Signals) => Screen::Memory,
            Self::Stage(StagePage::ChatPreferences) => Screen::Chat,
            Self::Stage(StagePage::LocalInference) => Screen::Providers,
            Self::Stage(StagePage::Vision | StagePage::Factorio)
            | Self::General
            | Self::ReduceMotion
            | Self::Login => Screen::Settings,
            Self::Stage(_) => Screen::Stage,
            Self::StoryPreferences => Screen::Story,
            Self::ExternalTools => Screen::Integrations,
            Self::Voice(_) => Screen::Voice,
            Self::ChatProvider | Self::Provider { .. } => Screen::Providers,
        }
    }
}

// The area chooser shows the last selection in context. Resolve it against the
// live catalog, not a second route tree or the search index's dynamic entries.
fn settings_path(
    id: &str,
    scope: Option<Area>,
) -> impl Iterator<Item = (&'static str, &'static str)> {
    let mut area = Area::ALL
        .into_iter()
        .map(Area::entry)
        .find(|entry| entry.0 == id);
    let mut leaf = None;
    if area.is_none() && !id.is_empty() {
        let page =
            |item: &catalog::Destination| (item.target.area().entry(), (item.id, item.title));
        let selection = DESTINATIONS
            .iter()
            .chain(SHORTCUTS)
            .find(|item| item.id == id)
            .map(page)
            .or_else(|| {
                StagePage::ALL
                    .into_iter()
                    .map(StagePage::destination)
                    .find(|item| item.id == id)
                    .as_ref()
                    .map(page)
            });
        if let Some((parent, child)) = selection {
            area = Some(parent);
            leaf = Some(child);
        }
    }
    // Global search can open a page outside the filtered list. Back restores
    // that list, so don't show the search result as a child of another area.
    if let Some(scope) = scope
        && area != Some(scope.entry())
    {
        area = Some(scope.entry());
        leaf = None;
    }
    std::iter::once(("hub", "Settings")).chain(area).chain(leaf)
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
    refreshing: bool,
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
        !self.refreshing && self.editable() && (self.language_changed() || self.motion_changed())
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

fn retry_general(s: &mut State) {
    if s.interactive() && !s.settings.general.refreshing {
        s.settings.general.refreshing = true;
        s.retry_general();
    }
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

enum RuntimeStatus {
    Checking,
    Ready,
    Unavailable,
    Recovering,
}

// Registration belongs to the current desktop, not to the editable General
// snapshot. Loading or saving a profile must never apply a legacy preference.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum LoginPhase {
    #[default]
    Checking,
    Changing,
    Known(LoginState),
    Failed,
}

#[derive(Default)]
struct LoginEditor {
    phase: LoginPhase,
    request: u64,
    change_failed: bool,
}

impl LoginEditor {
    fn focus_key(&self) -> &'static str {
        match self.phase {
            LoginPhase::Known(LoginState::Enabled | LoginState::Disabled) => "general-login",
            LoginPhase::Known(LoginState::Conflict) | LoginPhase::Failed => "general-login-retry",
            _ => "general-login-status",
        }
    }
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
    area: Option<Area>,
    area_open: bool,
    scroll: f32,
    index: SearchIndex,
    provider_categories: Option<HashMap<String, (ProviderCategory, String)>>,
    stage_route: Option<StageRoute>,
    discover: discover::Editor,
    display: display::Editor,
    emotions: emotions::Editor,
    signals: signals::Editor,
    vision: vision::Editor,
    factorio: factorio::Editor,
    chat_preferences: chat_preferences::Editor,
    local_inference: local_inference::Editor,
    render_options: render_options::Editor,
    runtime_check: u64,
    runtime_status: RuntimeStatus,
    health: health::Editor,
    profile_editor: profile::ProfileEditor,
    general: GeneralEditor,
    login: LoginEditor,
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
            area: None,
            area_open: false,
            scroll: 0.0,
            index: SearchIndex::default(),
            provider_categories: None,
            stage_route: None,
            discover: discover::Editor::default(),
            display: display::Editor::default(),
            emotions: emotions::Editor::default(),
            signals: signals::Editor::default(),
            vision: vision::Editor::default(),
            factorio: factorio::Editor::default(),
            chat_preferences: chat_preferences::Editor::default(),
            local_inference: local_inference::Editor::default(),
            render_options: render_options::Editor::default(),
            runtime_check: 0,
            runtime_status: RuntimeStatus::Checking,
            health: health::Editor::default(),
            profile_editor: profile::ProfileEditor::default(),
            general: GeneralEditor::default(),
            login: LoginEditor::default(),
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

    pub(crate) fn editing(&self, page: StagePage) -> bool {
        self.stage_route.is_some_and(|route| route.page == page)
    }

    fn reveal_preferences(&mut self, key: &'static str) {
        self.area_open = false;
        if self.area.is_some_and(|area| area != Area::System) {
            self.area = None;
            self.scroll = 0.0;
        }
        self.selected = Some(match key {
            "general-reduce-motion" => "sys-reduce-motion",
            "general-login" => "sys-login",
            _ => "sys-general",
        });
        self.reveal_general = Some(key);
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn reveal_login(&mut self) {
        self.reveal_preferences("general-login");
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn login_ready(&self, conflict: bool) -> bool {
        let expected = if !cfg!(target_os = "linux") {
            LoginState::Unavailable
        } else if conflict {
            LoginState::Conflict
        } else {
            LoginState::Disabled
        };
        self.login.phase == LoginPhase::Known(expected)
    }

    fn returning_to_tools(&self) -> bool {
        self.return_key
            .as_ref()
            .is_some_and(|(key, _)| key == search::EXTERNAL_TOOLS_RESULT)
    }

    fn close_search(&mut self) {
        self.search_open = false;
        self.reveal_general = None;
        self.search.focused = false;
        self.suppress_focus = false;
    }

    fn dismiss_search(&mut self) {
        self.close_search();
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
    s.settings.stage_route = Some(StageRoute {
        page,
        origin,
        reviewing_discovery: false,
    });
    if s.screen != Screen::Settings {
        discard_tool_return(s);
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
        StagePage::Display => display::open(s),
        StagePage::Discover => discover::open(s),
        StagePage::Emotions => emotions::open(s),
        StagePage::Signals => signals::open(s),
        StagePage::Vision => vision::open(s),
        StagePage::Factorio => factorio::open(s),
        StagePage::ChatPreferences => chat_preferences::open(s),
        StagePage::LocalInference => local_inference::open(s),
        StagePage::RenderOptions => render_options::open(s),
    }
}

// Review is one level within Discover, not a replacement for the route's
// original menu/search anchor. Leave the catalog and its filters intact.
fn review_display(s: &mut State, model: anima_runtime::models::ModelEntry) {
    if !s.interactive() || !s.settings.editing(StagePage::Discover) {
        return;
    }
    if let Some(route) = &mut s.settings.stage_route {
        route.page = StagePage::Display;
        route.reviewing_discovery = true;
    }
    display::review(s, model);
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
        StagePage::Display => display::leave(s),
        StagePage::Discover => discover::leave(s),
        StagePage::Emotions => emotions::leave(s),
        StagePage::Signals => signals::leave(s),
        StagePage::Vision => vision::leave(s),
        StagePage::Factorio => factorio::leave(s),
        StagePage::ChatPreferences => chat_preferences::leave(s),
        StagePage::LocalInference => local_inference::leave(s),
        StagePage::RenderOptions => render_options::leave(s),
    }
    if route.reviewing_discovery {
        discover::leave(s);
    }
}

pub(crate) fn leave(s: &mut State) {
    if s.screen == Screen::About {
        health::leave(s);
        return;
    }
    if s.settings.stage_route.is_some() {
        close_editor(s);
        s.settings.return_key = None;
    }
    s.settings.area_open = false;
    if s.settings.returning_to_tools() {
        s.settings.close_search();
    } else {
        s.settings.dismiss_search();
    }
}

/// Navigating away from Integrations is not Back to the selected search hit.
pub(crate) fn discard_tool_return(s: &mut State) {
    if s.settings.returning_to_tools() {
        s.settings.return_key = None;
        s.settings.dismiss_search();
    }
}

/// Remember which editors had an accepted write when Quit started draining.
#[derive(Clone, Copy, Default)]
pub(crate) struct PreferenceSaves {
    general: bool,
    login: bool,
    appearance: bool,
}

impl PreferenceSaves {
    pub(crate) fn interrupt(&mut self, pending: Self) {
        self.general |= pending.general;
        self.login |= pending.login;
        self.appearance |= pending.appearance;
    }

    // A visit consumes only the interruptions on the page being presented.
    pub(crate) fn presented(&mut self, target: Screen) {
        match target {
            Screen::Settings => {
                self.general = false;
                self.login = false;
            }
            Screen::Appearance => self.appearance = false,
            _ => {}
        }
    }
}

pub(crate) fn preference_saves(s: &State) -> PreferenceSaves {
    PreferenceSaves {
        general: s.settings.general.saving,
        login: s.settings.login.phase == LoginPhase::Changing,
        appearance: s.settings.theme.saving,
    }
}

pub(crate) fn saving_preferences(s: &State) -> bool {
    let pending = preference_saves(s);
    pending.general || pending.appearance
}

/// A validation warning, failed read or older rejection must not redirect Quit.
pub(crate) fn failed_preference(s: &State, interrupted: PreferenceSaves) -> Option<Screen> {
    if (interrupted.general && s.settings.general.error == Some(GeneralError::SaveFailed))
        || (interrupted.login && s.settings.login.change_failed)
    {
        Some(Screen::Settings)
    } else if interrupted.appearance && s.settings.theme.save_failed() {
        Some(Screen::Appearance)
    } else {
        None
    }
}

pub(crate) fn recover_preference(s: &mut State, target: Screen) {
    if target == Screen::Settings {
        s.settings.return_key = None;
        leave(s);
        let key = if s.settings.login.change_failed {
            "general-login"
        } else {
            "general-save"
        };
        s.settings.reveal_preferences(key);
    }
}

pub(crate) fn saving_profile(s: &State) -> bool {
    s.settings.profile_editor.saving()
}

/// An accepted Save can still be waiting for the profile writer after Back.
/// Drain every editor, not just the currently visible one.
pub(crate) fn committing(s: &State) -> bool {
    saving_preferences(s)
        || s.settings.login.phase == LoginPhase::Changing
        || saving_profile(s)
        || display::saving(s)
        || emotions::saving(s)
        || signals::saving(s)
        || vision::saving(s)
        || factorio::saving(s)
        || chat_preferences::saving(s)
        || local_inference::saving(s)
        || render_options::saving(s)
        || stage::caption_settings::committing(s)
        || stage::strip::committing(s)
        || stage::customizer::committing(s)
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    s.settings.editing(StagePage::Signals) && signals::poll(s, tx)
}

pub(crate) fn flush(s: &mut State) {
    if s.settings.editing(StagePage::Signals) {
        signals::flush(s);
    }
}

// Prefer the visible rejected submission: leaving it can itself dismiss it.
// Otherwise surface one unresolved editor at a time, including saves made away.
pub(crate) fn failed_editor(s: &State) -> Option<StagePage> {
    let failed = |page: &StagePage| match page {
        StagePage::Captions => stage::caption_settings::save_failed(s),
        StagePage::Profile => s.settings.profile_failed(),
        StagePage::Display => display::save_failed(s),
        StagePage::Emotions => emotions::save_failed(s),
        StagePage::Signals => signals::save_failed(s),
        StagePage::Vision => vision::save_failed(s),
        StagePage::Factorio => factorio::save_failed(s),
        StagePage::ChatPreferences => chat_preferences::save_failed(s),
        StagePage::LocalInference => local_inference::save_failed(s),
        StagePage::RenderOptions => render_options::save_failed(s),
        _ => false,
    };
    s.settings
        .stage_route
        .map(|route| route.page)
        .filter(failed)
        .or_else(|| StagePage::ALL.into_iter().find(failed))
}

pub(crate) fn recover_editor(s: &mut State, page: StagePage) {
    if s.settings.editing(page) {
        return;
    }
    if s.screen == Screen::Settings {
        s.settings.dismiss_search();
        s.settings.area_open = false;
        s.settings.area = None;
        s.settings.return_key = Some((format!("settings-route-{}", page.destination().id), true));
    }
    open_stage(s, page);
}

/// An inline editor has no shell stack entry. Direct menu entries do, so after
/// dismissing any nested action let the shell pop the original Stage or Chat.
pub(crate) fn back(s: &mut State) -> bool {
    let Some(route) = s.settings.stage_route else {
        return false;
    };
    if route.page == StagePage::Display && display::back(s) {
        return true;
    }
    if route.reviewing_discovery {
        display::leave(s);
        s.settings.stage_route = Some(StageRoute {
            page: StagePage::Discover,
            reviewing_discovery: false,
            ..route
        });
        discover::refresh(s);
        return true;
    }
    match route.page {
        StagePage::Models if stage::customizer::back(s) => return true,
        StagePage::Stickers if stage::stickers::back(s) => return true,
        _ => {}
    }
    if route.origin != Screen::Settings {
        return false;
    }
    close_editor(s);
    refresh_runtime_status(s);
    crate::providers::refresh(s);
    refresh(s);
    true
}

#[cfg(feature = "ui-test")]
pub(crate) fn studio_ready(s: &State, page: StagePage) -> bool {
    if s.screen != Screen::Settings || !s.settings.editing(page) {
        return false;
    }
    match page {
        StagePage::Captions => s.stage.caption_editor.ready(),
        StagePage::Controls => stage::strip::ready(s),
        StagePage::Models => stage::customizer::ready(s),
        StagePage::Stickers => s.stage.stickers.ready("stickers"),
        StagePage::Profile => profile::ready(s),
        StagePage::Display => !display::customizing(s) && display::ready(s),
        StagePage::Discover => discover::ready(s),
        StagePage::Emotions => emotions::ready(s),
        StagePage::Signals => signals::ready(s),
        StagePage::Vision => vision::ready(s),
        StagePage::Factorio => factorio::ready(s),
        StagePage::ChatPreferences => chat_preferences::ready(s),
        StagePage::LocalInference => local_inference::ready(s),
        StagePage::RenderOptions => render_options::ready(s),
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
    entries.extend(catalog(s));
    for provider in providers {
        let instance = provider.instance_id.as_deref().unwrap_or("");
        let title = provider
            .label
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(&provider.id);
        // Public names and roles come from the compiled registry. A saved
        // protocol, endpoint or arbitrary option is not a search term.
        let definition = s
            .settings
            .provider_categories
            .as_ref()
            .and_then(|map| map.get(&provider.id));
        let (category, task) = match definition.map(|(category, _)| *category) {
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
        let registry_name = definition
            .map(|(_, name)| name.as_str())
            .filter(|name| {
                !name.eq_ignore_ascii_case(title) && !name.eq_ignore_ascii_case(&provider.id)
            })
            .unwrap_or_default();
        if !registry_name.is_empty() {
            help.push_str(" · ");
            help.push_str(registry_name);
        }
        if !instance.is_empty() {
            help.push_str(" · ");
            help.push_str(instance);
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
            &[&provider.id, registry_name, &provider.model, instance, task],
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
                handle.provider_definitions().await.map(|rows| {
                    rows.into_iter()
                        .map(|row| (row.id, (row.category, row.label)))
                        .collect()
                })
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
    editor.refreshing = false;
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
    match s.settings.stage_route.map(|route| route.page) {
        Some(StagePage::Profile) => profile::refresh(s),
        Some(StagePage::Display) => display::refresh(s),
        Some(StagePage::Discover) => discover::refresh(s),
        Some(StagePage::Emotions) => emotions::refresh(s),
        Some(StagePage::Signals) => signals::refresh(s),
        Some(StagePage::Vision) => vision::refresh(s),
        Some(StagePage::Factorio) => factorio::refresh(s),
        _ => refresh(s),
    }
}

// These editors read their own sections. A failed card/session snapshot must
// not swallow an independent preference change in the same event batch.
pub(crate) fn refresh_editor(s: &mut State) {
    if !s.interactive() {
        return;
    }
    match s.settings.stage_route.map(|route| route.page) {
        Some(StagePage::ChatPreferences) => chat_preferences::refresh(s),
        Some(StagePage::LocalInference) => local_inference::refresh(s),
        Some(StagePage::RenderOptions) => render_options::refresh(s),
        _ => {}
    }
}

pub(crate) fn activate(s: &mut State, target: Screen) {
    if target != Screen::Settings {
        s.settings.search.focused = false;
        s.settings.search_open = false;
    }
    if target == Screen::Settings {
        if s.settings.returning_to_tools() {
            s.settings.search_open = true;
        }
        refresh_runtime_status(s);
        refresh(s);
    } else if target == Screen::About {
        s.settings.about = AboutPage::Overview;
    }
}

fn handles_back(s: &State) -> bool {
    match s.screen {
        // Returning from a result can restore the closed field's focus. Back
        // must not dismiss a second, invisible layer before leaving the hub.
        Screen::Settings => {
            s.settings.stage_route.is_none()
                && (s.settings.search_open || s.settings.area_open || s.settings.area.is_some())
        }
        Screen::About => !matches!(s.settings.about, AboutPage::Overview),
        Screen::Appearance => true,
        _ => false,
    }
}

fn go_back(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Settings && handles_back(s) {
        if s.settings.area_open {
            close_areas(s, tx);
            return;
        }
        if !s.settings.search_open {
            if tx.text_focused() {
                tx.blur();
            } else {
                choose_area(s, tx, None);
            }
            return;
        }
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
    route_icon(t, path)
}

fn route_icon(t: &theme::Theme, path: &str) -> El {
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
    icon: El,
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
            if focused
                && s.screen == Screen::Settings
                && s.settings.stage_route.is_none()
                && !s.settings.search_open
            {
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
        .child(icon)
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

fn request_login(s: &mut State, change: Option<bool>) {
    if !s.interactive() || s.screen != Screen::Settings || s.settings.stage_route.is_some() {
        return;
    }
    let login = &mut s.settings.login;
    if login.phase == LoginPhase::Changing {
        return;
    }
    login.phase = match change {
        None => LoginPhase::Checking,
        Some(enable) => {
            let current = if enable {
                LoginState::Disabled
            } else {
                LoginState::Enabled
            };
            if login.phase != LoginPhase::Known(current) {
                return;
            }
            login.change_failed = false;
            LoginPhase::Changing
        }
    };
    login.request = login.request.wrapping_add(1);
    let request = login.request;
    s.task_with_tx(
        move |handle| async move {
            if let Some(enabled) = change {
                match handle.set_login_enabled(enabled).await {
                    Ok(state) => return (Ok(state), false),
                    // A failed write doesn't tell us whether the entry changed.
                    Err(_) => return (handle.login_state().await, true),
                }
            }
            (handle.login_state().await, false)
        },
        move |s, (result, failed), tx| {
            let login = &mut s.settings.login;
            if login.request != request {
                return;
            }
            login.phase = match result {
                Ok(state) => LoginPhase::Known(state),
                Err(LoginError::Unavailable) => LoginPhase::Known(LoginState::Unavailable),
                Err(LoginError::Conflict) => LoginPhase::Known(LoginState::Conflict),
                Err(LoginError::Failed | LoginError::Runtime(_)) => LoginPhase::Failed,
            };
            if change.is_some() {
                login.change_failed = failed;
            }
            let key = login.focus_key();
            let visible = s.interactive()
                && s.screen == Screen::Settings
                && s.settings.stage_route.is_none()
                && !s.settings.search_open
                && !s.settings.area_open
                && matches!(s.settings.area, None | Some(Area::System));
            if failed && !visible && s.interactive() {
                s.notice =
                    Some("Could not change launch at login. Check Settings to retry.".into());
            }
            if visible
                && tx.focused() == Some("general-login-status")
                && key != "general-login-status"
            {
                tx.scroll_center_in_instant("settings-scroll", key);
                tx.focus_when_shown_in("general-login-card", key, true);
            }
        },
    );
}

fn login_preferences(s: &State) -> El {
    let t = &s.theme;
    let login = &s.settings.login;
    let message = match login.phase {
        LoginPhase::Checking => "Checking launch at login…",
        LoginPhase::Changing => "Updating launch at login…",
        LoginPhase::Known(LoginState::Enabled) => {
            "Registered for this profile. Your desktop may block or delay startup."
        }
        LoginPhase::Known(LoginState::Disabled) => "Not registered for this profile.",
        LoginPhase::Known(LoginState::Unavailable) => {
            "Launch at login is unavailable for this app or profile."
        }
        LoginPhase::Known(LoginState::Conflict) => {
            "Another or modified login entry is in the way. Check your desktop settings, then retry."
        }
        LoginPhase::Failed => {
            "Could not check launch at login. Check your desktop settings, then retry."
        }
    };
    let mut card = col()
        .key("general-login-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.surface)
        .child(theme::title(t, "Launch at login"));
    if login.change_failed {
        card = card.child(
            theme::hint(t, "Could not confirm your change. Review the current registration before trying again.")
                .key("general-login-change-error")
                .role("alert")
                .color(t.danger)
                .wrap_anywhere(),
        );
    }
    let key = login.focus_key();
    let retry = key == "general-login-retry";
    card = card.child(
        theme::hint(t, message)
            .key("general-login-status")
            .role(if retry { "alert" } else { "status" })
            .label(message)
            .color(if retry { t.danger } else { t.muted })
            .wrap_anywhere()
            .focusable(key == "general-login-status")
            .focus_border(t.accent),
    );
    let action = if retry {
        theme::button(t, key, "Retry check", |s| {
            s.settings.login.change_failed = false;
            request_login(s, None);
        })
    } else if key == "general-login" {
        let enabled = login.phase == LoginPhase::Known(LoginState::Enabled);
        card = card.child(theme::hint(
            t,
            "Changes apply immediately, without saving general preferences.",
        ));
        theme::button(
            t,
            key,
            if enabled {
                "Launch at login · On"
            } else {
                "Launch at login · Off"
            },
            move |s| request_login(s, Some(!enabled)),
        )
        .role("switch")
        .checked(enabled)
        .label("Launch at login")
    } else {
        return card;
    };
    // A held press on an old entry must not act on a replacement registration.
    card.child(
        col()
            .key(format!("login-request-{}", login.request))
            .w_full()
            .child(action.disabled(!s.interactive())),
    )
}

fn general_preferences(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.general;
    let enabled = s.interactive() && editor.editable();
    let mut body = col()
        .key("general-preferences")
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
            .child(
                theme::button(
                    t,
                    "general-retry",
                    "Retry general preferences",
                    retry_general,
                )
                .disabled(!s.interactive() || editor.refreshing),
            );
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
            } else if editor.refreshing {
                "Refreshing…"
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
    col()
        .key("settings-general")
        .w_full()
        .gap(12.0)
        // Search replaces the scroll view. Resolve the action on remount, not
        // against the old results or an unrelated input on a different page.
        .on_mount(|s: &mut State, tx| {
            if s.notice.as_deref() == Some(GENERAL_SAVE_FAILED_AWAY) {
                s.notice = None;
                s.settings.reveal_general.get_or_insert("general-save");
            }
            if let Some(target) = s.settings.reveal_general.take() {
                let key = if target == "general-login" {
                    s.settings.login.focus_key()
                } else if s.settings.general.unavailable {
                    "general-retry"
                } else {
                    target
                };
                tx.scroll_center_in_instant("settings-scroll", key);
                tx.focus_when_shown_in("settings-general", key, true);
            }
        })
        .child(body)
        .child(login_preferences(s))
}

// Check local storage once per visit, not on every catalog or chat invalidation.
pub(crate) fn refresh_runtime_status(s: &mut State) {
    if s.settings.stage_route.is_some() || !s.interactive() {
        return;
    }
    request_login(s, None);
    s.settings.runtime_check = s.settings.runtime_check.wrapping_add(1);
    let request = s.settings.runtime_check;
    // A superseded probe must not forget the last completed failure. A failed
    // health check alone doesn't mean the General row is unreadable.
    let recovering = matches!(
        s.settings.runtime_status,
        RuntimeStatus::Unavailable | RuntimeStatus::Recovering
    );
    s.settings.runtime_status = if recovering {
        RuntimeStatus::Recovering
    } else {
        RuntimeStatus::Checking
    };
    s.task(
        |handle| async move { handle.profile_health().await.is_ok() },
        move |s, readable| {
            if !s.interactive()
                || s.screen != Screen::Settings
                || s.settings.stage_route.is_some()
                || s.settings.runtime_check != request
            {
                return;
            }
            s.settings.runtime_status = if readable {
                RuntimeStatus::Ready
            } else {
                RuntimeStatus::Unavailable
            };
            if readable && recovering {
                retry_general(s);
            }
        },
    );
}

fn status_summary(s: &State, wide: bool) -> El {
    let runtime = match s.settings.runtime_status {
        RuntimeStatus::Checking | RuntimeStatus::Recovering => "Runtime: checking…",
        RuntimeStatus::Unavailable => "Runtime: unavailable",
        RuntimeStatus::Ready => concat!("Runtime: Anima ", env!("CARGO_PKG_VERSION")),
    };
    let count;
    let providers = match s.providers.account_status {
        AccountStatus::Loading => "Providers: checking…",
        AccountStatus::Unavailable => "Providers: unavailable",
        AccountStatus::Ready { enabled, .. } => {
            count = format!("Providers: {enabled} enabled");
            &count
        }
    };
    let status = |key: &'static str, label: &str| {
        theme::hint(&s.theme, label)
            .key(key)
            .role("status")
            .label(label)
            .wrap_anywhere()
    };
    if wide { row() } else { col() }
        .w_full()
        .gap(if wide { 16.0 } else { 4.0 })
        .child(status("settings-runtime-status", runtime))
        .child(status("settings-provider-status", providers))
}

fn attention_needed(s: &State, screen: Screen) -> bool {
    s.ready()
        && match screen {
            Screen::Cards => s.cards.is_empty(),
            Screen::Providers => match s.providers.account_status {
                AccountStatus::Loading => crate::providers::accounts(s).is_empty(),
                AccountStatus::Unavailable => false,
                AccountStatus::Ready { total, .. } => total == 0,
            },
            _ => false,
        }
}

fn close_areas(s: &mut State, tx: &mut Tx) {
    s.settings.area_open = false;
    tx.scroll_to_instant("settings-scroll", 0.0, s.settings.scroll);
    tx.focus("settings-areas", tx.by_keys());
}

fn choose_area(s: &mut State, tx: &mut Tx, area: Option<Area>) {
    if s.settings.area != area {
        s.settings.area = area;
        s.settings.selected = None;
        s.settings.scroll = 0.0;
    }
    close_areas(s, tx);
}

fn area_button(s: &State) -> El {
    let label = s.settings.area.map_or("Areas", |area| area.entry().1);
    theme::tx_button(&s.theme, "settings-areas", label, |s, tx| {
        if s.settings.area_open {
            close_areas(s, tx);
        } else {
            s.settings.area_open = true;
            let (id, _) = area_choice(s.settings.area);
            let key = format!("settings-filter-{id}");
            tx.scroll_into_view(key.clone());
            tx.focus(key, tx.by_keys());
        }
    })
    .px(8.0)
    .description("Browse settings by area")
    .on_focus_change(|s: &mut State, focused, _| {
        if focused {
            s.settings.last_focus = "settings-areas".into();
        }
    })
}

fn areas(s: &State) -> El {
    let id = s.settings.selected.unwrap_or_default();
    let mut path = String::new();
    for (_, label) in settings_path(id, s.settings.area) {
        if !path.is_empty() {
            path.push_str(" / ");
        }
        path.push_str(label);
    }
    let mut content = col()
        .w_full()
        .gap(8.0)
        .child(theme::hint(&s.theme, &path).key("settings-area-path"));
    for choice in std::iter::once(None).chain(Area::ALL.map(Some)) {
        let (id, label) = area_choice(choice);
        content = content.child(
            theme::tx_button(
                &s.theme,
                &format!("settings-filter-{id}"),
                label,
                move |s, tx| {
                    choose_area(s, tx, choice);
                },
            )
            .w_full()
            .selected(choice == s.settings.area),
        );
    }
    content
}

fn area_rows(s: &State, area: Area) -> El {
    let mut rows = col().w_full().gap(12.0);
    if area == Area::System {
        rows = rows.child(general_preferences(s));
    }
    for item in DESTINATIONS
        .iter()
        .filter(|item| item.target.area() == area)
    {
        rows = rows.child(item.row(s));
    }
    for item in StagePage::ALL
        .into_iter()
        .map(StagePage::destination)
        .filter(|item| item.target.area() == area)
    {
        rows = rows.child(item.row(s));
    }
    rows
}

fn hub(s: &State, wide: bool) -> El {
    let t = &s.theme;
    let mut title = header(s, "Settings");
    if !s.settings.search_open {
        title = title.child(area_button(s));
    }
    let mut tools_visible = false;
    let content = if s.settings.search_open {
        let results = s.settings.index.search(&s.settings.search.text);
        tools_visible = s.settings.returning_to_tools()
            && results
                .iter()
                .any(|item| matches!(item.target, Target::ExternalTools));
        search::results(s, results)
    } else if s.settings.area_open {
        areas(s)
    } else if let Some(area) = s.settings.area {
        area_rows(s, area)
    } else {
        let mut content = col().w_full().gap(16.0).child(status_summary(s, wide));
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
                        icon(t, screen),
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
        let mut tools = col()
            .w_full()
            .gap(12.0)
            .child(theme::title(t, "Companion tools"));
        for page in StagePage::ALL {
            let entry = page.destination().row(s);
            match page {
                StagePage::Captions
                | StagePage::Controls
                | StagePage::Models
                | StagePage::Stickers
                | StagePage::Profile => studio = studio.child(entry),
                StagePage::Display
                | StagePage::Discover
                | StagePage::Emotions
                | StagePage::Signals
                | StagePage::Vision
                | StagePage::Factorio
                | StagePage::ChatPreferences
                | StagePage::LocalInference
                | StagePage::RenderOptions => tools = tools.child(entry),
            }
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
        content = content.child(
            columns()
                .child(column(studio.child(tools)))
                .child(column(places)),
        );
        if !wide {
            content = content.child(general_preferences(s));
        }
        content
    };
    col()
        .key("settings-page")
        // Restore once on the actual hub mount, never via a queued update that
        // could later steal focus from a different editor on the same Screen.
        .on_mount(move |s: &mut State, tx| {
            if let Some((key, by_keys)) = s.settings.return_key.take() {
                if key == search::EXTERNAL_TOOLS_RESULT {
                    // Re-ranking or a blocked editor can remove the hit. Never
                    // fall back to the input and summon the phone keyboard.
                    let target = if tools_visible {
                        search::EXTERNAL_TOOLS_RESULT
                    } else {
                        "settings-back"
                    };
                    tx.scroll_into_view(target);
                    tx.return_focus(target, by_keys);
                    return;
                }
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
        .child(title)
        // The search stays outside the scroll viewport on both phone and desktop.
        .child(search::search_row(s))
        .child(
            col()
                .key(if s.settings.search_open {
                    "settings-results-scroll"
                } else if s.settings.area_open {
                    "settings-areas-scroll"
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
                    if !s.settings.search_open && !s.settings.area_open {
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
    health::leave(s);
    s.settings.about = AboutPage::Notices;
}

#[cfg(feature = "ui-test")]
pub(crate) fn check_health(s: &mut State) {
    health::check(s);
}

#[cfg(feature = "ui-test")]
pub(crate) fn health_ready(s: &State) -> bool {
    s.screen == Screen::About && matches!(s.settings.about, AboutPage::Overview) && health::ready(s)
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
        icon(t, Screen::About),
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
                    route_row(
                        t,
                        key,
                        label,
                        url,
                        icon(t, Screen::About),
                        false,
                        move |s, tx| {
                            if tx
                                .open_url_then(url, |s: &mut State, result, _| {
                                    if result.is_err() {
                                        s.notice = Some(
                                            "The link could not be opened. Please try again."
                                                .into(),
                                        );
                                    }
                                })
                                .is_err()
                            {
                                s.notice =
                                    Some("The link could not be opened. Please try again.".into());
                            }
                        },
                    )
                    .role("link"),
                );
            }
            body = body.child(route_row(
                t,
                "about-notices",
                "Third-party notices",
                "Bundled license texts and distribution notices",
                icon(t, Screen::About),
                false,
                |s, tx| {
                    open_notices(s);
                    tx.scroll_to_instant("about-scroll", 0.0, 0.0);
                    tx.focus("settings-back", true);
                },
            ));
            ("About", body.child(health::view(s)))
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
    let customizing = route.page == StagePage::Display && display::customizing(s);
    let title = if customizing {
        StagePage::Models.destination().title
    } else {
        item.title
    };
    let body = match route.page {
        StagePage::Captions => stage::caption_settings::view(s),
        StagePage::Controls => stage::strip::view(s),
        StagePage::Models => stage::customizer::view(s),
        StagePage::Stickers => stage::stickers::view(s),
        StagePage::Profile => profile::view(s),
        StagePage::Display => display::view(s),
        StagePage::Discover => discover::view(s),
        StagePage::Emotions => emotions::view(s),
        StagePage::Signals => signals::view(s),
        StagePage::Vision => vision::view(s),
        StagePage::Factorio => factorio::view(s),
        StagePage::ChatPreferences => chat_preferences::view(s),
        StagePage::LocalInference => local_inference::view(s),
        StagePage::RenderOptions => render_options::view(s),
    };
    col()
        .key(if customizing {
            "settings-page-display-customizer".to_owned()
        } else {
            format!("settings-page-{}", item.id)
        })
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
        .child(header(s, title))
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

    fn path_ids(id: &str) -> Vec<&'static str> {
        settings_path(id, None).map(|(id, _)| id).collect()
    }

    #[test]
    fn area_chooser_resolves_inline_and_nested_pages_and_drops_stale_selections() {
        assert_eq!(
            path_ids("sys-general"),
            ["hub", "area-system", "sys-general"]
        );
        assert_eq!(
            path_ids("mem-dream-signals"),
            ["hub", "area-memory", "mem-dream-signals"]
        );
        assert_eq!(path_ids("area-memory"), ["hub", "area-memory"]);
        for id in ["hub", "does-not-exist", "", "nope", "no-such-node"] {
            assert_eq!(path_ids(id), ["hub"]);
        }
    }

    #[test]
    fn ordered_areas_filter_real_modules_and_exclude_retired_destinations() {
        let size = (450., 900.);
        let mut ui = crate::test_app("settings", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        ui.frame(0.);
        ui.click("settings-areas");
        ui.frame(0.);
        let elements = ui.elements();
        let choices: Vec<_> = elements
            .iter()
            .filter_map(|e| e.key.as_deref()?.strip_prefix("settings-filter-"))
            .collect();
        assert_eq!(
            choices,
            [
                "hub",
                "area-card",
                "area-models",
                "area-memory",
                "area-modules",
                "area-providers",
                "area-sessions",
                "area-data",
                "area-system",
                "area-stage",
            ]
        );
        assert_eq!(path_ids("missing"), ["hub"]);
        assert_eq!(
            path_ids("sys-general"),
            ["hub", "area-system", "sys-general"]
        );
        ui.click("settings-filter-area-modules");
        ui.frame(0.);
        for key in [
            "settings-route-area-voice",
            "settings-route-area-story",
            "settings-route-area-integrations",
        ] {
            assert!(ui.find(key).is_some(), "missing module {key}");
        }
        assert!(ui.find("settings-route-area-memory").is_none());
        assert!(!ui.accessibility_json().to_string().contains("Artistry"));
    }

    #[test]
    fn model_review_has_a_complete_area_path_and_no_unknown_leaf() {
        assert_eq!(path_ids("area-card"), ["hub", "area-card"]);
        assert_eq!(
            path_ids("mdl-display-models"),
            ["hub", "area-models", "mdl-display-models"]
        );
        assert_eq!(path_ids("does-not-exist-xyz"), ["hub"]);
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
