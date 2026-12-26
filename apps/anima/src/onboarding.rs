// SPDX-License-Identifier: MIT
//! The local V3 companion setup. Only the runtime commits a companion.

use anima_core::settings::{OnboardingSettings, onboarding_module_preset};
use anima_runtime::onboarding::OnboardingError;
use rune::{Cx, El, ScrollSpec, TextEdit, col, row};
use serde_json::{Value, json};

use crate::theme::Selected;
use crate::{Screen, State, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    Triage,
    Appearance,
    Experience,
    Profile,
    Vessel,
    Consciousness,
    Persona,
    Hearing,
    Speech,
    Thinking,
    Emotions,
    Vision,
    Screen,
    Proactivity,
    Artistry,
    Memory,
    Tools,
    Finale,
}

const STEPS: [(Step, &str, &str, Option<&str>); 19] = [
    (Step::Welcome, "welcome", "Welcome", None),
    (Step::Triage, "triage", "This device", None),
    (Step::Appearance, "appearance", "Appearance", None),
    (Step::Experience, "experience", "Experience", None),
    (Step::Profile, "profile", "Your profile", None),
    (Step::Vessel, "vessel", "Physical vessel", None),
    (
        Step::Consciousness,
        "consciousness",
        "Reasoning engine",
        None,
    ),
    (Step::Persona, "persona", "Your companion", None),
    (Step::Hearing, "hearing", "Hearing", Some("hearing")),
    (Step::Speech, "speech", "Speech", Some("speech")),
    (Step::Thinking, "thinking", "Thinking", Some("thinking")),
    (Step::Emotions, "emotions", "Emotions", Some("emotions")),
    (Step::Vision, "vision", "Vision", Some("vision")),
    (Step::Screen, "screen", "Screen", Some("screen")),
    (
        Step::Proactivity,
        "proactivity",
        "Proactivity",
        Some("proactivity"),
    ),
    (Step::Artistry, "artistry", "Artistry", Some("artistry")),
    (Step::Memory, "memory", "Memory", Some("memory")),
    (Step::Tools, "tools", "Tools", Some("tools")),
    (Step::Finale, "finale", "Ready for the stage", None),
];

const FIELDS: [&str; 14] = [
    "userName",
    "userDescription",
    "userPrompt",
    "companionName",
    "vesselDisplayModelId",
    "llmProvider",
    "llmModel",
    "ttsVoiceId",
    "ttsModel",
    "sttModel",
    "visionProvider",
    "visionModel",
    "bedTime",
    "wakeUpTime",
];

pub struct Setup {
    draft: Value,
    fields: [TextEdit; 14],
    step: Step,
    all_steps: bool,
    busy: bool,
    error: Option<&'static str>,
    generation: u64,
}

impl Default for Setup {
    fn default() -> Self {
        Self::from_draft(OnboardingSettings::default().draft)
    }
}

impl Setup {
    fn from_draft(draft: Value) -> Self {
        // The shared section owns defaults, legacy archetypes and credential
        // scrubbing. Never render or retain the original unsanitized input.
        let normalized = match draft.as_object() {
            // The settings layer already normalized an object draft.
            Some(_) => draft,
            None => {
                serde_json::from_value::<OnboardingSettings>(json!({
                    "onboarding/v3-draft": draft,
                }))
                .unwrap_or_default()
                .draft
            }
        };
        let fields = std::array::from_fn(|index| {
            let mut field = TextEdit::default();
            let text = normalized[FIELDS[index]].as_str().unwrap_or("");
            // Browser model labels aren't native file paths. An empty voice
            // lets the runtime follow the selected starter instead of ReLU.
            let text = match (FIELDS[index], text) {
                ("ttsModel", "q4") if normalized["ttsProvider"] == "kokoro-local" => "",
                ("sttModel", "onnx-community/whisper-tiny")
                    if normalized["sttProvider"] == "whisper-local" =>
                {
                    ""
                }
                ("ttsVoiceId", "af_bella")
                    if normalized["ttsProvider"] == "kokoro-local"
                        && normalized["ttsModel"] == "q4"
                        && normalized["personaCardId"] == "relu" =>
                {
                    ""
                }
                _ => text,
            };
            field.replace_text(text);
            field
        });
        let step = STEPS
            .iter()
            .find(|(_, id, _, _)| normalized["currentStep"].as_str() == Some(*id))
            .map_or(Step::Welcome, |entry| entry.0);
        let mut setup = Self {
            draft: normalized,
            fields,
            step,
            all_steps: false,
            busy: false,
            error: None,
            generation: 0,
        };
        if !setup.visible().contains(&setup.step) {
            setup.step = Step::Experience;
        }
        setup
    }

