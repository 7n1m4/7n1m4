// SPDX-License-Identifier: MIT
//! The individual setup pages. Navigation and durable actions belong to the wizard.

use super::*;

#[path = "guidance.rs"]
mod guidance;

fn page(s: &State, title: &str) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(16.0)
        .child(theme::title(&s.theme, title))
}

// Keep the button's name short. Related text can wrap independently on a phone.
fn guided(s: &State, key: &str, control: El, help: &str) -> El {
    col()
        .key(format!("{key}-guide"))
        .role("group")
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(control.description(help))
        .child(theme::hint(&s.theme, help))
}

const PRESETS: [(&str, &str, &str, &str); 6] = [
    (
        "quiet",
        "Quiet Observer",
        "Minimalist",
        "Text and memory, without a body or voice.",
    ),
    (
        "casual",
        "Casual Companion",
        "Voice & vision",
        "Dictation, spoken replies and shared photos.",
    ),
    (
        "muse",
        "Creative Muse",
        "Visual focus",
        "Photos, expressive reactions and spoken replies.",
    ),
    (
        "copilot",
        "Executive Copilot",
        "Productivity",
        "Dictation, speech and tool preferences.",
    ),
    (
        "roommate",
        "Ambient Roommate",
        "Proactive presence",
        "Spoken replies, check-in preferences and quiet hours.",
    ),
    (
        "swiss-army",
        "Swiss Army",
        "Most steps",
        "All setup modules except screen awareness.",
    ),
];

fn experience(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "How would you like to spend time together?")
        .child(theme::hint(t, "Choose a preset to reset the module switches and continue. To keep your own mix, adjust the switches below and choose Continue."));
    for (id, label, tag, help) in PRESETS {
        let key = format!("setup-archetype-{id}");
        let pick = theme::button(t, &key, label, move |s| choose_archetype(s, id))
            .role("radio")
            .checked(s.setup.draft["experienceArchetype"] == id);
        body = body.child(guided(s, &key, pick, help).child(theme::hint(t, tag)));
    }
    let enabled = STEPS
        .iter()
        .filter_map(|step| step.4)
        .filter(|module| s.setup.enabled(module))
        .count();
    let unit = if enabled == 1 { "module" } else { "modules" };
    body = body
        .child(theme::hint(t, &format!("{enabled} {unit} included · {} guided steps available (of {})", s.setup.visible().count(), STEPS.len())))
        .child(theme::hint(t, "These switches choose setup pages, not permissions. Voice preferences can still be saved for skipped pages. Turning Speech off disables automatic playback."));
    for (_, _, label, help, module) in STEPS {
        let Some(module) = module else { continue };
        let key = format!("setup-module-{module}");
        let on = s.setup.enabled(module);
        let switch = theme::button(
            t,
            &key,
            &format!("{label}: {}", if on { "On" } else { "Off" }),
            move |s| {
                if !s.setup.busy() && s.interactive() {
                    let on = s.setup.enabled(module);
                    s.setup.set_module(module, !on);
                }
            },
        )
        .role("switch")
        .checked(on);
        body = body.child(guided(s, &key, switch, help));
    }
    body
}

const STARTERS: [(&str, &str, &str); 3] = [
    ("default", "Live2D", "Playful, curious and warm."),
    ("aria", "VRM", "Analytical, witty and thoughtful."),
    ("lupin", "VRM", "Quiet, loyal and grounding."),
];

