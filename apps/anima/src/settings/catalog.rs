// SPDX-License-Identifier: MIT
//! The hub and search share the destinations they can actually open.

use rune::El;

use super::{Screen, SearchItem, StagePage, State, Target, pick, route_row};

pub(super) const STUDIO: &str = "Stage & profile";

impl StagePage {
    pub(super) const ALL: [Self; 14] = [
        Self::Captions,
        Self::Controls,
        Self::Models,
        Self::Stickers,
        Self::Profile,
        Self::Display,
        Self::Discover,
        Self::Emotions,
        Self::Signals,
        Self::Vision,
        Self::ChatPreferences,
        Self::LocalInference,
        Self::RenderOptions,
        Self::Factorio,
    ];

    pub(super) fn destination(self) -> Destination {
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
                    "shortcut bar",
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
            Self::Display => entry(
                "mdl-display-models",
                "Display Models",
                "Review the models available for your companion on stage.",
                &["model library", "avatar inventory"],
            ),
            Self::Discover => entry(
                "mdl-explore",
                "Discover Avatars",
                "Find an avatar in your local collection.",
                &["explore models", "find an avatar"],
            ),
            Self::Emotions => entry(
                "mdl-emotions",
                "Emotion Calibration",
                "Map your character’s emotions to expressions and motions.",
                &["emotion mapping", "expressions"],
            ),
            Self::Signals => entry(
                "mem-dream-signals",
                "The Dream State",
                "Review memory signals for the active character.",
                &["memory signals", "consolidation", "journaling", "afk"],
            ),
            Self::Vision => entry(
                "vision",
                "Vision",
                "Save an advanced image preference. Chat uses the conversation’s provider.",
                &["temperature", "advanced image preferences"],
            ),
            Self::ChatPreferences => entry(
                "chat-preferences",
                "Chat preferences",
                "Set your send shortcut, suggestion gesture and reply idle timeout.",
                &[
                    "send key",
                    "Ctrl+Enter",
                    "double Enter",
                    "suggestions",
                    "stream idle timeout",
                    "milliseconds",
                ],
            ),
            Self::LocalInference => entry(
                "local-inference",
                "Local inference",
                "Choose a chat account, save GGUF options and manage model downloads for local transcription and vision.",
                &[
                    "Whisper",
                    "Moondream",
                    "local engine",
                    "local LLM",
                    "llama.cpp",
                    "context size",
                    "temperature",
                    "max tokens",
                    "GPU layers",
                    "custom model",
                ],
            ),
            Self::RenderOptions => entry(
                "render-options",
                "Rendering options",
                "Adjust scale and placement for Live2D, Spine and MMD.",
                &[
                    "renderer",
                    "render options",
                    "avatar scale",
                    "model placement",
                ],
            ),
            Self::Factorio => entry(
                "factorio",
                "Factorio",
                "Save the Factorio server address, port and username, then check reachability.",
                &[
                    "factorio",
                    "game server",
                    "multiplayer",
                    "server port",
                    "reachability",
                ],
            ),
        }
    }
}

pub(super) struct Destination {
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
    pub(super) target: Target,
}

impl Destination {
    fn search_item(&self) -> SearchItem {
        // Groups participate in matching. A search for the user's profile must
        // not offer every stage editor just because they share a hub column.
        let category = match self.target {
            Target::General | Target::Screen(Screen::Appearance) => "System Preferences",
            Target::ReduceMotion => "Accessibility",
            Target::StoryPreferences => "Story & Dating Sim",
            Target::ExternalTools => "Developer Tools",
            Target::Stage(StagePage::Signals) => "Memory Systems",
            Target::Stage(StagePage::LocalInference) => "Providers",
            Target::ChatProvider => "Providers (Chat)",
            Target::Voice(crate::voice::Panel::Speech) => "Providers (Speech)",
            Target::Voice(crate::voice::Panel::Listening) => "Providers (Hearing)",
            Target::Stage(StagePage::RenderOptions) => "Models",
            Target::Stage(StagePage::ChatPreferences | StagePage::Factorio)
            | Target::Screen(
                Screen::Providers | Screen::Voice | Screen::Story | Screen::Integrations,
            ) => "Settings for modules",
            Target::Stage(page) if !matches!(page, StagePage::Profile | StagePage::Vision) => {
                "Stage"
            }
            _ => "Settings",
        };
        SearchItem::new(
            self.id,
            self.title,
            category,
            self.description,
            self.keywords,
            self.id,
            self.target.clone(),
        )
    }