    fn enabled(&self, module: &str) -> bool {
        self.draft["modules"][module] == true
    }

    fn visible(&self) -> Vec<Step> {
        STEPS
            .iter()
            .filter(|(step, _, _, module)| {
                !(*step == Step::Vessel && self.draft["experienceArchetype"] == "quiet")
                    && module.is_none_or(|module| self.enabled(module))
            })
            .map(|entry| entry.0)
            .collect()
    }

    fn snapshot(&self, step: Step) -> Value {
        let mut draft = self.draft.clone();
        for (key, field) in FIELDS.iter().zip(&self.fields) {
            if field.text.is_empty()
                && (matches!(*key, "llmProvider" | "llmModel")
                    || (*key == "vesselDisplayModelId" && self.uses_starter_vessel()))
            {
                draft
                    .as_object_mut()
                    .expect("normalized setup draft")
                    .remove(*key);
            } else {
                draft[*key] = json!(field.text);
            }
        }
        draft["currentStep"] = json!(step_id(step));
        draft["architecture"] = json!("local");
        draft
    }

    fn uses_starter_vessel(&self) -> bool {
        self.draft["experienceArchetype"] != "quiet"
            && self.draft["vesselDisplayModelId"].is_null()
            && self.fields[4].text.is_empty()
    }

    fn path(&self) -> Vec<Step> {
        self.visible()
            .into_iter()
            .filter(|step| {
                self.draft["quickStart"] != true
                    || matches!(
                        step,
                        Step::Welcome
                            | Step::Consciousness
                            | Step::Persona
                            | Step::Speech
                            | Step::Thinking
                            | Step::Finale
                    )
            })
            .collect()
    }

    fn next(&self) -> Step {
        let path = self.path();
        if let Some(index) = path.iter().position(|step| *step == self.step) {
            return path.get(index + 1).copied().unwrap_or(Step::Finale);
        }
        let visible = self.visible();
        let index = visible
            .iter()
            .position(|step| *step == self.step)
            .unwrap_or(0);
        visible.get(index + 1).copied().unwrap_or(Step::Finale)
    }
}

pub(crate) fn restore(s: &mut State, draft: Value) {
    let generation = s.setup.generation.wrapping_add(1);
    s.setup = Setup::from_draft(draft);
    s.setup.generation = generation;
}

fn step_id(step: Step) -> &'static str {
    STEPS
        .iter()
        .find(|entry| entry.0 == step)
        .expect("defined setup step")
        .1
}

fn step_label(step: Step) -> &'static str {
    STEPS
        .iter()
        .find(|entry| entry.0 == step)
        .expect("defined setup step")
        .2
}

#[derive(Clone, Copy)]
enum Action {
    Go(Step),
    Leave(Screen),
    Skip,
    Launch,
}
enum Outcome {
    Go(Step),
    Leave(Screen),
    Finished,
}