fn vessel(s: &State) -> El {
    let t = &s.theme;
    let selection = if s.setup.uses_starter_vessel() {
        "Using the starter model. It follows your choice of companion."
    } else if s.setup.fields[4].text.trim().is_empty() {
        "No body selected. You can still chat."
    } else {
        "Launch checks this ID against the model catalog. Do not enter a file path."
    };
    let mut body = page(s, "A physical vessel")
        .child(theme::hint(t, "A body and a personality are separate choices. Models are not downloaded during setup. Live2D needs your own Cubism Core."))
        .child(theme::hint(t, "Pick a fixed model below or enter a catalog ID. These choices stay fixed when you change personality. A catalog entry does not mean the model is installed."));
    let mut models = row().w_full().flex_wrap().gap(8.0);
    for (id, format, _) in STARTERS {
        let model = anima_runtime::onboarding::starter_vessel(id);
        let selected = s.setup.fields[4].text.trim() == model;
        let label = format!("{} · {format}", companion_name(id));
        models = models.child(radio(
            s,
            &format!("setup-model-{id}"),
            &label,
            selected,
            move |setup| {
                setup.set_text(4, model);
                setup.error = None;
            },
        ));
        if selected {
            body = body.child(
                theme::hint(t, &format!("Selected model: {label}")).key("setup-selected-model"),
            );
        }
    }
    body.child(models)
        .child(field(s, 4, "setup-vessel", "Display model catalog ID"))
        .child(theme::hint(t, selection))
        .child(theme::button(
            t,
            "setup-starter-vessel",
            "Use starter model",
            |s| {
                if !s.setup.busy() && s.interactive() {
                    s.setup.starter_vessel();
                }
            },
        ))
        .child(theme::button(
            t,
            "setup-no-vessel",
            "Continue without a body",
            |s| {
                if !s.setup.busy() && s.interactive() {
                    s.setup.no_vessel();
                    next(s);
                }
            },
        ))
        .child(theme::hint(
            t,
            "To use a local file, open More → Choose a model file on the stage after setup.",
        ))
}

fn persona(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Meet your companion")
        .child(theme::hint(t, "Pick a starter for their personality and opening greetings. You can give them a different name."));
    for (id, _, help) in STARTERS {
        let label = companion_name(id);
        let key = format!("setup-companion-{id}");
        body = body.child(guided(
            s,
            &key,
            choice(s, &key, label, "personaCardId", id),
            help,
        ));
    }
    let starter = companion_name(s.setup.draft["personaCardId"].as_str().unwrap_or_default());
    body.child(field(s, 3, "setup-companion-name", "Your companion's name"))
        .child(theme::hint(t, &format!("Leave the name blank to use {starter}.")))
        .child(greeting(s))
        .child(guided(s, "setup-persona-import", theme::button(t, "setup-persona-import", "Import a character card", |s| perform(s, Action::Leave(Screen::Cards))), "Open the library to import a PNG or JSON card. Importing a card does not replace this starter."))
}

fn thinking(s: &State) -> El {
    let mut body = page(s, "Find a comfortable pace")
        .child(theme::hint(&s.theme, "These are preferences for your companion, not a guarantee of how fast a provider will answer."));
    for (id, label, help) in [
        ("snappy", "Snappy", "Quick exchanges with little pause."),
        (
            "balanced",
            "Balanced",
            "A conversational rhythm with room to think.",
        ),
        ("deep", "Deep", "A slower pace for complex questions."),
    ] {
        let key = format!("setup-pacing-{id}");
        body = body.child(guided(
            s,
            &key,
            choice(s, &key, label, "pacingPreset", id),
            help,
        ));
    }
    let t = &s.theme;
    body = body.child(guided(s, "setup-ttft", theme::field(t, "setup-ttft", "First token delay (ms)", &s.setup.ttft, |s| &mut s.setup.ttft), "Optional. If you know how long your provider takes to start a reply, enter whole milliseconds. Anima does not run a speed test or save this number."));
    let delay = s.setup.ttft.text.trim();
    if let Ok(ms) = delay.parse::<i64>() {
        let preset = anima_runtime::onboarding::pacing_preset_for_ttft(ms);
        body = body.child(theme::button(
            t,
            "setup-ttft-apply",
            &format!("Apply {preset} pace"),
            move |s| {
                if !s.setup.busy() && s.interactive() {
                    s.setup.set("pacingPreset", json!(preset));
                }
            },
        ));
    } else if !delay.is_empty() {
        body = body.child(
            theme::hint(
                t,
                "Enter whole milliseconds, for example 1200, or choose a pace above.",
            )
            .role("alert"),
        );
    }
    body.child(guided(s, "setup-asides", toggle(s, "setup-asides", "Thinking asides", "subconsciousAsides"), "Save a preference for short remarks during pauses. This version does not play them while you wait."))
}

