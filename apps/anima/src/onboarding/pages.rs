// SPDX-License-Identifier: MIT
//! The individual setup pages. Navigation and durable actions belong to the wizard.

use super::*;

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

const PRESETS: [(&str, &str, &str); 6] = [
    (
        "quiet",
        "Quiet Observer",
        "Text and memory, without a body or voice.",
    ),
    (
        "casual",
        "Casual Companion",
        "Dictation, spoken replies and shared photos.",
    ),
    (
        "muse",
        "Creative Muse",
        "Photos, expressive reactions and spoken replies.",
    ),
    (
        "copilot",
        "Executive Copilot",
        "Dictation, speech and tool preferences.",
    ),
    (
        "roommate",
        "Ambient Roommate",
        "Spoken replies, check-in preferences and quiet hours.",
    ),
    (
        "swiss-army",
        "Swiss Army",
        "All setup modules except screen awareness.",
    ),
];

fn experience(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "How would you like to spend time together?")
        .child(theme::hint(t, "Choose a preset to reset the module switches and continue. To keep your own mix, adjust the switches below and choose Continue."));
    for (id, label, help) in PRESETS {
        let key = format!("setup-archetype-{id}");
        let pick = theme::button(t, &key, label, move |s| choose_archetype(s, id))
            .role("radio")
            .checked(s.setup.draft["experienceArchetype"] == id);
        body = body.child(guided(s, &key, pick, help));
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

fn vessel(s: &State) -> El {
    let t = &s.theme;
    let selection = if s.setup.uses_starter_vessel() {
        "Using the starter model. It follows your choice of companion."
    } else if s.setup.fields[4].text.trim().is_empty() {
        "No body selected. You can still chat."
    } else {
        "Launch checks this ID against the model catalog. Do not enter a file path."
    };
    page(s, "A physical vessel")
        .child(theme::hint(t, "A body and a personality are separate choices. Models are not downloaded during setup. Live2D needs your own Cubism Core."))
        .child(field(s, 4, "setup-vessel", "Display model catalog ID"))
        .child(theme::hint(t, selection))
        .child(theme::button(t, "setup-starter-vessel", "Use starter model", |s| {
            if !s.setup.busy() && s.interactive() {
                s.setup.starter_vessel();
            }
        }))
        .child(theme::button(t, "setup-no-vessel", "Continue without a body", |s| {
            if !s.setup.busy() && s.interactive() {
                s.setup.no_vessel();
                next(s);
            }
        }))
        .child(theme::hint(t, "To use a local file, open More → Choose a model file on the stage after setup."))
}

fn persona(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Meet your companion")
        .child(theme::hint(t, "Pick a starter for their personality and opening greetings. You can give them a different name."));
    for (id, label, help) in [
        ("default", "ReLU", "Playful, curious and warm."),
        ("aria", "Dr. Aria", "Analytical, witty and thoughtful."),
        ("lupin", "Lupin", "Quiet, loyal and grounding."),
    ] {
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
    body.child(guided(s, "setup-asides", toggle(s, "setup-asides", "Thinking asides", "subconsciousAsides"), "Save a preference for short remarks during pauses. This version does not play them while you wait."))
}

fn memory(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Keep the thread")
        .child(theme::hint(t, "These choices are saved on the companion card. Chat can still use recent summaries. Review or delete entries in Memory."))
        .child(toggle(s, "setup-memory-recent", "Recent summaries", "memoryShortTermEnabled"));
    if s.setup.draft["memoryShortTermEnabled"] == true
        && let Some(days) = s.setup.draft["memoryShortTermWindowSize"]
            .as_u64()
            .filter(|days| *days > 0)
    {
        let unit = if days == 1 { "day" } else { "days" };
        body = body.child(theme::hint(t, &format!("Preferred context: {days} {unit} of daily summaries. This is not a deletion schedule.")));
    }
    body.child(guided(s, "setup-memory-journal", toggle(s, "setup-memory-journal", "Long-term journal", "memoryLongTermJournalEnabled"), "Use entries from your local journal for context. You can add or delete entries, not rewrite them."))
        .child(guided(s, "setup-memory-lifetime", toggle(s, "setup-memory-lifetime", "Lifetime memory", "memoryLifetimeEnabled"), "Save a preference for relationship milestones beyond the recent summaries."))
        .child(guided(s, "setup-memory-dream", toggle(s, "setup-memory-dream", "Memory reflection", "memoryDreamStateEnabled"), "Save a preference for reflecting on past conversations. Setup does not schedule background work."))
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
        .find(|(id, _, _)| draft["experienceArchetype"] == *id)
        .map_or("Custom", |entry| entry.1);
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
    let hearing = if !s.setup.enabled("hearing") {
        "Hearing: setup skipped. Your microphone stays off."
    } else if draft["sttProvider"] == "openai-audio-transcription" {
        "Hearing: OpenAI receives audio you submit. Your microphone stays off during setup."
    } else {
        "Hearing: transcription not tested. Your microphone stays off during setup."
    };
    let speech = if !s.setup.enabled("speech") {
        "Speech: automatic playback will be off."
    } else if draft["ttsProvider"] == "kokoro-local" {
        "Speech: local Kokoro selected. Playback needs an installed model and an enabled voice."
    } else {
        "Speech: preference only. Pocket TTS and Moss Nano playback is unavailable."
    };
    let mut review = page(s, "Ready for the stage?")
        .child(theme::hint(
            t,
            &format!("Meet {name}. Your companion will start {body}."),
        ))
        .child(theme::hint(t, &format!("Experience: {preset}")))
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
        Step::Appearance => page(s, "Language & Appearance")
            .child(theme::hint(t, "Choose a theme for this device. You can change the theme and accent color later in Appearance."))
            .child(guided(s, "setup-theme-dark", choice(s, "setup-theme-dark", "Dark", "themeMode", "dark"), "Light text on dark surfaces."))
            .child(guided(s, "setup-theme-light", choice(s, "setup-theme-light", "Light", "themeMode", "light"), "Dark text on light surfaces."))
            .child(choice(s, "setup-theme-current", "Keep current theme", "themeMode", "system"))
            .child(guided(s, "setup-language-en", choice(s, "setup-language-en", "English", "language", "en"), "English is the only interface language available here. This choice does not change the speaking voice.")),
        Step::Experience => experience(s),
        Step::Profile => page(s, "Who are you?")
            .child(guided(s, "setup-user-name", field(s, 0, "setup-user-name", "Your name"), "For example, Alex. Some starter greetings use this name."))
            .child(guided(s, "setup-user-bio", field(s, 1, "setup-user-bio", "About you"), "Optional. Share a few interests or how you like to spend your time."))
            .child(guided(s, "setup-user-prompt", field(s, 2, "setup-user-prompt", "How you would like to be described"), "Optional. Describe yourself in your own words. Leave out anything you want to keep private.")),
        Step::Vessel => vessel(s),
        Step::Consciousness => page(s, "Choose a reasoning engine")
            .child(theme::hint(t, "A provider is needed before your companion can answer. An on-device engine needs an installed model. A cloud provider receives the conversation."))
            .child(field(s, 5, "setup-llm-provider", "Provider ID (optional)"))
            .child(field(s, 6, "setup-llm-model", "Model ID (optional)"))
            .child(theme::hint(t, "Leave these blank to use defaults. Saving an ID does not test the connection."))
            .child(theme::button(t, "setup-provider-settings", "Provider settings", |s| perform(s, Action::Leave(Screen::Providers))))
            .child(theme::hint(t, "Configure credentials only in Provider settings. Setup stores provider and model choices, never credentials.")),
        Step::Persona => persona(s),
        Step::Hearing => page(s, "Let your companion hear you")
            .child(theme::hint(t, "Dictation turns your voice into a draft. Your microphone stays off until you choose to use it."))
            .child(guided(s, "setup-stt-local", choice(s, "setup-stt-local", "Local Whisper", "sttProvider", "whisper-local"), "Transcribe on this device with an installed Whisper engine and a local GGML file."))
            .child(guided(s, "setup-stt-openai", choice(s, "setup-stt-openai", "OpenAI transcription", "sttProvider", "openai-audio-transcription"), "Cloud transcription sends the audio you submit to OpenAI. Use a model ID, not a file path."))
            .child(field(s, 9, "setup-stt-model", "Transcription model (optional)"))
            .child(theme::hint(t, "Leave blank for the configured model. Changing provider clears this field.")),
        Step::Speech => page(s, "Give your companion a voice")
            .child(choice(s, "setup-tts-kokoro", "Local Kokoro", "ttsProvider", "kokoro-local"))
            .child(choice(s, "setup-tts-pocket", "Pocket TTS", "ttsProvider", "pocket-tts-local"))
            .child(choice(s, "setup-tts-moss", "Moss Nano", "ttsProvider", "moss-nano-local"))
            .child(theme::hint(t, "Pocket TTS and Moss Nano preferences can be saved, but playback is unavailable in this version. Kokoro requires a build with local speech support."))
            .child(field(s, 8, "setup-tts-model", "Speech model (optional)"))
            .child(guided(s, "setup-tts-voice", field(s, 7, "setup-tts-voice", "Voice ID"), "For the local engines above, leave this blank to use your companion's default voice."))
            .child(theme::hint(t, "Kokoro uses a local ONNX file. Leave the model blank for the configured file. Changing provider clears the model field."))
            .child(theme::hint(t, "A local engine needs its model installed. Choosing a voice here does not download a model or start playback.")),
        Step::Thinking => thinking(s),
        Step::Emotions => page(s, "A little expression")
            .child(theme::hint(t, "Anima reads expression cues in a reply and directs them to the matching character. An emotion is never a separate message."))
            .child(theme::hint(t, "The expressions and motion you see depend on the selected model and what it can play.")),
        Step::Vision => page(s, "Share a picture")
            .child(theme::hint(t, "Chat uses image analysis only when you attach an image. The conversation provider can receive it. This is separate from watching your screen."))
            .child(field(s, 10, "setup-vision-provider", "Image provider ID"))
            .child(field(s, 11, "setup-vision-model", "Image model ID"))
            .child(theme::hint(t, "These are saved preferences. Chat currently uses the conversation model to describe attachments."))
            .child(choice(s, "setup-vision-direct", "Reply in character", "visionStrategy", "direct"))
            .child(guided(s, "setup-vision-forward", choice(s, "setup-vision-forward", "Send a description", "visionStrategy", "forward"), "Describe for the conversation model instead of replying in character.")),
        Step::Screen => page(s, "Screen awareness")
            .child(theme::hint(t, "Setup will remember your preference, but screen capture stays off. This version has no screen observer. Future capture would require a separate opt-in and device permission."))
            .child(toggle(s, "setup-screen-enabled", "Screen interest", "screenWatcherEnabled"))
            .child(guided(s, "setup-screen-bubble", choice(s, "setup-screen-bubble", "Text bubbles only", "screenWatcherMode", "bubble-only"), "Show text without a spoken reaction."))
            .child(guided(s, "setup-screen-voice", choice(s, "setup-screen-voice", "Voice only", "screenWatcherMode", "voice-only"), "Speak without showing a bubble."))
            .child(choice(s, "setup-screen-both", "Voice and bubbles", "screenWatcherMode", "voice-and-bubble"))
            .child(guided(s, "setup-screen-muted", choice(s, "setup-screen-muted", "Quiet", "screenWatcherMode", "muted"), "No spoken reaction or text notification.")),
        Step::Proactivity => page(s, "Make room for quiet time")
            .child(theme::hint(t, "Save when your companion may start a conversation. This version does not run automatic check-ins."))
            .child(toggle(s, "setup-heartbeats", "Check-ins", "heartbeatsEnabled"))
            .child(guided(s, "setup-schedule", toggle(s, "setup-schedule", "Keep quiet hours", "operatingScheduleEnabled"), "Set a quiet period from bedtime until you wake up. Use the 24-hour clock, for example 22:00 to 09:00."))
            .child(field(s, 12, "setup-bed-time", "Quiet from (HH:MM)"))
            .child(field(s, 13, "setup-wake-time", "Wake at (HH:MM)")),
        Step::Artistry => page(s, "About the image journal")
            .child(theme::hint(t, "Artistry is deprecated and image generation is disabled. Setup does not start an image service."))
            .child(theme::hint(t, "Setup leaves existing images and Artistry preferences in place.")),
        Step::Memory => memory(s),
        Step::Tools => page(s, "Helpful tools, on your terms")
            .child(theme::hint(t, "Remember your interests only. Tools need separate configuration and permission. Setup does not launch a process, grant filesystem access, or start a tool."))
            .child(guided(s, "setup-tools-search", toggle(s, "setup-tools-search", "Web search", "mcpWebSearchEnabled"), "Look up information from the web."))
            .child(guided(s, "setup-tools-files", toggle(s, "setup-tools-files", "Filesystem tools", "mcpFilesystemEnabled"), "Work with files through a separately configured tool."))
            .child(guided(s, "setup-tools-motion", toggle(s, "setup-tools-motion", "Motion generation", "toolMotionGeneratorEnabled"), "Create movement for a character.")),
        Step::Finale => finale(s),
    };
    body.key(format!("setup-step-{}", step_id(s.setup.step)))
}