fn perform(s: &mut State, action: Action) {
    if s.setup.busy || !s.ready() {
        return;
    }
    let target = if let Action::Go(step) = action {
        step
    } else {
        s.setup.step
    };
    let draft = s.setup.snapshot(target);
    let starter = draft["personaCardId"]
        .as_str()
        .unwrap_or("default")
        .to_owned();
    let name = draft["companionName"].as_str().unwrap_or("").to_owned();
    s.setup.busy = true;
    s.setup.error = None;
    s.setup.all_steps = false;
    s.setup.generation = s.setup.generation.wrapping_add(1);
    let generation = s.setup.generation;
    s.task(move |runtime| async move {
        runtime.update::<OnboardingSettings>(move |settings| {
            // Merge wizard fields into the latest section. Neither draft saves
            // nor dismissal may replace completion flags or unknown siblings.
            let incoming = draft.as_object().expect("normalized setup draft");
            let saved = settings.draft.as_object_mut().expect("normalized stored draft");
            saved.extend(incoming.iter().map(|(key, value)| (key.clone(), value.clone())));
            for optional in ["llmProvider", "llmModel", "vesselDisplayModelId"] {
                if !incoming.contains_key(optional) { saved.remove(optional); }
            }
        }).await.map_err(|_| OnboardingError::Store)?;
        Ok::<_, OnboardingError>(match action {
            Action::Go(step) => Outcome::Go(step),
            Action::Leave(screen) => Outcome::Leave(screen),
            Action::Skip => {
                runtime.skip_onboarding().await?;
                Outcome::Finished
            }
            Action::Launch => {
                runtime.commit_starter(&starter, &name).await?;
                Outcome::Finished
            }
        })
    }, move |s, result| {
        if s.setup.generation != generation { return; }
        s.setup.busy = false;
        match result {
            Ok(Outcome::Go(step)) => s.setup.step = step,
            Ok(Outcome::Leave(screen)) => s.navigate(screen),
            Ok(Outcome::Finished) => {
                // The shell applies the committed identity and refreshes the
                // stage when it changes. Don't mask that change with a draft.
                s.refresh();
                if s.screen == Screen::Onboarding { s.navigate(Screen::Stage); }
            }
            Err(OnboardingError::UnknownVessel) => {
                s.setup.step = Step::Vessel;
                s.setup.error = Some("Enter a known catalog ID or continue without a body. To use a local file, open More → Choose a model file on the stage.");
            }
            Err(_) => s.setup.error = Some(match action {
                Action::Launch => "Could not create your companion. Please try again.",
                Action::Skip => "Could not save your setup choice. Please try again.",
                _ => "Could not save your setup. Your choices are still here. Please try again.",
            }),
        }
    });
}

fn next(s: &mut State) {
    perform(s, Action::Go(s.setup.next()));
}
fn previous(s: &mut State) {
    let path = s.setup.path();
    let visible = if path.contains(&s.setup.step) {
        path
    } else {
        s.setup.visible()
    };
    if let Some(index) = visible.iter().position(|step| *step == s.setup.step)
        && let Some(step) = index.checked_sub(1).and_then(|index| visible.get(index))
    {
        perform(s, Action::Go(*step));
    }
}

fn choose_archetype(s: &mut State, id: &'static str) {
    if s.setup.busy {
        return;
    }
    s.setup.draft["experienceArchetype"] = json!(id);
    s.setup.draft["modules"] = onboarding_module_preset(id);
    let no_body = id == "quiet";
    if no_body {
        s.setup.fields[4].replace_text("");
    } else if s.setup.fields[4].text.is_empty() {
        s.setup.fields[4].replace_text("preset-live2d-2");
    }
    let observing = matches!(id, "copilot" | "roommate" | "swiss-army");
    s.setup.draft["screenWatcherEnabled"] = json!(observing);
    s.setup.draft["heartbeatsEnabled"] = json!(observing);
    // Experience choices advance, while module switches remain explicitly editable.
    perform(s, Action::Go(Step::Profile));
}