    pub(super) fn row(&self, s: &State) -> El {
        let id = self.id;
        let target = self.target.clone();
        route_row(
            &s.theme,
            &format!("settings-route-{id}"),
            self.title,
            self.description,
            super::icon(&s.theme, target.icon_screen()),
            s.settings.selected == Some(id),
            move |s, tx| {
                s.settings.selected = Some(id);
                pick(s, tx, target.clone(), format!("settings-route-{id}"));
            },
        )
    }
}

pub(super) const DESTINATIONS: &[Destination] = &[
    Destination {
        id: "area-card",
        title: "Character Cards",
        description: "Create and edit your companion's persona, identity and outfits.",
        keywords: &[
            "persona",
            "character",
            "character sheet",
            "card",
            "airi card editor",
        ],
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
            "audiollm",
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
        description: "Adjust your palette settings, hue, vibrancy and dark or light theme.",
        keywords: &["theme", "color", "colour", "dark", "light", "hue"],
        target: Target::Screen(Screen::Appearance),
    },
    Destination {
        id: "area-voice",
        title: "Voice & Hearing",
        description: "Choose speech and microphone settings.",
        keywords: &[
            "tts",
            "stt",
            "audio",
            "audio & llm",
            "audiollm",
            "speech",
            "microphone",
            "voice designs",
        ],
        target: Target::Screen(Screen::Voice),
    },
    Destination {
        id: "area-about",
        title: "About Anima",
        description: "Build information, documentation and bundled third-party licenses.",
        keywords: &[
            "version",
            "license",
            "notices",
            "documentation",
            "github",
            "health",
            "diagnostics",
            "check local profile",
        ],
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
            "external tools (mcp)",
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

// These lead to controls inside existing pages, not duplicate hub buttons.
pub(super) const SHORTCUTS: &[Destination] = &[
    Destination {
        id: "external-tools",
        title: "External Tools (MCP)",
        description: "Add or edit a server without starting it.",
        keywords: &["tool servers", "model context protocol"],
        target: Target::ExternalTools,
    },
    Destination {
        id: "provider-chat",
        title: "Chat provider",
        description: "Add an account or choose a model for chat.",
        keywords: &["chat account", "model for chat"],
        target: Target::ChatProvider,
    },
    Destination {
        id: "provider-speech",
        title: "Speech provider",
        description: "Choose the account, model and voice used to read replies aloud.",
        keywords: &["text to speech", "text-to-speech"],
        target: Target::Voice(crate::voice::Panel::Speech),
    },
    Destination {
        id: "provider-hearing",
        title: "Hearing provider",
        description: "Choose the account and model used for dictation.",
        keywords: &["speech to text", "speech-to-text"],
        target: Target::Voice(crate::voice::Panel::Listening),
    },
    Destination {
        id: "sys-general",
        title: "General Preferences",
        description: "Set your preferred language for the interface.",
        keywords: &["system preferences", "language", "locale", "i18n"],
        target: Target::General,
    },
    Destination {
        id: "sys-reduce-motion",
        title: "Reduce motion",
        description: "Turn off animated transitions and keep the palette still.",
        keywords: &["animations", "reduced motion"],
        target: Target::ReduceMotion,
    },
    Destination {
        id: "sys-login",
        title: "Launch at login",
        description: "Manage desktop startup for this profile.",
        keywords: &["autostart", "start at login", "sign in"],
        target: Target::Login,
    },
    Destination {
        id: "story-preferences",
        title: "Story preferences",
        description: "Adjust branching choices, intimacy changes and game mode.",
        keywords: &[
            "dating sim preferences",
            "choice weights",
            "lightning rounds",
        ],
        target: Target::StoryPreferences,
    },
];

pub(super) const CATALOG_LEN: usize = DESTINATIONS.len() + SHORTCUTS.len() + StagePage::ALL.len();

pub(super) fn catalog(s: &State) -> impl Iterator<Item = SearchItem> {
    let show_chat_picker = s.providers.list_active();
    let show_tools = crate::integrations::can_show_mcp(s);
    DESTINATIONS
        .iter()
        .chain(SHORTCUTS)
        // A retained editor takes precedence over a shortcut into the underlying list.
        .filter(move |item| match item.target {
            Target::ChatProvider => show_chat_picker,
            Target::ExternalTools => show_tools,
            _ => true,
        })
        .map(Destination::search_item)
        .chain(
            StagePage::ALL
                .into_iter()
                .map(|page| page.destination().search_item()),
        )
}