fn emotions(s: &State) -> El {
    let t = &s.theme;
    let mut examples = row().w_full().flex_wrap().gap(8.0);
    for (key, label) in [
        ("happy", "Happy"),
        ("blush", "Flustered"),
        ("thinking", "Contemplating"),
        ("surprised", "Surprised"),
        ("wink", "Playful Wink"),
    ] {
        examples = examples.child(
            theme::hint(t, label)
                .key(format!("setup-expression-{key}"))
                .padding(8.0)
                .radius(8.0)
                .fill(t.subtle),
        );
    }
    page(s, "A little expression")
        .child(theme::hint(t, "Anima reads expression cues in a reply and directs them to the matching character. An emotion is never a separate message."))
        .child(theme::hint(t, "An ACT marker in a reply can name an expression. Anima reads the emotion name in lowercase. An ACTOR marker identifies the character for the cues that follow."))
        .child(col().key("setup-expression-examples").role("group").w_full().gap(8.0)
            .child(theme::title(t, "Expression examples"))
            .child(theme::hint(t, "These examples are not a live preview. The expressions and motion you see depend on the selected model and what it can play."))
            .child(examples))
}

fn radio(
    s: &State,
    key: &str,
    label: &str,
    selected: bool,
    choose: impl Fn(&mut Setup) + 'static,
) -> El {
    let press = move |s: &mut State| {
        if !s.setup.busy() && s.interactive() && !s.setup_completed {
            choose(&mut s.setup);
        }
    };
    let button = if selected {
        theme::primary(&s.theme, key, label, press)
    } else {
        theme::button(&s.theme, key, label, press)
    };
    button.role("radio").checked(selected)
}

fn intervals(s: &State, key: &str, title: &str, field: &'static str, values: &[u64]) -> El {
    let mut choices = row().w_full().flex_wrap().gap(8.0);
    for &value in values {
        let selected = s.setup.draft[field].as_f64() == Some(value as f64);
        let key = format!("{key}-{value}");
        choices = choices.child(radio(s, &key, &value.to_string(), selected, move |setup| {
            setup.set(field, json!(value));
        }));
    }
    col()
        .key(key)
        .role("radiogroup")
        .label(title)
        .w_full()
        .gap(8.0)
        .child(theme::hint(&s.theme, title))
        .child(choices)
}

fn memory(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Keep the thread")
        .child(theme::hint(t, "These choices are saved on the companion card. Chat can still use recent summaries. Review or delete entries in Memory."))
        .child(guided(s, "setup-memory-recent", toggle(s, "setup-memory-recent", "Recent summaries", "memoryShortTermEnabled"), "Choose how many days of conversation summaries to request for recent context. This does not erase older entries."));
    if s.setup.draft["memoryShortTermEnabled"] == true {
        body = body.child(intervals(
            s,
            "setup-memory-days",
            "Context window (days)",
            "memoryShortTermWindowSize",
            &[1, 3, 7, 30],
        ));
        if let Some(days) = s.setup.draft["memoryShortTermWindowSize"]
            .as_f64()
            .filter(|days| *days > 0.0)
        {
            let unit = if days == 1.0 { "day" } else { "days" };
            body = body.child(theme::hint(t, &format!("Preferred context: {days} {unit} of daily summaries. This is not a deletion schedule.")));
        }
    }
    body.child(guided(s, "setup-memory-journal", toggle(s, "setup-memory-journal", "Long-term journal", "memoryLongTermJournalEnabled"), "Use entries from your local journal for context. You can add or delete entries, not rewrite them."))
        .child(guided(s, "setup-memory-lifetime", toggle(s, "setup-memory-lifetime", "Lifetime memory", "memoryLifetimeEnabled"), "Save a preference for relationship milestones beyond the recent summaries."))
        .child(guided(s, "setup-memory-dream", toggle(s, "setup-memory-dream", "Memory reflection", "memoryDreamStateEnabled"), "Save a preference for reflecting on past conversations. Setup does not schedule background work."))
}