fn editor(index: usize) -> fn(&mut State) -> &mut TextEdit {
    match index {
        0 => |s| &mut s.setup.fields[0],
        1 => |s| &mut s.setup.fields[1],
        2 => |s| &mut s.setup.fields[2],
        3 => |s| &mut s.setup.fields[3],
        4 => |s| &mut s.setup.fields[4],
        5 => |s| &mut s.setup.fields[5],
        6 => |s| &mut s.setup.fields[6],
        7 => |s| &mut s.setup.fields[7],
        8 => |s| &mut s.setup.fields[8],
        9 => |s| &mut s.setup.fields[9],
        10 => |s| &mut s.setup.fields[10],
        11 => |s| &mut s.setup.fields[11],
        12 => |s| &mut s.setup.fields[12],
        13 => |s| &mut s.setup.fields[13],
        _ => unreachable!("defined setup field"),
    }
}

fn field(s: &State, index: usize, key: &str, label: &str) -> El {
    theme::field(&s.theme, key, label, &s.setup.fields[index], editor(index))
}

fn choice(s: &State, key: &str, label: &str, field: &'static str, value: &'static str) -> El {
    let selected = if field == "personaCardId" {
        companion_name(s.setup.draft[field].as_str().unwrap_or_default()) == companion_name(value)
    } else {
        s.setup.draft[field] == value
    };
    let press = move |s: &mut State| {
        if !s.setup.busy {
            if s.setup.draft[field] != value {
                match field {
                    "sttProvider" => {
                        s.setup.fields[9].replace_text("");
                    }
                    "ttsProvider" => {
                        // A restored local selector is not an authored voice
                        // for a direct provider. Subsequent edits are explicit.
                        if s.setup.draft[field]
                            .as_str()
                            .is_some_and(anima_runtime::voice::is_virtual_provider)
                            && !anima_runtime::voice::is_virtual_provider(value)
                        {
                            s.setup.fields[7].replace_text("");
                        }
                        s.setup.fields[8].replace_text("");
                    }
                    _ => {}
                }
            }
            s.setup.draft[field] = json!(value);
            s.setup.error = None;
        }
    };
    let button = if selected {
        theme::primary(&s.theme, key, label, press)
    } else {
        theme::button(&s.theme, key, label, press)
    };
    button.role("radio").checked(selected)
}

fn toggle(s: &State, key: &str, label: &str, field: &'static str) -> El {
    let on = s.setup.draft[field] == true;
    theme::button(
        &s.theme,
        key,
        &format!("{label}: {}", if on { "On" } else { "Off" }),
        move |s| {
            if !s.setup.busy {
                let on = s.setup.draft[field] == true;
                s.setup.draft[field] = json!(!on);
            }
        },
    )
    .role("switch")
    .checked(on)
}

fn companion_name(id: &str) -> &'static str {
    match id {
        "aria" => "Dr. Aria",
        "lupin" => "Lupin",
        _ => "ReLU",
    }
}

