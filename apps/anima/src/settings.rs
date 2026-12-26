// SPDX-License-Identifier: MIT

use std::collections::{HashMap, HashSet};

use anima_core::settings::{GeneralSettings, ThemeSettings};
use anima_runtime::RuntimeHandle;
use anima_runtime::provider_tools::ProviderCategory;
use rune::{
    BackGestureEvent, Cx, El, Key, KeyEvent, LineCap, ScrollSpec, Shape, TextEdit, Tx, canvas, col,
    el, row, text, text_input,
};
use rune_kit::Slider;

use crate::theme::Selected;
use crate::{Screen, State, stage, theme};

mod profile;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StagePage {
    Captions,
    Controls,
    Models,
    Stickers,
    Profile,
}

impl StagePage {
    const ALL: [Self; 5] = [
        Self::Captions,
        Self::Controls,
        Self::Models,
        Self::Stickers,
        Self::Profile,
    ];

    fn destination(self) -> Destination {
        let entry = |id, title, description, keywords: &'static [&'static str]| Destination {
            id,
            title,
            description,
            keywords,
            target: Target::Stage(self),
        };
        match self {
            Self::Captions => entry(
                "stage-captions",
                "Captions",
                "Choose where replies appear and adjust their size and opacity.",
                &["subtitles", "closed captions", "docking", "font size"],
            ),
            Self::Controls => entry(
                "stage-controls",
                "Stage controls",
                "Choose buttons, move the dock or start with it collapsed.",
                &[
                    "floating controls",
                    "control strip",
                    "toolbar",
                    "docked edge",
                ],
            ),
            Self::Models => entry(
                "stage-models",
                "Model customizer",
                "Customize expressions, motions, outfit slots and effects for a catalog model.",
                &[
                    "model customiser",
                    "companion avatars",
                    "cue labels",
                    "vfx",
                    "aura",
                ],
            ),
            Self::Stickers => entry(
                "stage-stickers",
                "Stickers",
                "Add images to your collection and place them on stage.",
                &["sticker library", "decorations"],
            ),
            Self::Profile => entry(
                "user-profile",
                "Your profile",
                "Set your name and what you want your companion to know about you.",
                &["user profile", "prompt", "voice profile"],
            ),
        }
    }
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
            Self::General => Screen::Settings,
            Self::StoryPreferences => Screen::Story,
            Self::Provider { .. } => Screen::Providers,
        }
    }
}

struct SearchItem {
    id: String,
    title: String,
    category: String,
    description: String,
    route: String,
    target: Target,
    title_folded: String,
    category_folded: String,
    description_folded: String,
    id_folded: String,
    route_folded: String,
    keywords: Vec<String>,
}

impl SearchItem {
    fn new(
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
            target,
            title_folded: title.to_lowercase(),
            category_folded: category.to_lowercase(),
            description_folded: description.to_lowercase(),
            id_folded: id.to_lowercase(),
            route_folded: route.to_lowercase(),
            keywords: keywords.iter().map(|value| value.to_lowercase()).collect(),
        }
    }

    fn tier(&self, query: &str) -> Option<u8> {
        let title = self.title_folded.contains(query);
        let keyword = self.keywords.iter().any(|keyword| keyword.contains(query));
        if !(title
            || keyword
            || self.category_folded.contains(query)
            || self.description_folded.contains(query))
        {
            return None;
        }
        Some(if title {
            0
        } else if self.id_folded.contains(query) || self.route_folded.contains(query) {
            1
        } else if keyword {
            2
        } else {
            3
        })
    }
}

struct SearchIndex {
    items: Vec<SearchItem>,
}

impl SearchIndex {
    fn new(items: Vec<SearchItem>) -> Self {
        let mut seen = HashSet::with_capacity(items.len());
        Self {
            items: items
                .into_iter()
                .filter(|item| {
                    seen.insert(if item.route.is_empty() {
                        item.id.clone()
                    } else {
                        item.route.clone()
                    })
                })
                .collect(),
        }
    }