fn expectations(s: &State) -> El {
    let draft = &s.setup.draft;
    let periodic = s.setup.enabled("proactivity") && draft["heartbeatsEnabled"] == true;
    let screen = s.setup.enabled("screen") && draft["screenWatcherEnabled"] == true;
    let summary = match (periodic, screen) {
        (false, false) => "On demand only. You start conversations.",
        (true, false) => "Periodic check-ins only.",
        (false, true) => "Screen preferences only.",
        (true, true) => "Periodic check-ins and screen preferences.",
    };
    let t = &s.theme;
    let mut body = col()
        .key("setup-expectations")
        .role("group")
        .w_full()
        .gap(8.0)
        .child(theme::title(t, "What to expect"))
        .child(theme::hint(t, summary));
    if periodic && let Some(minutes) = draft["heartbeatsInterval"].as_f64().filter(|n| *n > 0.0) {
        let unit = if minutes == 1.0 { "minute" } else { "minutes" };
        body = body.child(theme::hint(
            t,
            &format!("Preferred interval: {minutes} {unit}."),
        ));
    }
    if screen {
        body = body.child(theme::hint(
            t,
            match draft["screenWatcherMode"].as_str().map(str::trim) {
                Some("muted") => "Quiet awareness: no spoken or visible comments.",
                Some("bubble-only") => "Commentary: text bubbles only.",
                Some("voice-only") => "Commentary: voice only.",
                _ => "Commentary: voice and text bubbles.",
            },
        ));
    }
    body.child(theme::hint(t, "These are preferences only. No background check-ins or screen capture run in this version."))
}

fn screen(s: &State) -> El {
    let t = &s.theme;
    page(s, "Screen awareness")
        .child(theme::hint(t, "Setup will remember your preference, but screen capture stays off. This version has no screen observer. Future capture would require a separate opt-in and device permission."))
        .child(toggle(s, "setup-screen-enabled", "Screen interest", "screenWatcherEnabled"))
        .child(expectations(s))
        .child(theme::title(t, "Reaction delivery"))
        .child(guided(s, "setup-screen-bubble", choice(s, "setup-screen-bubble", "Text bubbles only", "screenWatcherMode", "bubble-only"), "Show text without a spoken reaction."))
        .child(guided(s, "setup-screen-voice", choice(s, "setup-screen-voice", "Voice only", "screenWatcherMode", "voice-only"), "Speak without showing a bubble."))
        .child(guided(s, "setup-screen-both", choice(s, "setup-screen-both", "Voice and bubbles", "screenWatcherMode", "voice-and-bubble"), "Pair a spoken reaction with a text bubble."))
        .child(guided(s, "setup-screen-muted", choice(s, "setup-screen-muted", "Quiet", "screenWatcherMode", "muted"), "No spoken reaction or text notification."))
        .child(theme::title(t, "Analysis preference"))
        .child(theme::hint(t, "This choice is saved on the card. It does not install a model, collect background images or turn on analysis."))
        .child(guided(s, "setup-screen-ocr", choice(s, "setup-screen-ocr", "Lightweight OCR", "screenWatcherTier", "lightweight"), "Read text only. Text recognition needs fewer resources than a vision model."))
        .child(guided(s, "setup-screen-moondream", choice(s, "setup-screen-moondream", "Moondream VLM", "screenWatcherTier", "moondream"), "Interpret pictures as well as text on the device. Roughly 2 GB of video memory is a planning estimate, not a check of this device."))
        .child(guided(s, "setup-screen-external", choice(s, "setup-screen-external", "External vision model", "screenWatcherTier", "external"), "An external service could receive images. This choice does not share any screen content."))
}