fn content(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0);
    match s.setup.step {
        Step::Welcome => {
            body = body.child(theme::title(t, "Welcome to Anima"))
                .child(theme::hint(t, "Your companion's stage — set up in minutes, on your machine."))
                .child(theme::hint(t, "A little conversation, a creative partner, or a quiet presence. Let's find what feels right for you."))
                .child(theme::primary(t, "setup-quick-start", "Quick Start (60s)", |s| {
                    s.setup.draft["quickStart"] = json!(true);
                    perform(s, Action::Go(Step::Consciousness));
                }))
                .child(theme::button(t, "setup-guided", "Guided Setup", |s| {
                    s.setup.draft["quickStart"] = json!(false);
                    perform(s, Action::Go(Step::Triage));
                }));
        }
        Step::Triage => {
            body = body.child(theme::title(t, "Your companion, on this device"))
                .child(theme::hint(t, "No account is required. Cards, conversations, memories and preferences stay in this device's local profile."))
                .child(theme::hint(t, "A provider you choose may send conversation or audio to its service. Local storage does not make a cloud provider offline."))
                .child(theme::hint(t, "Already have a companion? Import a card in the library, or inspect a local backup in Data Management. Importing never starts a tool or signs you in."))
                .child(theme::button(t, "setup-import", "Import a local backup", |s| perform(s, Action::Leave(Screen::Data))))
                .child(theme::button(t, "setup-import-card", "Import a character card", |s| perform(s, Action::Leave(Screen::Cards))));
        }
        Step::Appearance => {
            body = body
                .child(theme::title(t, "Language & Appearance"))
                .child(theme::hint(
                    t,
                    "Make yourself at home. You can change the theme again in Appearance.",
                ))
                .child(choice(s, "setup-theme-dark", "Dark", "themeMode", "dark"))
                .child(choice(
                    s,
                    "setup-theme-light",
                    "Light",
                    "themeMode",
                    "light",
                ))
                .child(choice(s, "setup-language-en", "English", "language", "en"));
        }
        Step::Experience => {
            body = body.child(theme::title(t, "How would you like to spend time together?"))
                .child(theme::hint(t, "Choose a starting point. You can revisit this step and adjust individual modules."));
            for (id, label) in [
                ("quiet", "Quiet — a text companion without a body"),
                ("casual", "Casual — a little of everything"),
                ("muse", "Muse — a creative partner"),
                ("copilot", "Copilot — get things done together"),
                ("roommate", "Roommate — a familiar presence"),
                ("swiss-army", "Swiss Army — explore every module"),
            ] {
                let selected = s.setup.draft["experienceArchetype"] == id;
                body = body.child(
                    theme::button(t, &format!("setup-archetype-{id}"), label, move |s| {
                        choose_archetype(s, id)
                    })
                    .role("radio")
                    .checked(selected),
                );
            }
            body = body.child(theme::hint(t, "Included in your setup"));
            for (_, _, label, module) in STEPS {
                if let Some(module) = module {
                    let on = s.setup.enabled(module);
                    body = body.child(
                        theme::button(
                            t,
                            &format!("setup-module-{module}"),
                            &format!("{label}: {}", if on { "On" } else { "Off" }),
                            move |s| {
                                if !s.setup.busy {
                                    let on = s.setup.enabled(module);
                                    s.setup.draft["modules"][module] = json!(!on);
                                }
                            },
                        )
                        .role("switch")
                        .checked(on),
                    );
                }
            }
        }
        Step::Profile => {
            body = body
                .child(theme::title(t, "Who are you?"))
                .child(theme::hint(
                    t,
                    "Tell your companion what you'd like to be called and a little about yourself.",
                ))
                .child(field(s, 0, "setup-user-name", "Your name"))
                .child(field(s, 1, "setup-user-bio", "About you"))
                .child(field(
                    s,
                    2,
                    "setup-user-prompt",
                    "How you would like to be described",
                ));
        }
        Step::Vessel => {
            body = body.child(theme::title(t, "A physical vessel"))
                .child(theme::hint(t, "A body and a personality are separate choices. Keep the starter model, enter a catalog ID, or choose to continue without a body."))
                .child(field(s, 4, "setup-vessel", "Display model catalog ID"))
                .child(theme::hint(t, "Models are not downloaded during setup. Live2D needs your own Cubism Core. To use a local file, open More → Choose a model file on the stage after setup."))
                .child(theme::button(t, "setup-no-vessel", "Continue without a body", |s| {
                    s.setup.fields[4].replace_text("");
                    s.setup.draft["vesselDisplayModelId"] = json!("");
                    next(s);
                }));
        }
        Step::Consciousness => {
            body = body.child(theme::title(t, "Choose a reasoning engine"))
                .child(theme::hint(t, "Use a provider you have configured, or leave these blank to keep the available-provider fallback. A provider is needed before your companion can answer."))
                .child(field(s, 5, "setup-llm-provider", "Provider ID (optional)"))
                .child(field(s, 6, "setup-llm-model", "Model ID (optional)"))
                .child(theme::button(t, "setup-provider-settings", "Provider settings", |s| perform(s, Action::Leave(Screen::Providers))))
                .child(theme::hint(t, "Configure credentials only in Provider settings. Setup stores provider and model choices, never credentials."));
        }
        Step::Persona => {
            body = body.child(theme::title(t, "Meet your companion"))
                .child(theme::hint(t, "Pick a personality to start with. Give them a name of your own, or leave it empty to use theirs."));
            for (id, label) in [
                ("default", "ReLU — playful, curious and warm"),
                ("aria", "Dr. Aria — analytical, witty and thoughtful"),
                ("lupin", "Lupin — quiet, loyal and grounding"),
            ] {
                body = body.child(choice(
                    s,
                    &format!("setup-companion-{id}"),
                    label,
                    "personaCardId",
                    id,
                ));
            }
            body = body.child(field(s, 3, "setup-companion-name", "Your companion's name"));
        }
        Step::Hearing => {
            body = body.child(theme::title(t, "Let your companion hear you"))
                .child(theme::hint(t, "Dictation turns your voice into a draft. Your microphone stays off until you choose to use it."))
                .child(choice(s, "setup-stt-local", "Local Whisper", "sttProvider", "whisper-local"))
                .child(choice(s, "setup-stt-openai", "OpenAI transcription", "sttProvider", "openai-audio-transcription"))
                .child(field(s, 9, "setup-stt-model", "Transcription model (optional)"))
                .child(theme::hint(t, "Leave blank for the configured model. Whisper uses a local GGML file; OpenAI uses a model ID. Changing provider clears this field."))
                .child(theme::hint(t, "Local transcription requires an installed model. Cloud transcription sends the audio you submit to that provider."));
        }
        Step::Speech => {
            body = body.child(theme::title(t, "Give your companion a voice"))
                .child(choice(s, "setup-tts-kokoro", "Local Kokoro", "ttsProvider", "kokoro-local"))
                .child(choice(s, "setup-tts-pocket", "Pocket TTS", "ttsProvider", "pocket-tts-local"))
                .child(choice(s, "setup-tts-moss", "Moss Nano", "ttsProvider", "moss-nano-local"))
                .child(theme::hint(t, "Pocket TTS and Moss Nano preferences can be saved, but playback is unavailable in this version."))
                .child(field(s, 8, "setup-tts-model", "Speech model (optional)"))
                .child(field(s, 7, "setup-tts-voice", "Voice ID (blank uses the companion default)"))
                .child(theme::hint(t, "Kokoro uses a local ONNX file. Leave the model blank for the configured file. Changing provider clears the model field."))
                .child(theme::hint(t, "A local engine needs its model installed. Choosing a voice here does not download a model or start playback."));
        }
        Step::Thinking => {
            body = body
                .child(theme::title(t, "Find a comfortable pace"))
                .child(choice(
                    s,
                    "setup-pacing-snappy",
                    "Snappy — quick, light responses",
                    "pacingPreset",
                    "snappy",
                ))
                .child(choice(
                    s,
                    "setup-pacing-balanced",
                    "Balanced — room to think",
                    "pacingPreset",
                    "balanced",
                ))
                .child(choice(
                    s,
                    "setup-pacing-deep",
                    "Deep — take a little longer",
                    "pacingPreset",
                    "deep",
                ))
                .child(toggle(
                    s,
                    "setup-asides",
                    "Thinking asides",
                    "subconsciousAsides",
                ));
        }
        Step::Emotions => {
            body = body.child(theme::title(t, "A little expression"))
                .child(theme::hint(t, "Your companion can accompany a reply with expressions and motion. Available expressions depend on the model you choose; an emotion is never a separate message."));
        }
        Step::Vision => {
            body = body.child(theme::title(t, "Share a picture"))
                .child(theme::hint(t, "Image analysis is used only when you attach an image. It is separate from watching your screen."))
                .child(field(s, 10, "setup-vision-provider", "Image provider ID"))
                .child(field(s, 11, "setup-vision-model", "Image model ID"))
                .child(choice(s, "setup-vision-direct", "Reply in character", "visionStrategy", "direct"))
                .child(choice(s, "setup-vision-forward", "Describe for the conversation model", "visionStrategy", "forward"));
        }
        Step::Screen => {
            body = body.child(theme::title(t, "Screen awareness"))
                .child(theme::hint(t, "Setup will remember your preference, but screen capture stays off. This version has no screen observer. Future capture would require a separate opt-in and device permission."))
                .child(toggle(s, "setup-screen-enabled", "Remember interest in screen awareness", "screenWatcherEnabled"))
                .child(choice(s, "setup-screen-bubble", "Text bubbles only", "screenWatcherMode", "bubble-only"))
                .child(choice(s, "setup-screen-both", "Voice and bubbles", "screenWatcherMode", "voice-and-bubble"))
                .child(choice(s, "setup-screen-muted", "Quiet", "screenWatcherMode", "muted"));
        }
        Step::Proactivity => {
            body = body
                .child(theme::title(t, "Make room for quiet time"))
                .child(toggle(
                    s,
                    "setup-heartbeats",
                    "Let your companion start a conversation",
                    "heartbeatsEnabled",
                ))
                .child(toggle(
                    s,
                    "setup-schedule",
                    "Keep quiet hours",
                    "operatingScheduleEnabled",
                ))
                .child(field(s, 12, "setup-bed-time", "Quiet from (HH:MM)"))
                .child(field(s, 13, "setup-wake-time", "Wake at (HH:MM)"));
        }
        Step::Artistry => {
            body = body.child(theme::title(t, "About the image journal"))
                .child(theme::hint(t, "The old image-journal module is deprecated. Existing choices are preserved in your draft; setup does not start an image service."));
        }
        Step::Memory => {
            body = body.child(theme::title(t, "Keep the thread"))
                .child(theme::hint(t, "Recent summaries help conversations stay connected. A journal keeps longer-lived memories on this device. You can inspect or delete memories in Settings."))
                .child(toggle(s, "setup-memory-recent", "Recent conversation summaries", "memoryShortTermEnabled"))
                .child(toggle(s, "setup-memory-journal", "Long-term journal", "memoryLongTermJournalEnabled"))
                .child(toggle(s, "setup-memory-dream", "Memory reflection", "memoryDreamStateEnabled"));
        }
        Step::Tools => {
            body = body.child(theme::title(t, "Helpful tools, on your terms"))
                .child(theme::hint(t, "Tools need separate configuration and permission. Setup does not launch a process, grant filesystem access, or start a tool."))
                .child(toggle(s, "setup-tools-search", "Remember interest in web search", "mcpWebSearchEnabled"))
                .child(toggle(s, "setup-tools-files", "Remember interest in filesystem tools", "mcpFilesystemEnabled"))
                .child(toggle(s, "setup-tools-motion", "Remember interest in motion generation", "toolMotionGeneratorEnabled"));
        }
        Step::Finale => {
            let name = if s.setup.fields[3].text.trim().is_empty() {
                companion_name(s.setup.draft["personaCardId"].as_str().unwrap_or("default"))
            } else {
                s.setup.fields[3].text.trim()
            };
            body = body.child(theme::title(t, "Ready for the stage?"))
                .child(theme::hint(t, &format!("Meet {name}. Your choices will be saved together when you launch.")))
                .child(theme::hint(t, &format!("For {} · {} · {}", s.setup.fields[0].text,
                    s.setup.draft["experienceArchetype"].as_str().unwrap_or("casual"),
                    if s.setup.uses_starter_vessel() { "with the starter model" }
                    else if s.setup.fields[4].text.is_empty() { "without a body" } else { "with a model" })))
                .child(theme::button(t, "setup-edit-persona", "Edit your companion", |s| perform(s, Action::Go(Step::Persona))))
                .child(theme::button(t, "setup-edit-provider", "Edit reasoning engine", |s| perform(s, Action::Go(Step::Consciousness))))
                .child(theme::button(t, "setup-edit-preferences", "Edit experience & modules", |s| perform(s, Action::Go(Step::Experience))))
                .child(theme::hint(t, "Nothing is created until you launch. If something cannot be saved, your choices stay here so you can try again."));
        }
    }
    body.key(format!("setup-step-{}", step_id(s.setup.step)))
}