    fn search(&self, query: &str) -> Vec<&SearchItem> {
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

struct Destination {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
    target: Target,
}

impl Destination {
    fn search_item(&self) -> SearchItem {
        SearchItem::new(
            self.id,
            self.title,
            "Settings",
            self.description,
            self.keywords,
            self.id,
            self.target.clone(),
        )
    }

    fn row(&self, s: &State) -> El {
        let id = self.id;
        let target = self.target.clone();
        route_row(
            &s.theme,
            &format!("settings-route-{id}"),
            self.title,
            self.description,
            target.icon_screen(),
            s.settings.selected == Some(id),
            move |s, tx| {
                s.settings.selected = Some(id);
                pick(s, tx, target.clone(), format!("settings-route-{id}"));
            },
        )
    }
}

const DESTINATIONS: &[Destination] = &[
    Destination {
        id: "area-card",
        title: "Character Cards",
        description: "Create and edit your companion's persona, identity and outfits.",
        keywords: &["persona", "character", "card", "airi card editor"],
        target: Target::Screen(Screen::Cards),
    },
    Destination {
        id: "area-stage",
        title: "Companion Stage",
        description: "Return to your avatar and use the floating controls on the stage.",
        keywords: &["avatar", "model", "stage"],
        target: Target::Screen(Screen::Stage),
    },
    Destination {
        id: "area-memory",
        title: "Memory Systems",
        description: "Review character-scoped summaries, journals and echo chips.",
        keywords: &[
            "stmm",
            "ltmm",
            "echo chips",
            "dream",
            "retrieval",
            "journal",
        ],
        target: Target::Screen(Screen::Memory),
    },
    Destination {
        id: "area-providers",
        title: "Inference Providers",
        description: "Set up language models and manage your provider accounts.",
        keywords: &[
            "api key",
            "model setup",
            "llm",
            "audio & llm",
            "consciousness",
        ],
        target: Target::Screen(Screen::Providers),
    },
    Destination {
        id: "area-sessions",
        title: "Sessions",
        description: "Browse and manage your conversations and transcripts.",
        keywords: &["conversation", "transcript", "history"],
        target: Target::Screen(Screen::Sessions),
    },
    Destination {
        id: "area-data",
        title: "Data Management",
        description: "Inspect, back up and restore your local data.",
        keywords: &[
            "storage",
            "export data",
            "import",
            "vault",
            "backup",
            "restore",
        ],
        target: Target::Screen(Screen::Data),
    },
    Destination {
        id: "area-appearance",
        title: "Appearance",
        description: "System preferences for your palette, hue, vibrancy and dark or light theme.",
        keywords: &["theme", "color", "colour", "dark", "light", "hue"],
        target: Target::Screen(Screen::Appearance),
    },
    Destination {
        id: "area-voice",
        title: "Voice & Hearing",
        description: "Choose speech, microphone and live conversation settings.",
        keywords: &[
            "tts",
            "stt",
            "audio",
            "audio & llm",
            "speech",
            "microphone",
            "voice designs",
            "live",
        ],
        target: Target::Screen(Screen::Voice),
    },
    Destination {
        id: "area-about",
        title: "About Anima",
        description: "Build information, documentation and bundled third-party licenses.",
        keywords: &["version", "license", "notices", "documentation", "github"],
        target: Target::Screen(Screen::About),
    },
    Destination {
        id: "area-chat",
        title: "Conversation",
        description: "Return to your current conversation and its draft.",
        keywords: &["chat", "composer", "message"],
        target: Target::Screen(Screen::Chat),
    },
    Destination {
        id: "area-setup",
        title: "Setup",
        description: "Review your companion setup and onboarding choices.",
        keywords: &["onboarding", "starter"],
        target: Target::Screen(Screen::Onboarding),
    },
    Destination {
        id: "area-story",
        title: "Story & Dating Sim",
        description: "Explore character-scoped storylines, choices and relationships.",
        keywords: &["dating sim", "romance", "intimacy", "narrative", "mood"],
        target: Target::Screen(Screen::Story),
    },
    Destination {
        id: "area-integrations",
        title: "Integrations & Permissions",
        description: "Manage configured tools, agents, connectors and their permissions.",
        keywords: &[
            "mcp",
            "acp",
            "discord",
            "tool",
            "agent",
            "permissions",
            "modules",
            "companion connectors",
        ],
        target: Target::Screen(Screen::Integrations),
    },
];

fn catalog() -> impl Iterator<Item = SearchItem> {
    DESTINATIONS
        .iter()
        .map(Destination::search_item)
        .chain([
            SearchItem::new(
                "sys-general",
                "General Preferences",
                "Settings",
                "Set your preferred language and reduce motion.",
                &[
                    "system preferences",
                    "language",
                    "locale",
                    "i18n",
                    "accessibility",
                    "transitions",
                    "animations",
                ],
                "sys-general",
                Target::General,
            ),
            SearchItem::new(
                "story-preferences",
                "Story preferences",
                "Story & Dating Sim",
                "Adjust branching choices, intimacy changes and game mode.",
                &[
                    "dating sim preferences",
                    "choice weights",
                    "lightning rounds",
                ],
                "story-preferences",
                Target::StoryPreferences,
            ),
        ])
        .chain(
            StagePage::ALL
                .into_iter()
                .map(|page| page.destination().search_item()),
        )
}

#[derive(Default)]
struct GeneralEditor {
    baseline: Option<GeneralSettings>,
    language: TextEdit,
    reduced_motion: bool,
    saving: bool,
    saved: bool,
    error: Option<&'static str>,
}

impl GeneralEditor {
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

    fn loaded(&mut self, general: GeneralSettings) {
        if self.saving || self.baseline.as_ref() == Some(&general) {
            return;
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
    }
}

fn valid_locale(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let mut parts = value.split('-');
    let language = parts.next().unwrap_or_default();
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

fn save_general(s: &mut State) {
    let editor = &mut s.settings.general;
    if editor.saving || !(editor.language_changed() || editor.motion_changed()) {
        return;
    }
    let language = editor.language.text.trim();
    if !valid_locale(language) {
        editor.error = Some(
            "Use a language code such as en or zh-Hant, or leave it blank for the system default.",
        );
        return;
    }
    let language = editor.language_changed().then(|| language.to_owned());
    let reduced_motion = editor.motion_changed().then_some(editor.reduced_motion);
    editor.saving = true;
    editor.edited();
    s.task(
        move |handle| async move {
            handle.update::<GeneralSettings>(move |general| {
                if let Some(language) = language {
                    general.language = language;
                }
                if let Some(reduced_motion) = reduced_motion {
                    general.disable_transitions = reduced_motion;
                }
            }).await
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
                Err(_) => editor.error = Some("Could not save general preferences. Your edits are still here. Try saving again."),
            }
        },
    );
}

#[derive(Default)]
struct ThemeEditor {
    baseline: Option<ThemeSettings>,
    draft: ThemeSettings,
    saving: bool,
    saved: bool,
    error: Option<&'static str>,
    touched: u8,
}

const HUE: u8 = 1;
const DYNAMIC: u8 = 2;
const CHROMA: u8 = 4;
const DARK: u8 = 8;

impl ThemeEditor {
    fn dirty(&self) -> bool {
        self.touched != 0
    }
    fn editable(&self) -> bool {
        self.baseline.is_some() && !self.saving
    }

    fn loaded(&mut self, settings: ThemeSettings) {
        if self.saving || self.baseline.as_ref() == Some(&settings) {
            return;
        }
        let edits = self.patch();
        self.draft = settings.clone();
        self.baseline = Some(settings);
        self.saved = false;
        if let Some(edits) = edits {
            edits.apply(&mut self.draft);
        } else {
            self.error = None;
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut ThemeSettings)) {
        if !self.editable() {
            return;
        }
        let before = self.draft.clone();
        change(&mut self.draft);
        if self.draft != before {
            if self.draft.hue != before.hue {
                self.touched |= HUE;
            }
            if self.draft.hue_dynamic != before.hue_dynamic {
                self.touched |= DYNAMIC;
            }
            if self.draft.chroma_multiplier != before.chroma_multiplier {
                self.touched |= CHROMA;
            }
            if self.draft.dark != before.dark {
                self.touched |= DARK;
            }
            self.saved = false;
            self.error = None;
        }
    }

    fn swatch(&mut self, hue: f64) {
        if !self.editable() {
            return;
        }
        self.change(|theme| {
            theme.hue = hue;
            theme.hue_dynamic = false;
        });
        self.touched |= HUE | DYNAMIC;
        self.saved = false;
    }

    fn reset_palette(&mut self) {
        if !self.editable() {
            return;
        }
        let defaults = ThemeSettings::default();
        self.change(|theme| {
            theme.hue = defaults.hue;
            theme.hue_dynamic = defaults.hue_dynamic;
            theme.chroma_multiplier = defaults.chroma_multiplier;
        });
        self.touched |= HUE | DYNAMIC | CHROMA;
        self.saved = false;
    }

    fn patch(&self) -> Option<ThemePatch> {
        self.baseline.as_ref()?;
        self.dirty().then(|| ThemePatch {
            hue: (self.touched & HUE != 0).then_some(self.draft.hue),
            dynamic: (self.touched & DYNAMIC != 0).then_some(self.draft.hue_dynamic),
            chroma: (self.touched & CHROMA != 0).then_some(self.draft.chroma_multiplier),
            dark: (self.touched & DARK != 0).then_some(self.draft.dark),
        })
    }

    fn committed(&mut self, value: ThemeSettings) {
        self.draft = value.clone();
        self.baseline = Some(value);
        self.saving = false;
        self.saved = true;
        self.touched = 0;
        self.error = None;
    }
}

struct ThemePatch {
    hue: Option<f64>,
    dynamic: Option<bool>,
    chroma: Option<f64>,
    dark: Option<bool>,
}

impl ThemePatch {
    fn apply(self, theme: &mut ThemeSettings) {
        if let Some(value) = self.hue {
            theme.hue = value;
        }
        if let Some(value) = self.dynamic {
            theme.hue_dynamic = value;
        }
        if let Some(value) = self.chroma {
            theme.chroma_multiplier = value;
        }
        if let Some(value) = self.dark {
            theme.dark = value;
        }
    }
}

async fn persist_theme(
    handle: RuntimeHandle,
    patch: ThemePatch,
) -> Result<ThemeSettings, anima_runtime::settings::SettingsError> {
    handle
        .update::<ThemeSettings>(move |theme| patch.apply(theme))
        .await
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
    reveal_language: bool,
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
            reveal_language: false,
            suppress_focus: false,
            last_focus: "settings-back".into(),
            focus_return: "settings-back".into(),
            return_key: None,
            selected: None,
            scroll: 0.0,
            index: SearchIndex { items: Vec::new() },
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
        self.reveal_language = false;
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

/// An accepted Save can still be waiting for the profile writer after Back.
/// Drain every editor, not just the currently visible one.
pub(crate) fn committing(s: &State) -> bool {
    s.settings.general.saving
        || s.settings.theme.saving
        || s.settings.profile_editor.saving()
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
    let mut entries = Vec::with_capacity(
        s.cards.len() + DESTINATIONS.len() + 2 + StagePage::ALL.len() + providers.len(),
    );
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

/// Reuse the shell's authoritative read rather than racing it with a second theme load.
pub(crate) fn apply_snapshot(s: &mut State, general: GeneralSettings) {
    s.settings.general.loaded(general);
    s.settings.theme.loaded(s.theme_settings.clone());
    if s.settings.editing_profile() {
        profile::refresh(s);
    }
    if s.screen == Screen::Appearance && s.settings.theme.dirty() {
        apply_preview(s);
    }
    refresh(s);
}

pub(crate) fn activate(s: &mut State, target: Screen) {
    if target != Screen::Settings {
        s.settings.search.focused = false;
        s.settings.search_open = false;
    }
    if target != Screen::Appearance {
        s.theme = theme::Theme::new(&s.theme_settings, s.theme.reduced_motion);
    }
    if target == Screen::Settings {
        refresh(s);
    } else if target == Screen::Appearance {
        apply_preview(s);
    } else if target == Screen::About {
        s.settings.about = AboutPage::Overview;
    }
}

fn apply_preview(s: &mut State) {
    let value = if s.screen == Screen::Appearance && s.settings.theme.baseline.is_some() {
        &s.settings.theme.draft
    } else {
        &s.theme_settings
    };
    s.theme = theme::Theme::new(value, s.theme.reduced_motion);
}

fn edit_theme(s: &mut State, change: impl FnOnce(&mut ThemeSettings)) {
    s.settings.theme.change(change);
    apply_preview(s);
}

fn save_theme(s: &mut State) {
    if !s.ready() || !s.settings.theme.editable() {
        return;
    }
    let Some(patch) = s.settings.theme.patch() else {
        return;
    };
    s.settings.theme.saving = true;
    s.settings.theme.saved = false;
    s.settings.theme.error = None;
    s.task(
        move |handle| persist_theme(handle, patch),
        |s, result| {
            s.settings.theme.saving = false;
            match result {
                Ok(saved) => {
                    s.theme_settings = saved.clone();
                    s.settings.theme.committed(saved);
                    apply_preview(s);
                }
                Err(_) => {
                    s.settings.theme.error = Some(
                        "Appearance could not be saved. Your changes are still here; please retry.",
                    )
                }
            }
        },
    );
}

fn pick(s: &mut State, tx: &mut Tx, target: Target, key: String) {
    // Returning to a text input on a phone also summons the software keyboard.
    let key = if key == "settings-search" && s.mobile {
        "settings-back".into()
    } else {
        key
    };
    s.settings.return_key = match target {
        // Stage and Chat clear the shell stack; reopening Settings there is
        // a new visit, not a return from the selected search result.
        Target::Screen(Screen::Stage | Screen::Chat) | Target::General => None,
        _ => Some((key, tx.by_keys())),
    };
    s.settings.dismiss_search();
    match target {
        Target::Screen(Screen::Story) => {
            s.navigate(Screen::Story);
            crate::story::open_scene(s);
        }
        Target::StoryPreferences => {
            s.navigate(Screen::Story);
            crate::story::open_preferences(s);
        }
        Target::Screen(screen) => s.navigate(screen),
        Target::Stage(page) => open_stage(s, page),
        Target::General => s.settings.reveal_language = true,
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
    if !s.settings.search_open {
        return;
    }
    let target = s
        .settings
        .index
        .search(&s.settings.search.text)
        .first()
        .map(|item| item.target.clone());
    if let Some(target) = target {
        pick(s, tx, target, "settings-search".into());
    }
}

fn handles_back(s: &State) -> bool {
    match s.screen {
        Screen::Settings => {
            s.settings.stage_route.is_none()
                && (s.settings.search_open || s.settings.search.focused)
        }
        Screen::About => !matches!(s.settings.about, AboutPage::Overview),
        Screen::Appearance => true,
        _ => false,
    }
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(event.key, Key::Escape | Key::BrowserBack) && handles_back(s) {
        go_back(s, tx);
        return true;
    }
    if s.screen == Screen::Settings
        && s.settings.stage_route.is_none()
        && (event.is_command('k') || event.is_command('f'))
        && !tx.key_repeat()
        && !s.settings.search.is_composing()
        && (!tx.text_focused() || tx.focused() == Some("settings-search"))
    {
        if !s.settings.search_open {
            s.settings.focus_return.clone_from(&s.settings.last_focus);
            s.settings.search_open = true;
        }
        let query = &mut s.settings.search;
        query.set_selection(0, query.text.len());
        tx.focus("settings-search", true);
        return true;
    }
    false
}

fn go_back(s: &mut State, tx: &mut Tx) {
    if s.screen == Screen::Settings && handles_back(s) {
        s.settings.dismiss_search();
        tx.scroll_to_instant("settings-scroll", 0.0, s.settings.scroll);
        tx.focus(s.settings.focus_return.clone(), tx.by_keys());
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
    s.theme = theme::Theme::new(&s.theme_settings, s.theme.reduced_motion);
    s.back();
}

fn header(s: &State, title: &str) -> El {
    row()
        .w_full()
        .min_h(44.0)
        .center_y()
        .gap(16.0)
        .child(
            theme::tx_button(&s.theme, "settings-back", "Back", go_back)
                .tab_index(i32::from(s.settings.search_open))
                .on_focus_change(|s: &mut State, focused, _| {
                    if focused && s.screen == Screen::Settings && s.settings.stage_route.is_none() {
                        s.settings.last_focus = "settings-back".into();
                    }
                }),
        )
        .child(
            theme::title(&s.theme, title)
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
    let enabled = s.ready() && editor.baseline.is_some() && !editor.saving;
    let mut body = col()
        .key("general-preferences")
        // Search results replace the scroll view containing the language field.
        // Resolve both targets on the returning view, not the results tree.
        .on_mount(|s: &mut State, tx| {
            if std::mem::take(&mut s.settings.reveal_language) {
                tx.scroll_center_in_instant("settings-scroll", "general-language");
                tx.focus("general-language", true);
            }
        })
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.surface)
        .child(theme::title(t, "General Preferences"))
        .child(theme::hint(t, "Leave the language code blank to follow your system. This build displays English even when you request another language."))
        .child(theme::field_changed(
            t,
            "general-language",
            "Language code",
            &editor.language,
            |s| &mut s.settings.general.language,
            |s, _| s.settings.general.edited(),
        ).disabled(!enabled))
        .child(theme::button(
            t,
            "general-reduce-motion",
            if editor.reduced_motion { "Reduce motion · On" } else { "Reduce motion · Off" },
            |s| {
                let editor = &mut s.settings.general;
                editor.reduced_motion = !editor.reduced_motion;
                editor.edited();
            },
        ).role("switch").checked(editor.reduced_motion).disabled(!enabled))
        .child(theme::hint(t, "Turn off animated transitions and keep dynamic hue still."));
    if let Some(error) = editor.error {
        body = body.child(
            theme::hint(t, error)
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
    body.child(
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
        .disabled(!enabled || !(editor.language_changed() || editor.motion_changed())),
    )
}

fn hub(s: &State, wide: bool) -> El {
    let t = &s.theme;
    let search = text_input(&s.settings.search, t.kit.ty.ui)
        .key("settings-search")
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
        .on_press(|s: &mut State| s.settings.search_open = true)
        .on_focus_change(|s: &mut State, focused, _| {
            if focused {
                if s.settings.suppress_focus {
                    s.settings.suppress_focus = false;
                } else if !s.settings.search_open {
                    s.settings.focus_return.clone_from(&s.settings.last_focus);
                    s.settings.search_open = true;
                }
            }
        })
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            if matches!(event.key, Key::Enter)
                && !event.mods.shift
                && !tx.key_repeat()
                && tx.focused() == Some("settings-search")
                && s.settings.search_open
            {
                first_result(s, tx);
                true
            } else {
                key(s, event, tx)
            }
        });
    let mut search_row = row().w_full().center_y().gap(8.0).child(search);
    if !s.settings.search.text.is_empty() {
        search_row = search_row.child(
            theme::tx_button(t, "settings-search-clear", "Clear search", |s, tx| {
                s.settings.search.replace_text("");
                s.settings.search_open = true;
                tx.scroll_to_instant("settings-results-scroll", 0.0, 0.0);
                tx.focus("settings-search", false);
            })
            .tab_always(true),
        );
    }
    let mut content = col().w_full().gap(16.0);
    if s.settings.search_open {
        content = content.child(theme::title(
            t,
            if s.settings.search.text.trim().is_empty() {
                "Suggestions"
            } else {
                "Search results"
            },
        ));
        let results = s.settings.index.search(&s.settings.search.text);
        if results.is_empty() {
            content = content.child(
                theme::hint(t, "No results")
                    .key("settings-search-empty")
                    .role("status"),
            );
        }
        for item in results {
            let target = item.target.clone();
            let screen = target.icon_screen();
            let help = format!("{} · {}", item.category, item.description);
            content = content.child(
                route_row(
                    t,
                    &format!("settings-search-result-{}", item.id),
                    &item.title,
                    &help,
                    screen,
                    false,
                    move |s, tx| pick(s, tx, target.clone(), "settings-search".into()),
                )
                .tab_index(1)
                .tab_always(true),
            );
        }
    } else {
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
        let needs_provider = crate::providers::accounts(s).is_empty();
        if s.ready() && (s.cards.is_empty() || needs_provider) {
            let mut attention = columns();
            for (needed, key, title, help, screen) in [
                (
                    s.cards.is_empty(),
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
            .child(theme::title(t, "Stage & profile"));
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
    }
    col()
        .key("settings-page")
        // Restore once on the actual hub mount, never via a queued update that
        // could later steal focus from a different editor on the same Screen.
        .on_mount(|s: &mut State, tx| {
            if let Some((key, by_keys)) = s.settings.return_key.take() {
                s.settings.suppress_focus = key == "settings-search";
                tx.scroll_to_instant("settings-scroll", 0.0, s.settings.scroll);
                tx.return_focus(key, by_keys);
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
        .child(search_row)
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

struct Swatch {
    group: &'static str,
    key: &'static str,
    label: &'static str,
    hue: f64,
}

const SWATCHES: &[Swatch] = &[
    Swatch {
        group: "warm",
        key: "crimson",
        label: "Warm",
        hue: 17.58,
    },
    Swatch {
        group: "warm",
        key: "coral",
        label: "Coral",
        hue: 16.44,
    },
    Swatch {
        group: "warm",
        key: "tangerine",
        label: "Tangerine",
        hue: 41.12,
    },
    Swatch {
        group: "warm",
        key: "marigold",
        label: "Marigold",
        hue: 70.08,
    },
    Swatch {
        group: "warm",
        key: "amber",
        label: "Amber",
        hue: 86.05,
    },
    Swatch {
        group: "warm",
        key: "lemon",
        label: "Lemon",
        hue: 130.85,
    },
    Swatch {
        group: "flora",
        key: "lime",
        label: "Lime",
        hue: 131.68,
    },
    Swatch {
        group: "flora",
        key: "emerald",
        label: "Flora",
        hue: 149.21,
    },
    Swatch {
        group: "flora",
        key: "mint",
        label: "Mint",
        hue: 162.48,
    },
    Swatch {
        group: "flora",
        key: "jade",
        label: "Jade",
        hue: 163.23,
    },
    Swatch {
        group: "flora",
        key: "viridian",
        label: "Viridian",
        hue: 184.70,
    },
    Swatch {
        group: "flora",
        key: "teal",
        label: "Teal",
        hue: 221.72,
    },
    Swatch {
        group: "ocean",
        key: "turquoise",
        label: "Turquoise",
        hue: 215.22,
    },
    Swatch {
        group: "ocean",
        key: "cyan",
        label: "Signature Cyan",
        hue: 220.44,
    },
    Swatch {
        group: "ocean",
        key: "cerulean",
        label: "Ocean",
        hue: 262.88,
    },
    Swatch {
        group: "ocean",
        key: "cobalt",
        label: "Cobalt",
        hue: 259.81,
    },
    Swatch {
        group: "ocean",
        key: "sapphire",
        label: "Sapphire",
        hue: 276.97,
    },
    Swatch {
        group: "ocean",
        key: "denim",
        label: "Denim",
        hue: 277.12,
    },
    Swatch {
        group: "bloom",
        key: "indigo",
        label: "Bloom",
        hue: 293.01,
    },
    Swatch {
        group: "bloom",
        key: "amethyst",
        label: "Amethyst",
        hue: 302.32,
    },
    Swatch {
        group: "bloom",
        key: "violet",
        label: "Violet",
        hue: 303.90,
    },
    Swatch {
        group: "bloom",
        key: "fuchsia",
        label: "Fuchsia",
        hue: 322.90,
    },
    Swatch {
        group: "bloom",
        key: "magenta",
        label: "Magenta",
        hue: 0.58,
    },
    Swatch {
        group: "bloom",
        key: "rose",
        label: "Rose",
        hue: 2.17,
    },
];

fn appearance(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.theme;
    let enabled = s.ready() && editor.editable();
    let value = &editor.draft;
    let mut body = col().w_full().gap(16.0)
        .child(theme::hint(t, "Make this space feel like yours. Changes are previewed here and saved only when you choose Save theme."))
        .child(theme::button(t, "appearance-dark", if value.dark { "Dark mode · On" } else { "Dark mode · Off" }, |s| edit_theme(s, |theme| theme.dark = !theme.dark)).role("switch").checked(value.dark).disabled(!enabled))
        .child(theme::button(t, "appearance-dynamic", if value.hue_dynamic { "Dynamic hue · On" } else { "Dynamic hue · Off" }, |s| edit_theme(s, |theme| theme.hue_dynamic = !theme.hue_dynamic)).role("switch").checked(value.hue_dynamic).disabled(!enabled))
        .child(Slider::new("appearance-hue", value.hue as f32).label(format!("Hue: {:.2}°", value.hue)).range(0.0..=360.0).step(0.1).fill().disabled(!enabled || value.hue_dynamic)
            .on_change(|s: &mut State, value, _| edit_theme(s, |theme| theme.hue = f64::from(value))).build(&t.kit))
        .child(Slider::new("appearance-chroma", value.chroma_multiplier as f32).label(format!("Vibrancy: {:.2}", value.chroma_multiplier)).range(0.0..=2.0).step(0.05).fill().disabled(!enabled)
            .on_change(|s: &mut State, value, _| edit_theme(s, |theme| theme.chroma_multiplier = f64::from(value))).build(&t.kit));
    for (group, title, start) in [
        ("warm", "Warm & Fire", 0),
        ("flora", "Earth & Flora", 6),
        ("ocean", "Ocean & Sky", 12),
        ("bloom", "Royal & Bloom", 18),
    ] {
        let mut section = col()
            .key(format!("theme-group-{group}"))
            .w_full()
            .gap(8.0)
            .child(theme::title(t, title));
        for chunk in SWATCHES[start..start + 6].chunks(3) {
            let mut line = row().w_full().gap(8.0);
            for swatch in chunk {
                let hue = swatch.hue;
                let selected = !value.hue_dynamic && (value.hue - hue).abs() < 0.001;
                line = line.child(
                    theme::button(
                        t,
                        &format!("theme-swatch-{}-{}", swatch.group, swatch.key),
                        swatch.label,
                        move |s| {
                            s.settings.theme.swatch(hue);
                            apply_preview(s);
                        },
                    )
                    .grow(1.0)
                    .min_w(0.0)
                    .selected(selected)
                    .disabled(!enabled)
                    .border(
                        if selected { 2.0 } else { 1.0 },
                        if selected { t.accent } else { t.border },
                    )
                    .child(
                        el().size(12.0, 12.0)
                            .radius(6.0)
                            .fill(rune::oklch(0.7, 0.14, hue as f32))
                            .a11y_hidden(),
                    )
                    .child(if selected {
                        canvas(Shape::new().view_box(16.0, 16.0).stroke_svg(
                            "M3 8l3 3 7-7",
                            1.8,
                            LineCap::Round,
                            t.text,
                        ))
                        .size(16.0, 16.0)
                        .a11y_hidden()
                    } else {
                        el().size(16.0, 16.0).a11y_hidden()
                    }),
                );
            }
            section = section.child(line);
        }
        body = body.child(section);
    }
    body = body.child(
        theme::button(t, "appearance-reset", "Reset to defaults", |s| {
            s.settings.theme.reset_palette();
            apply_preview(s);
        })
        .disabled(!enabled),
    );
    if let Some(error) = editor.error {
        body = body.child(theme::hint(t, error).role("alert").color(t.danger));
    }
    if editor.saved {
        body = body.child(
            theme::hint(t, "Theme saved.")
                .key("appearance-saved")
                .role("status"),
        );
    }
    col()
        .key("appearance-page")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header(s, "Appearance"))
        .child(
            col()
                .key("appearance-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(
            theme::primary(
                t,
                "appearance-save",
                if editor.saving {
                    "Saving…"
                } else {
                    "Save theme"
                },
                save_theme,
            )
            .disabled(!enabled || !editor.dirty()),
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
        Screen::Appearance => appearance(s),
        Screen::About => about(s),
        _ => match s.settings.stage_route {
            Some(route) => stage_pane(s, route),
            None => hub(s, cx.window_size().0 - left - right >= 768.0),
        },
    };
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
    el().w_full().h_full().fill(s.theme.bg).child(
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
    fn theme_draft_survives_refresh_and_only_new_edits_clear_saved_feedback() {
        let mut editor = ThemeEditor::default();
        assert!(!editor.editable());
        let original = ThemeSettings {
            hue: 12.5,
            hue_dynamic: true,
            chroma_multiplier: 1.5,
            dark: false,
        };
        editor.loaded(original.clone());
        assert!(editor.editable());
        editor.swatch(17.58);
        assert_eq!(editor.draft.hue, 17.58);
        assert!(!editor.draft.hue_dynamic);
        assert!(!editor.draft.dark);
        let external = ThemeSettings {
            hue: 302.32,
            ..original.clone()
        };
        editor.loaded(external);
        assert_eq!(
            editor.draft.hue, 17.58,
            "refresh cannot discard an unsaved choice"
        );
        editor.reset_palette();
        assert_eq!(editor.draft.hue, 220.44);
        assert_eq!(editor.draft.chroma_multiplier, 1.0);
        assert!(!editor.draft.hue_dynamic);
        assert!(!editor.draft.dark, "reset must retain brightness");
        let saved = editor.draft.clone();
        editor.committed(saved.clone());
        assert!(editor.saved);
        editor.loaded(saved);
        assert!(editor.saved, "an invalidation is not an edit");
        editor.change(|theme| theme.dark = true);
        assert!(!editor.saved);
        assert!(editor.draft.dark);
    }

    #[tokio::test]
    async fn theme_edits_persist_exact_swatches_without_overwriting_concurrent_siblings() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = anima_runtime::Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        handle
            .update::<ThemeSettings>(|theme| {
                theme.hue = 12.5;
                theme.hue_dynamic = true;
                theme.chroma_multiplier = 1.5;
                theme.dark = false;
            })
            .await
            .unwrap();
        let expected = [
            17.58, 16.44, 41.12, 70.08, 86.05, 130.85, 131.68, 149.21, 162.48, 163.23, 184.70,
            221.72, 215.22, 220.44, 262.88, 259.81, 276.97, 277.12, 293.01, 302.32, 303.90, 322.90,
            0.58, 2.17,
        ];
        for (index, hue) in expected.into_iter().enumerate() {
            let swatch = &SWATCHES[index];
            let mut editor = ThemeEditor::default();
            editor.loaded(handle.settings::<ThemeSettings>().await.unwrap());
            editor.swatch(swatch.hue);
            let patch = editor.patch().unwrap();
            let saved = persist_theme(handle.clone(), patch).await.unwrap();
            assert_eq!(saved.hue, hue);
            assert!(!saved.hue_dynamic);
            assert!(!saved.dark);
            assert_eq!(saved.chroma_multiplier, 1.5);
        }
        let mut editor = ThemeEditor::default();
        editor.loaded(handle.settings::<ThemeSettings>().await.unwrap());
        editor.swatch(293.01);
        handle
            .update::<ThemeSettings>(|theme| {
                theme.chroma_multiplier = 0.75;
                theme.hue_dynamic = true;
            })
            .await
            .unwrap();
        let saved = persist_theme(handle.clone(), editor.patch().unwrap())
            .await
            .unwrap();
        assert_eq!(saved.hue, 293.01);
        assert!(
            !saved.hue_dynamic,
            "an explicit swatch must stay manual even if dynamic mode changed after loading"
        );
        assert_eq!(
            saved.chroma_multiplier, 0.75,
            "save patches touched fields against the latest stored section"
        );
        editor.committed(saved);
        editor.reset_palette();
        let saved = persist_theme(handle.clone(), editor.patch().unwrap())
            .await
            .unwrap();
        assert_eq!(saved.hue, 220.44);
        assert_eq!(saved.chroma_multiplier, 1.0);
        assert!(!saved.dark);
        runtime.shutdown().await.unwrap();
        let reopened = anima_runtime::Runtime::open(paths).unwrap();
        assert_eq!(
            reopened.handle().settings::<ThemeSettings>().await.unwrap(),
            saved
        );
        reopened.shutdown().await.unwrap();
    }

    #[test]
    fn about_build_card_renders_trimmed_stamps_and_independent_fallbacks() {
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