fn proactivity(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Make room for quiet time")
        .child(theme::hint(t, "Save when your companion may start a conversation. This version does not run automatic check-ins."))
        .child(toggle(s, "setup-heartbeats", "Check-ins", "heartbeatsEnabled"));
    if s.setup.draft["heartbeatsEnabled"] == true {
        body = body.child(intervals(
            s,
            "setup-check-in-minutes",
            "Check-in interval (minutes)",
            "heartbeatsInterval",
            &[5, 15, 30, 60],
        ));
    }
    if s.setup.enabled("screen") {
        body = body.child(theme::button(
            t,
            "setup-edit-screen",
            "Edit screen preferences",
            |s| perform(s, Action::Go(Step::Screen)),
        ));
    }
    body.child(expectations(s))
        .child(guided(s, "setup-schedule", toggle(s, "setup-schedule", "Keep quiet hours", "operatingScheduleEnabled"), "Set a quiet period from bedtime until you wake up. Use the 24-hour clock, for example 22:00 to 09:00."))
        .child(field(s, 12, "setup-bed-time", "Quiet from (HH:MM)"))
        .child(field(s, 13, "setup-wake-time", "Wake at (HH:MM)"))
}

fn tools(s: &State) -> El {
    let t = &s.theme;
    let interests = [
        (
            "setup-tools-search",
            "Web search",
            "mcpWebSearchEnabled",
            "Look up information from the web. A search service may receive your query.",
        ),
        (
            "setup-tools-files",
            "Filesystem tools",
            "mcpFilesystemEnabled",
            "Work with files through a separately configured tool. This does not let an MCP server read files or run scripts.",
        ),
        (
            "setup-tools-motion",
            "Motion generation",
            "toolMotionGeneratorEnabled",
            "Create movement for a character. Setup does not provide a motion generator or download models.",
        ),
    ];
    let selected = interests
        .iter()
        .filter(|entry| s.setup.draft[entry.2] == true)
        .count();
    let mut body = page(s, "Helpful tools, on your terms")
        .child(theme::hint(t, "Remember your interests only. Tools need separate configuration and permission. Setup does not launch a process, grant filesystem access, or start a tool."))
        .child(theme::hint(t, &format!("Tool interests: {selected} of {} selected. No permissions granted.", interests.len())).key("setup-tool-count").role("status"));
    for (key, label, field, help) in interests {
        body = body.child(guided(s, key, toggle(s, key, label, field), help));
    }
    body
}

