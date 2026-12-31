// SPDX-License-Identifier: MIT
//! The individual setup pages. Navigation and durable actions belong to the wizard.

use super::*;

#[path = "guidance.rs"]
pub(super) mod guidance;
#[path = "hearing.rs"]
pub(super) mod hearing;
#[path = "speech.rs"]
pub(super) mod speech;
#[path = "tools.rs"]
pub(super) mod tools;
#[path = "vessel.rs"]
pub(super) mod vessel;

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
                if active(s, Step::Experience) {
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
        (
            "snappy",
            "Snappy",
            "Quick exchanges with little pause. Suggested for a first token in under 800 ms.",
        ),
        (
            "balanced",
            "Balanced",
            "A conversational rhythm with room to think. Suggested for 800 to 2500 ms.",
        ),
        (
            "deep",
            "Deep",
            "A slower pace for complex questions. Suggested for more than 2500 ms.",
        ),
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
                if active(s, Step::Thinking) {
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
    body.child(guided(
        s,
        "setup-asides",
        toggle(s, "setup-asides", "Thinking asides", "subconsciousAsides"),
        "Save a preference for short remarks. Setup does not authorize speech while you wait. If available, you can approve a character’s exact phrase in Chat for one send.",
    ))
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
        .child(theme::hint(t, "An ACT marker in a reply can name an expression. Anima reads the emotion name in lowercase: <|ACT:emotion=\"Happy\"|> requests happy. Ordinary prose is not converted into cues.").wrap_anywhere())
        .child(theme::hint(t, "An ACTOR marker identifies the character for the cues that follow in the same reply. An individual cue can name a different actor."))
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
    let step = s.setup.step;
    let press = move |s: &mut State| {
        if active(s, step) {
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
        .child(
            theme::hint(
                t,
                &format!(
                    "{summary} No background check-ins or screen capture start at launch. Temporary access is never saved."
                ),
            )
            .key("setup-expectation-summary")
            .role("status"),
        );
    if periodic && let Some(minutes) = draft["heartbeatsInterval"].as_f64().filter(|n| *n > 0.0) {
        let unit = if minutes == 1.0 { "minute" } else { "minutes" };
        body = body.child(theme::hint(
            t,
            &format!("Preferred interval: {minutes} {unit}."),
        ));
    }
    if screen {
        if let Some(ms) = draft["screenWatcherInterval"].as_f64().filter(|n| *n > 0.0) {
            body = body.child(theme::hint(
                t,
                &format!("Preferred screen interval: {ms} ms."),
            ));
        }
        body = body.child(theme::hint(
            t,
            match draft["screenWatcherMode"].as_str().map(str::trim) {
                Some("muted") => "Quiet awareness: no spoken or visible comments.",
                Some("bubble-only") => "Commentary: text bubbles only.",
                Some("voice-only") => "Commentary: voice only.",
                _ => "Commentary: voice and text bubbles.",
            },
        ));
        let analysis = match draft["screenWatcherTier"].as_str().map(str::trim) {
            Some("lightweight") => "Analysis preference: on-device text recognition (OCR).",
            Some("moondream") => {
                "Analysis preference: on-device Moondream. This choice does not install or run the model."
            }
            Some("external") => {
                "Analysis preference: external vision model. No images are sent by this preference."
            }
            _ => "No screen analysis method selected.",
        };
        body = body.child(theme::hint(t, analysis).key("setup-analysis-preference"));
    }
    body
}

// Resolve the explicit Vision preference locally, never the conversation
// fallback. The account check does not contact a provider or send images.
fn read_image_account(s: &mut State, generation: u64) {
    use anima_runtime::provider_tools::ProviderToolsError;
    use tools::Preview;

    if !active(s, Step::Screen)
        || s.setup.preview_generation != generation
        || matches!(s.setup.tools, Preview::Checking)
    {
        return;
    }
    let selected = s.setup.fields[10].text.trim().to_owned();
    s.setup.tools = Preview::Checking;
    s.task(
        move |runtime| async move {
            let message = match runtime.prepare_chat_connection(&selected).await {
                Ok(_) => {
                    "Vision preference: saved account enabled. Connection and image support not tested."
                }
                Err(ProviderToolsError::MissingAccount) => {
                    "Unconfigured. No saved account matches the provider chosen in Vision."
                }
                Err(ProviderToolsError::Disabled) => {
                    "The account chosen in Vision is disabled. Check Provider settings."
                }
                Err(ProviderToolsError::InvalidConfiguration | ProviderToolsError::UnknownProvider) => {
                    "Unconfigured. Check the Vision provider ID and saved credentials in Provider settings."
                }
                Err(ProviderToolsError::Unavailable) => {
                    "Account checks are unavailable for this provider. Image support is unknown."
                }
                Err(_) => return Preview::Failed("Could not read the saved Vision account.".into()),
            };
            Preview::Checked(message.into())
        },
        move |s, result| {
            if active(s, Step::Screen) && s.setup.preview_generation == generation {
                s.setup.tools = result;
            }
        },
    );
}

fn external_analysis(s: &State) -> El {
    use tools::Preview;

    let t = &s.theme;
    let status = |text: &str| {
        theme::hint(t, text)
            .key("setup-screen-external-status")
            .role("status")
            .wrap_anywhere()
    };
    if !s.setup.enabled("vision") {
        return status(
            "Unconfigured in setup. Include Vision in Experience to choose an image provider.",
        );
    }
    let generation = s.setup.preview_generation;
    let mut body = col()
        .key(format!("setup-screen-account-{generation}"))
        .w_full()
        .min_w(0.0)
        .gap(8.0);
    body = if s.setup.fields[10].text.trim().is_empty() {
        body.child(status("Unconfigured. Choose an image provider in Vision."))
    } else if is_retired_provider_id(&s.setup.fields[10].text)
        || is_reserved_on_device(&s.setup.fields[10].text)
    {
        body.child(status(
            "The saved image provider is unavailable. Choose another in Vision.",
        ))
    } else {
        match &s.setup.tools {
            Preview::Idle => body
                .on_mount(move |s: &mut State, _| read_image_account(s, generation))
                .child(status("Reading saved Vision account…")),
            Preview::Checking => body.child(status("Reading saved Vision account…")),
            Preview::Checked(message) => body.child(status(message)),
            Preview::Failed(message) => body.child(status(message)).child(theme::button(
                t,
                "setup-screen-account-retry",
                "Retry account check",
                move |s| read_image_account(s, generation),
            )),
        }
    };
    body.child(theme::button(t, "setup-edit-vision", "Edit Vision", |s| {
        perform(s, Action::Go(Step::Vision));
    }))
}

fn screen(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Screen awareness");
    if awareness_active(s) {
        body = body.child(awareness::view(s));
    } else if active(s, Step::Screen) {
        if s.screen_profile_failed() {
            body = body
                .child(
                    theme::hint(
                        t,
                        "Screen access is off. Retry the profile refresh to review access.",
                    )
                    .key("setup-screen-profile-error")
                    .role("alert")
                    .color(t.danger),
                )
                .child(theme::button(
                    t,
                    "setup-screen-profile-retry",
                    "Retry profile refresh",
                    |s| {
                        if active(s, Step::Screen) && s.screen_profile_failed() {
                            s.refresh();
                        }
                    },
                ));
        } else {
            body = body.child(
                theme::hint(t, "Refreshing your profile. Screen access is off.")
                    .key("setup-screen-profile-loading")
                    .role("status"),
            );
        }
    }
    body = body
        .child(theme::title(t, "Saved preferences only"))
        .child(guided(
            s,
            "setup-screen-enabled",
            toggle(s, "setup-screen-enabled", "Screen interest", "screenWatcherEnabled"),
            "Saving your interest never grants screen access. Changing preferences or leaving this step ends temporary access.",
        ))
        .child(expectations(s));
    if s.setup.enabled("proactivity") {
        body = body.child(theme::button(
            t,
            "setup-edit-check-ins",
            "Edit check-ins and quiet hours",
            |s| perform(s, Action::Go(Step::Proactivity)),
        ));
    }
    body = body.child(intervals(
        s,
        "setup-screen-interval",
        "Preferred screen interval (ms)",
        "screenWatcherInterval",
        &[1000, 2000, 5000, 10000],
    ))
        .child(theme::title(t, "Reaction delivery"))
        .child(guided(s, "setup-screen-bubble", choice(s, "setup-screen-bubble", "Text bubbles only", "screenWatcherMode", "bubble-only"), "Show text without a spoken reaction."))
        .child(guided(s, "setup-screen-voice", choice(s, "setup-screen-voice", "Voice only", "screenWatcherMode", "voice-only"), "Speak without showing a bubble."))
        .child(guided(s, "setup-screen-both", choice(s, "setup-screen-both", "Voice and bubbles", "screenWatcherMode", "voice-and-bubble"), "Pair a spoken reaction with a text bubble."))
        .child(guided(s, "setup-screen-muted", choice(s, "setup-screen-muted", "Quiet", "screenWatcherMode", "muted"), "No spoken reaction or text notification. Quiet controls delivery, not screen permission."))
        .child(theme::title(t, "Analysis preference"))
        .child(theme::hint(t, "This choice is saved on the card. It does not install a model, collect background images or turn on analysis."))
        .child(theme::hint(t, "If you attach a screenshot in chat, remove passwords and banking details first."))
        .child(guided(s, "setup-screen-ocr", choice(s, "setup-screen-ocr", "Lightweight OCR", "screenWatcherTier", "lightweight"), "Read text only, on this device. Text recognition needs fewer resources than a vision model."))
        .child(guided(s, "setup-screen-moondream", choice(s, "setup-screen-moondream", "Moondream VLM", "screenWatcherTier", "moondream"), "A vision model for on-device analysis of pictures and text. Roughly 2 GB of video memory is neither required for this download nor a guarantee that these weights will fit. Anima can download the weights but cannot run Moondream. The download grants no screen access."))
        .child(guided(s, "setup-screen-external", choice(s, "setup-screen-external", "External vision model", "screenWatcherTier", "external"), "A vision service may process images off this device and may require an API key. This choice does not share any screen content."));
    if s.setup_completed {
        return body;
    }
    match s.setup.draft["screenWatcherTier"].as_str().map(str::trim) {
        Some("external") if active(s, Step::Screen) => body.child(external_analysis(s)),
        Some("moondream") => body
            .child(downloads::view(
                s,
                anima_runtime::downloads::ModelId::Moondream,
            ))
            .child(guided(
                s,
                "setup-analysis-later",
                theme::button(t, "setup-analysis-later", "Adjust later", next),
                "Keep this preference and continue. Setup Later saves your draft and exits setup instead.",
            )),
        _ => body,
    }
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

fn hearing_review(s: &State) -> El {
    // Launch can apply the saved route even when the Hearing page was skipped.
    // Disclose only the family, never the account qualifier or model path.
    let provider = s.setup.draft["sttProvider"].as_str().unwrap_or_default();
    let engine = anima_runtime::onboarding::hearing_engine(provider);
    if is_retired_provider_id(engine) {
        return theme::hint(
            &s.theme,
            "Hearing: this transcription provider is unavailable. Choose another in Hearing before launching.",
        )
        .key("setup-review-hearing")
        .role("alert");
    }
    let heading = match (s.setup.enabled("hearing"), engine) {
        (true, "whisper-local") => {
            "Hearing: local Whisper selected. Dictation requires separate microphone access."
        }
        (false, "whisper-local") => "Hearing: setup skipped. Local Whisper is still selected.",
        (false, "openai-audio-transcription") => {
            "Hearing: setup skipped, but OpenAI transcription is still selected."
        }
        (false, "") => "Hearing: setup skipped.",
        (false, _) => "Hearing: setup skipped. The transcription provider is still selected.",
        (true, _) => "Hearing:",
    };
    let detail = match engine {
        "whisper-local" if cfg!(feature = "whisper-local") => {
            "Offline transcription needs a local GGML model file. Setup does not download it automatically."
        }
        "whisper-local" => {
            "This build does not include Whisper. Offline transcription needs a build with Whisper support and a local GGML model file."
        }
        "openai-audio-transcription" => {
            "OpenAI receives audio you submit unless you configure another endpoint. A setup test requires a saved API key."
        }
        "openai-compatible-audio-transcription" => {
            "Audio goes to the configured OpenAI-compatible endpoint. Check its address and credentials in Provider settings."
        }
        "openrouter-audio-transcription" => {
            "Audio goes to OpenRouter or its configured endpoint. A setup test requires a saved API key."
        }
        "xai-audio-transcription" => {
            "Audio goes to xAI or its configured endpoint. A setup test requires a saved API key."
        }
        "comet-api-transcription" => {
            "Audio goes to Comet API or its configured endpoint. A setup test requires a saved API key."
        }
        "" => "No engine selected in setup. Check your saved provider in Voice settings.",
        _ => {
            "Check your transcription provider in Voice settings. A cloud service may receive audio you submit."
        }
    };
    theme::hint(&s.theme, &format!("{heading} {detail}")).key("setup-review-hearing")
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
    let reasoning = if is_reserved_on_device(&s.setup.fields[5].text) {
        "Reasoning: this on-device engine is unavailable in this build. Choose another to chat."
    } else if is_retired_provider_id(&s.setup.fields[5].text) {
        "Reasoning: this provider is unavailable. Choose another before launching."
    } else if cfg!(target_os = "ios") && s.setup.fields[5].text.is_empty() {
        "Reasoning: Anima will choose a default provider for this device. The on-device engine is unavailable in this build. Choose another to chat."
    } else if s.setup.fields[5].text.is_empty() {
        "Reasoning: Anima will choose a default provider. Check Provider settings before chatting."
    } else if s.setup.fields[5].text.trim().is_empty() {
        "Reasoning: the provider ID contains spaces only. Clear it to use the default."
    } else {
        "Reasoning: provider selected, connection not tested with the conversation model. Checking an account does not send a chat message."
    };
    let tts = draft["ttsProvider"]
        .as_str()
        .map(anima_runtime::onboarding::speech_engine);
    let speech = match (s.setup.enabled("speech"), tts) {
        (_, Some(id)) if is_retired_provider_id(id) => {
            "Speech: this provider is unavailable. Choose another or No speech before launching."
        }
        (false, _) | (_, Some("speech-noop")) => "Speech: automatic playback will be off.",
        (true, Some("kokoro-local")) => {
            "Speech: local Kokoro selected. Playback needs an installed model and an enabled voice."
        }
        (true, Some("pocket-tts-local" | "moss-nano-local")) => {
            "Speech: preference only. Pocket TTS and Moss Nano playback is unavailable."
        }
        (true, Some("openai-audio-speech")) => {
            "Speech: OpenAI or its configured endpoint can receive reply text for playback."
        }
        (true, Some("openai-compatible-audio-speech")) => {
            "Speech: the configured OpenAI-compatible endpoint can receive reply text for playback."
        }
        (true, _) => {
            "Speech: review the saved account and voice in Voice settings. Cloud speech services can receive reply text."
        }
    };
    let mut overview = theme::hint(
        t,
        &format!("Meet {name}. Your companion will start {body}."),
    );
    if !quiet && !s.setup.busy() && draft["vesselDisplayModelRevision"].is_string() {
        // Re-check the exact saved entry after a restart, a rejected launch, or
        // replacement of the review while the same step remains mounted.
        overview = overview
            .key(format!(
                "setup-vessel-review-{}",
                s.setup.preview_generation
            ))
            .on_mount(|s: &mut State, _| vessel::review(s));
    }
    let mut review = page(s, "Ready for the stage?")
        .child(overview)
        .child(theme::hint(t, &format!("Experience: {preset}")))
        .child(greeting(s))
        .child(theme::hint(t, reasoning))
        .child(hearing_review(s))
        .child(theme::hint(
            t,
            "Your microphone stays off during setup unless you explicitly allow a test.",
        ))
        .child(theme::hint(t, speech));
    if s.setup.enabled("vision") && is_retired_provider_id(&s.setup.fields[10].text) {
        review = review.child(
            theme::hint(
                t,
                "Vision: this image provider is unavailable. Choose another before launching.",
            )
            .role("alert"),
        );
    }
    if !quiet && let Some(summary) = vessel::summary(s) {
        review = review.child(
            theme::hint(t, &summary)
                .wrap_anywhere()
                .key("setup-review-vessel"),
        );
    }
    if !quiet && let Some(note) = vessel::unavailable(s) {
        review = review.child(
            theme::hint(t, &note)
                .key("setup-review-vessel-missing")
                .role("alert")
                .wrap_anywhere(),
        );
    }
    if s.setup.enabled("tools") {
        review = review.child(
            theme::hint(t, &tools::interest_summary(s))
                .key("setup-review-tools")
                .wrap_anywhere(),
        );
    }
    if s.setup.enabled("screen") || s.setup.enabled("proactivity") {
        review = review.child(expectations(s));
    }
    let mut edits = row().w_full().flex_wrap().gap(8.0);
    for step in s.setup.visible() {
        let (key, label) = match step {
            Step::Experience => ("setup-edit-preferences", "Edit experience & modules"),
            Step::Vessel => ("setup-edit-vessel", "Edit physical vessel"),
            Step::Consciousness => ("setup-edit-provider", "Edit reasoning engine"),
            Step::Persona => ("setup-edit-persona", "Edit your companion"),
            Step::Hearing => ("setup-edit-hearing", "Edit hearing"),
            Step::Speech => ("setup-edit-speech", "Edit speech"),
            Step::Vision => ("setup-edit-vision", "Edit Vision"),
            Step::Screen => ("setup-edit-screen", "Edit screen preferences"),
            Step::Proactivity => ("setup-edit-check-ins", "Edit check-ins and quiet hours"),
            Step::Tools => ("setup-edit-tools", "Edit tool interests"),
            _ => continue,
        };
        edits = edits.child(theme::button(t, key, label, move |s| {
            perform(s, Action::Go(step));
        }));
    }
    review.child(edits)
        .child(theme::hint(t, "Your companion: Nothing is created until you launch. Imported models are already in your library. Launch saves your companion and applies your preferences together. If it fails, your choices stay here so you can try again."))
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
        Step::Vessel => vessel::view(s),
        Step::Consciousness => guidance::reasoning(s),
        Step::Persona => persona(s),
        Step::Hearing => hearing::view(s),
        Step::Speech => speech::view(s),
        Step::Thinking => thinking(s),
        Step::Emotions => emotions(s),
        Step::Vision => tools::vision(s),
        Step::Screen => screen(s),
        Step::Proactivity => proactivity(s),
        Step::Artistry => page(s, "About the image journal")
            .child(theme::hint(t, "Artistry is deprecated and image generation is disabled. Setup does not start an image service."))
            .child(theme::hint(t, "Setup leaves existing images and Artistry preferences in place.")),
        Step::Memory => memory(s),
        Step::Tools => tools::view(s),
        Step::Finale => finale(s),
    };
    body.key(format!("setup-step-{}", step_id(s.setup.step)))
}