pub(crate) fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = &s.theme;
    let visible = s.setup.visible();
    let index = visible
        .iter()
        .position(|step| *step == s.setup.step)
        .unwrap_or(0);
    let mut header = row()
        .w_full()
        .h(44.0)
        .center_y()
        .justify_between()
        .gap(8.0)
        .child(theme::title(
            t,
            if s.mobile {
                "Companion setup"
            } else {
                "Anima Companion Setup"
            },
        ));
    if !s.setup.busy && s.ready() {
        header = header.child(theme::button(t, "setup-skip", "Setup Later", |s| {
            perform(s, Action::Skip)
        }));
    }
    let mut progress = col().w_full().gap(8.0).child(theme::hint(
        t,
        &format!(
            "Step {} of {} · {}",
            index + 1,
            visible.len(),
            step_label(s.setup.step)
        ),
    ));
    if !s.setup.busy {
        let mut nearby = row().w_full().gap(8.0);
        let start = index.saturating_sub(2).min(visible.len().saturating_sub(5));
        for (position, step) in visible.iter().enumerate().skip(start).take(5) {
            let step = *step;
            nearby = nearby.child(
                theme::button(
                    t,
                    &format!("setup-near-{}", step_id(step)),
                    &(position + 1).to_string(),
                    move |s| perform(s, Action::Go(step)),
                )
                .label(format!("Step {}: {}", position + 1, step_label(step)))
                .selected(step == s.setup.step),
            );
        }
        progress = progress.child(nearby).child(theme::button(
            t,
            "setup-all-steps",
            "All Onboarding Steps",
            |s| {
                s.setup.all_steps = !s.setup.all_steps;
            },
        ));
    }
    let mut main = col()
        .w_full()
        .gap(16.0)
        .padding(24.0)
        .radius(24.0)
        .fill(t.surface);
    if s.setup.all_steps {
        main = main.child(theme::title(t, "Choose a step"));
        for step in &visible {
            let step = *step;
            main = main.child(theme::button(
                t,
                &format!("setup-jump-{}", step_id(step)),
                step_label(step),
                move |s| perform(s, Action::Go(step)),
            ));
        }
    } else {
        let content = content(s);
        main = main.child(if s.setup.busy {
            content.inert()
        } else {
            content
        });
    }
    if let Some(error) = s.setup.error {
        main = main.child(theme::hint(t, error).key("setup-error").role("alert"));
    }
    let mut footer = col().w_full().gap(8.0);
    if s.setup.busy {
        footer = footer.child(
            theme::hint(t, "Saving your choices…")
                .key("setup-saving")
                .role("status"),
        );
    } else if s.ready() && !s.setup.all_steps {
        if index != 0 {
            footer = footer.child(theme::button(t, "setup-back", "Back", previous));
        }
        footer = footer.child(if s.setup.step == Step::Finale {
            theme::primary(t, "setup-launch", "Launch Anima Stage", |s| {
                perform(s, Action::Launch)
            })
        } else {
            theme::primary(t, "setup-next", "Continue", next)
        });
    }
    col()
        .key("setup-root")
        .role("main")
        .label("Companion setup")
        .w_full()
        .h_full()
        .padding(if s.mobile { 20.0 } else { 32.0 })
        .gap(16.0)
        .fill(t.bg)
        .child(header)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(progress)
                .child(main)
                .child(footer),
        )
}