fn finale(s: &State) -> El {
    let t = &s.theme;
    let draft = &s.setup.draft;
    let name = match s.setup.fields[3].text.trim() {
        "" => companion_name(draft["personaCardId"].as_str().unwrap_or_default()),
        custom => custom,
    };
    let preset = PRESETS
        .iter()
        .find(|(id, ..)| draft["experienceArchetype"] == *id)
        .map_or("Custom", |entry| entry.1);
    if s.setup_completed {
        return page(s, "Setup complete")
            .child(theme::hint(t, &format!("Starter: {name} · Experience: {preset}")))
            .child(theme::hint(t, "These are setup preferences and defaults. Use Settings or the character library to make changes."));
    }
    let quiet = draft["experienceArchetype"] == "quiet";
    let body = if quiet {
        "without a body"
    } else if s.setup.uses_starter_vessel() {
        "with the starter model"
    } else if s.setup.fields[4].text.trim().is_empty() {
        "without a body"
    } else {
        "with a model checked against the catalog at launch"
    };
    let reasoning = if s.setup.fields[5].text.is_empty() {
        "Reasoning: Anima will choose a default provider. Check Provider settings before chatting."
    } else if s.setup.fields[5].text.trim().is_empty() {
        "Reasoning: the provider ID contains spaces only. Clear it to use the default."
    } else {
        "Reasoning: provider selected, connection not tested."
    };
    // Qualifiers identify accounts. Never show that private suffix in a review
    // or classify a custom ID just because it contains a known engine name.
    let family = |field: &str| draft[field].as_str()?.trim().split(':').next();
    let hearing = match (s.setup.enabled("hearing"), family("sttProvider")) {
        (false, Some("openai-audio-transcription")) => {
            "Hearing: setup skipped, but OpenAI transcription is still selected. OpenAI receives audio you submit. Your microphone stays off during setup."
        }
        (false, _) => {
            "Hearing: setup skipped. Transcription preferences can still be saved. Your microphone stays off."
        }
        (true, Some("openai-audio-transcription")) => {
            "Hearing: OpenAI receives audio you submit. Your microphone stays off during setup."
        }
        (true, _) => "Hearing: transcription not tested. Your microphone stays off during setup.",
    };
    let speech = match (s.setup.enabled("speech"), family("ttsProvider")) {
        (false, _) => "Speech: automatic playback will be off.",
        (true, Some("kokoro-local" | "kokoro")) => {
            "Speech: local Kokoro selected. Playback needs an installed model and an enabled voice."
        }
        (true, Some("pocket-tts-local" | "pocket" | "moss-nano-local" | "moss")) => {
            "Speech: preference only. Pocket TTS and Moss Nano playback is unavailable."
        }
        (true, _) => {
            "Speech: playback not tested. Review the saved account and voice in Voice settings."
        }
    };
    let mut review = page(s, "Ready for the stage?")
        .child(theme::hint(
            t,
            &format!("Meet {name}. Your companion will start {body}."),
        ))
        .child(theme::hint(t, &format!("Experience: {preset}")))
        .child(greeting(s))
        .child(theme::hint(t, reasoning))
        .child(theme::hint(t, hearing))
        .child(theme::hint(t, speech))
        .child(theme::button(
            t,
            "setup-edit-persona",
            "Edit your companion",
            |s| perform(s, Action::Go(Step::Persona)),
        ))
        .child(theme::button(
            t,
            "setup-edit-provider",
            "Edit reasoning engine",
            |s| perform(s, Action::Go(Step::Consciousness)),
        ));
    if !quiet {
        review = review.child(theme::button(
            t,
            "setup-edit-vessel",
            "Edit physical vessel",
            |s| perform(s, Action::Go(Step::Vessel)),
        ));
    }
    review.child(theme::button(t, "setup-edit-preferences", "Edit experience & modules", |s| perform(s, Action::Go(Step::Experience))))
        .child(theme::hint(t, "Nothing is created until you launch. Launch saves your companion and applies your preferences together. If it fails, your choices stay here so you can try again."))
}

pub(super) fn content(s: &State) -> El {
    let t = &s.theme;
    let body = match s.setup.step {
        Step::Welcome if s.setup_completed => page(s, "Welcome to Anima")
            .child(theme::hint(t, "Setup is complete. Review your choices here, or open Settings to make changes.")),
        Step::Welcome => page(s, "Welcome to Anima")
            .child(theme::hint(t, "Create a companion for text chats, spoken replies or a quiet presence on your stage. Voice needs a configured engine."))
            .child(theme::hint(t, "Your setup draft stays on this device. Cloud providers can receive messages, images or audio you send."))
            .child(guided(s, "setup-quick-start", theme::primary(t, "setup-quick-start", "Quick Start (60s)", |s| start(s, true)), "Pick a reasoning engine and companion, then review voice and pacing if included."))
            .child(guided(s, "setup-guided", theme::button(t, "setup-guided", "Guided Setup", |s| start(s, false)), "Choose appearance, profile, body and individual modules, or bring an existing companion."))
            .child(theme::hint(t, "Setup Later saves your draft without creating a companion or applying these preferences.")),
        Step::Triage => page(s, "Your companion, on this device")
            .child(theme::hint(t, "No account is required. Cards, conversations, memories and preferences are stored in this device's local profile."))
            .child(theme::hint(t, "There is no automatic sync. A cloud provider can receive conversation, images or audio you send. Local storage does not make a cloud provider offline."))
            .child(guided(s, "setup-import", theme::button(t, "setup-import", "Import a local backup", |s| perform(s, Action::Leave(Screen::Data))), "Inspect a backup in Data Management before deciding whether to import it."))
            .child(guided(s, "setup-import-card", theme::button(t, "setup-import-card", "Import a character card", |s| perform(s, Action::Leave(Screen::Cards))), "Bring a PNG or JSON card into the library. Importing never starts a tool or signs you in.")),
        Step::Appearance => guidance::appearance(s),
        Step::Experience => experience(s),
        Step::Profile => guidance::profile(s),
        Step::Vessel => vessel(s),
        Step::Consciousness => guidance::reasoning(s),
        Step::Persona => persona(s),
        Step::Hearing => page(s, "Let your companion hear you")
            .child(theme::hint(t, "Dictation turns your voice into a draft. Your microphone stays off until you choose to use it."))
            .child(theme::hint(t, "After setup, open Voice → Listening to list audio devices, save an input and adjust voice activity detection. Dictation asks for microphone access separately."))
            .child(guided(s, "setup-stt-local", choice(s, "setup-stt-local", "Local Whisper", "sttProvider", "whisper-local"), "Transcribe on this device with an installed Whisper engine and a local GGML file. Choosing this does not check or download a model."))
            .child(guided(s, "setup-stt-openai", choice(s, "setup-stt-openai", "OpenAI transcription", "sttProvider", "openai-audio-transcription"), "Cloud transcription sends the audio you submit to OpenAI. Configure credentials in Provider settings. Use a model ID, not a file path."))
            .child(field(s, 9, "setup-stt-model", "Transcription model (optional)"))
            .child(theme::hint(t, "Leave blank for the configured model. Changing provider clears this field.")),
        Step::Speech => page(s, "Give your companion a voice")
            .child(guided(s, "setup-tts-kokoro", choice(s, "setup-tts-kokoro", "Local Kokoro", "ttsProvider", "kokoro-local"), "Synthesize replies on this device. Kokoro requires a build with local speech support and an installed model."))
            .child(guided(s, "setup-tts-pocket", choice(s, "setup-tts-pocket", "Pocket TTS", "ttsProvider", "pocket-tts-local"), "Save a Pocket TTS preference. Pocket playback is unavailable in this version."))
            .child(guided(s, "setup-tts-moss", choice(s, "setup-tts-moss", "Moss Nano", "ttsProvider", "moss-nano-local"), "Save a Moss Nano preference. Moss playback is unavailable in this version."))
            .child(field(s, 8, "setup-tts-model", "Speech model (optional)"))
            .child(guided(s, "setup-tts-voice", field(s, 7, "setup-tts-voice", "Voice ID"), "For the local engines above, leave this blank to use your companion's default voice."))
            .child(theme::hint(t, "Kokoro uses a local ONNX file. Leave the model blank for the configured file. Changing provider clears the model field."))
            .child(theme::hint(t, "A local engine needs its model installed. Choosing a voice here does not download a model or start playback."))
            .child(theme::hint(t, "After setup, adjust pitch and rate in Voice settings. Open Voice → Try a voice to play a sample with your saved settings.")),
        Step::Thinking => thinking(s),
        Step::Emotions => emotions(s),
        Step::Vision => page(s, "Share a picture")
            .child(theme::hint(t, "Chat uses image analysis only when you attach an image. The conversation provider can receive it. This is separate from watching your screen."))
            .child(field(s, 10, "setup-vision-provider", "Image provider ID"))
            .child(field(s, 11, "setup-vision-model", "Image model ID"))
            .child(theme::hint(t, "These are saved preferences. Chat currently uses the conversation model to describe attachments."))
            .child(choice(s, "setup-vision-direct", "Reply in character", "visionStrategy", "direct"))
            .child(guided(s, "setup-vision-forward", choice(s, "setup-vision-forward", "Send a description", "visionStrategy", "forward"), "Describe for the conversation model instead of replying in character.")),
        Step::Screen => screen(s),
        Step::Proactivity => proactivity(s),
        Step::Artistry => page(s, "About the image journal")
            .child(theme::hint(t, "Artistry is deprecated and image generation is disabled. Setup does not start an image service."))
            .child(theme::hint(t, "Setup leaves existing images and Artistry preferences in place.")),
        Step::Memory => memory(s),
        Step::Tools => tools(s),
        Step::Finale => finale(s),
    };
    body.key(format!("setup-step-{}", step_id(s.setup.step)))
}
