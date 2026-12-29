// SPDX-License-Identifier: MIT
//! The local V3 companion setup. Only the runtime commits a companion.

use anima_core::providers::is_retired_provider_id;
use anima_core::settings::{OnboardingSettings, onboarding_module_preset};
use anima_runtime::onboarding::{OnboardingError, StarterReview};
use anima_runtime::provider_tools::is_reserved_on_device;
use rune::{Cx, El, ScrollSpec, TextEdit, col, el, row};
use serde_json::{Value, json};

use crate::theme::Selected;
use crate::{Screen, State, theme};

mod awareness;
pub(crate) mod downloads;
mod pages;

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

// Stored identity, visible title, help and the optional enabling switch travel together.
type StepInfo = (
    Step,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
);
const STEPS: [StepInfo; 19] = [
    (
        Step::Welcome,
        "welcome",
        "Welcome",
        "Choose Quick Start or take the guided tour.",
        None,
    ),
    (
        Step::Triage,
        "triage",
        "This device",
        "Learn what stays local and how to import your data.",
        None,
    ),
    (
        Step::Appearance,
        "appearance",
        "Appearance",
        "Choose your language and theme.",
        None,
    ),
    (
        Step::Experience,
        "experience",
        "Experience",
        "Pick a starting point and adjust the included steps.",
        None,
    ),
    (
        Step::Profile,
        "profile",
        "Your profile",
        "Tell your companion how to address you.",
        None,
    ),
    (
        Step::Vessel,
        "vessel",
        "Physical vessel",
        "Choose a model or continue without a body.",
        None,
    ),
    (
        Step::Consciousness,
        "consciousness",
        "Reasoning engine",
        "Choose the provider and model for conversation.",
        None,
    ),
    (
        Step::Persona,
        "persona",
        "Your companion",
        "Choose a personality and a name.",
        None,
    ),
    (
        Step::Hearing,
        "hearing",
        "Hearing",
        "Transcribe speech locally or in the cloud.",
        Some("hearing"),
    ),
    (
        Step::Speech,
        "speech",
        "Speech",
        "Choose how replies sound.",
        Some("speech"),
    ),
    (
        Step::Thinking,
        "thinking",
        "Thinking",
        "Set the pace and thinking asides.",
        Some("thinking"),
    ),
    (
        Step::Emotions,
        "emotions",
        "Emotions",
        "Explore expressions and motion.",
        Some("emotions"),
    ),
    (
        Step::Vision,
        "vision",
        "Vision",
        "Choose how to handle attached photos.",
        Some("vision"),
    ),
    (
        Step::Screen,
        "screen",
        "Screen",
        "Save preferences without granting screen access.",
        Some("screen"),
    ),
    (
        Step::Proactivity,
        "proactivity",
        "Proactivity",
        "Plan check-ins and quiet hours.",
        Some("proactivity"),
    ),
    (
        Step::Artistry,
        "artistry",
        "Artistry",
        "Image journal (deprecated). No image service runs.",
        Some("artistry"),
    ),
    (
        Step::Memory,
        "memory",
        "Memory",
        "Choose summaries, journal context and reflection.",
        Some("memory"),
    ),
    (
        Step::Tools,
        "tools",
        "Tools",
        "Search, files and motion need separate permission.",
        Some("tools"),
    ),
    (
        Step::Finale,
        "finale",
        "Ready for the stage",
        "Review your choices before launching your companion.",
        None,
    ),
];

impl Step {
    fn info(self) -> &'static StepInfo {
        STEPS
            .iter()
            .find(|entry| entry.0 == self)
            .expect("defined setup step")
    }
}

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

#[derive(PartialEq, Eq)]
enum Edit {
    Field(usize),
    Choice(&'static str),
    Module(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileRead {
    Current,
    Loading,
    AfterWrite,
    Failed,
}

pub struct Setup {
    draft: Value,
    fields: [TextEdit; 14],
    edits: Vec<Edit>,
    profile: ProfileRead,
    ttft: TextEdit,
    appearance_expanded: bool,
    step: Step,
    all_steps: bool,
    pending: Option<Action>,
    error: Option<&'static str>,
    generation: u64,
    // A preview must never retire the receipt for a durable setup write.
    preview_generation: u64,
    account: pages::guidance::Preview,
    awareness: awareness::Preview,
    downloads: downloads::Panels,
    hearing: pages::hearing::Preview,
    speech: pages::speech::Preview,
    vessel: pages::vessel::Preview,
    suspended_picker: bool,
    tools: pages::tools::Preview,
}

impl Default for Setup {
    fn default() -> Self {
        let mut draft = OnboardingSettings::default().draft;
        // Factory hints aren't authored choices: follow the starter voice and
        // preserve any existing local transcription model until explicitly edited.
        let fields = draft.as_object_mut().expect("factory draft");
        fields.remove("ttsVoiceId");
        fields.remove("sttModel");
        Self::from_draft(draft)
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
                ("vesselDisplayModelId", _) if normalized["experienceArchetype"] == "quiet" => "",
                _ => text,
            };
            field.replace_text(text);
            field
        });
        let step = STEPS
            .iter()
            .find(|(_, id, ..)| normalized["currentStep"].as_str() == Some(*id))
            .map_or(Step::Welcome, |entry| entry.0);
        let mut setup = Self {
            draft: normalized,
            fields,
            edits: Vec::new(),
            profile: ProfileRead::Current,
            ttft: TextEdit::default(),
            appearance_expanded: false,
            step,
            all_steps: false,
            pending: None,
            error: None,
            generation: 0,
            preview_generation: 0,
            account: Default::default(),
            awareness: Default::default(),
            downloads: Default::default(),
            hearing: Default::default(),
            speech: Default::default(),
            vessel: Default::default(),
            suspended_picker: false,
            tools: Default::default(),
        };
        if !setup.visible().any(|step| step == setup.step) {
            setup.step = Step::Experience;
        }
        setup
    }

    fn enabled(&self, module: &str) -> bool {
        self.draft["modules"][module] == true
    }

    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn go(&mut self, step: Step) {
        if self.step != step {
            self.appearance_expanded = false;
            if self.step == Step::Thinking {
                self.ttft = TextEdit::default();
            }
            self.step = step;
        }
        self.all_steps = false;
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn capture_ready(&self, step: &str, scene: &str) -> bool {
        !self.busy()
            && self.profile == ProfileRead::Current
            && !self.all_steps
            && self.step.info().1 == step
            && match scene {
                "onboarding-vessel-library" => self.vessel.capture_ready(),
                "onboarding-tools-check" => self.tools.capture_ready(),
                name if name.starts_with("onboarding-screen-") => {
                    self.awareness.capture_ready(name)
                }
                _ => true,
            }
    }

    fn visible(&self) -> impl DoubleEndedIterator<Item = Step> + '_ {
        STEPS
            .iter()
            .filter(|(step, _, _, _, module)| {
                !(*step == Step::Vessel && self.draft["experienceArchetype"] == "quiet")
                    && module.is_none_or(|module| self.enabled(module))
            })
            .map(|entry| entry.0)
    }

    fn invalidate_preview(&mut self, leaving: bool) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.downloads.dismiss();
        match self.step {
            Step::Consciousness => self.account.invalidate(leaving),
            Step::Hearing => self.hearing.invalidate(leaving),
            Step::Speech => self.speech.invalidate(leaving),
            Step::Vessel | Step::Finale => self.vessel.invalidate(leaving),
            Step::Tools | Step::Vision => self.tools.invalidate(leaving),
            Step::Screen => {
                self.awareness.invalidate(leaving);
                self.tools.invalidate(leaving);
            }
            _ => {}
        }
    }

    fn remember(&mut self, edit: Edit) {
        if !self.edits.contains(&edit) {
            self.edits.push(edit);
        }
    }

    fn mark(&mut self, edit: Edit) {
        // Even a second edit to an already-dirty field retires its earlier test.
        self.invalidate_preview(false);
        // An untouched local default follows Voice. An explicit file, managed
        // selection or clear belongs to the account shown when it was edited,
        // even if Voice changes before the draft is saved or reopened.
        if edit == Edit::Field(9)
            && self.draft["sttProvider"].as_str().is_some_and(|provider| {
                anima_runtime::onboarding::hearing_engine(provider) == "whisper-local"
            })
        {
            self.remember(Edit::Choice("sttProvider"));
        }
        if edit == Edit::Field(4) {
            // A catalog pick supplies its own revision *after* changing the ID.
            // A manual ID, a fixed starter or no body cannot inherit that proof.
            self.draft["vesselDisplayModelRevision"] = Value::Null;
            self.remember(Edit::Choice("vesselDisplayModelRevision"));
            self.error = None;
        }
        self.remember(edit);
    }

    fn set(&mut self, key: &'static str, value: Value) {
        self.draft[key] = value;
        self.mark(Edit::Choice(key));
    }

    fn set_module(&mut self, key: &'static str, on: bool) {
        self.draft["modules"][key] = Value::Bool(on);
        self.mark(Edit::Module(key));
    }

    fn set_text(&mut self, index: usize, text: &str) {
        self.fields[index].replace_text(text);
        self.mark(Edit::Field(index));
    }

    fn no_vessel(&mut self) {
        self.draft["vesselDisplayModelId"] = json!("");
        self.set_text(4, "");
    }

    fn starter_vessel(&mut self) {
        self.draft
            .as_object_mut()
            .expect("normalized setup draft")
            .remove("vesselDisplayModelId");
        self.set_text(4, "");
    }

    fn reviewed_choices(&self) -> StarterReview {
        let vessel = (!self.uses_starter_vessel()).then_some(self.fields[4].text.as_str());
        StarterReview::new(&self.draft, &self.fields[5].text, vessel)
    }

    // A factory value shown in an unvisited editor isn't a user edit. Send only
    // authored changes, including deliberate clears, into the latest saved section.
    fn snapshot(&self, step: Step) -> serde_json::Map<String, Value> {
        let mut changes = serde_json::Map::new();
        changes.insert("currentStep".into(), step.info().1.into());
        for edit in &self.edits {
            match *edit {
                Edit::Field(index) => {
                    let key = FIELDS[index];
                    let text = &self.fields[index].text;
                    let remove = text.is_empty()
                        && (matches!(key, "llmProvider" | "llmModel")
                            || (key == "vesselDisplayModelId" && self.uses_starter_vessel()));
                    changes.insert(key.into(), if remove { Value::Null } else { json!(text) });
                }
                Edit::Choice(key) => {
                    changes.insert(key.into(), self.draft[key].clone());
                }
                Edit::Module(key) => {
                    changes.entry("modules").or_insert_with(|| json!({}))[key] =
                        self.draft["modules"][key].clone();
                }
            }
        }
        changes
    }

    fn uses_starter_vessel(&self) -> bool {
        self.draft["experienceArchetype"] != "quiet"
            && self.draft["vesselDisplayModelId"].is_null()
            && self.fields[4].text.is_empty()
    }

    fn path(&self) -> impl DoubleEndedIterator<Item = Step> + '_ {
        // All Steps and the review links can open an optional editor during
        // Quick Start. Include that stop while editing, then rejoin Quick Start.
        self.visible().filter(|&step| {
            self.draft["quickStart"] != true
                || step == self.step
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
    }
}

#[cfg(feature = "ui-test")]
pub(crate) fn preview_step(s: &mut State, scene: &str) {
    match scene {
        "onboarding-vessel-library" => pages::vessel::browse(s),
        "onboarding-tools-check" => pages::tools::inspect(s, Step::Tools),
        "onboarding-hearing-review" => downloads::review_whisper(s),
        name if name.starts_with("onboarding-screen-") => awareness::preview(s, name),
        _ => {}
    }
}

fn available(s: &State) -> bool {
    s.screen == Screen::Onboarding
        && s.interactive()
        && !s.setup.busy()
        && s.setup.profile == ProfileRead::Current
}

fn can_navigate(s: &State) -> bool {
    !s.window_hidden() && available(s)
}

fn current_step(s: &State, step: Step) -> bool {
    available(s) && !s.setup_completed && !s.setup.all_steps && s.setup.step == step
}

fn active(s: &State, step: Step) -> bool {
    !s.window_hidden() && current_step(s, step)
}

// A shell profile reload can outlive the wizard's own read. Neither a draft
// preference nor a previous review of access can stand in for a fresh grant.
fn awareness_active(s: &State) -> bool {
    active(s, Step::Screen) && !s.screen_profile_pending()
}

pub(crate) fn interrupt_screen(s: &mut State) {
    if active(s, Step::Screen) {
        interrupt(s);
    }
}

/// End any step-local work or consent without discarding edits or canceling a save.
pub(crate) fn interrupt(s: &mut State) {
    s.setup.suspended_picker = false;
    s.setup.invalidate_preview(true);
}

/// A native document chooser can hide its own window. Keep the request alive
/// through that hide only; leaving setup or changing profiles still retires it.
pub(crate) fn suspend(s: &mut State) {
    if current_step(s, Step::Vessel) && s.setup.vessel.choosing() {
        s.setup.suspended_picker = true;
    } else if !s.setup.suspended_picker {
        interrupt(s);
    }
}

pub(crate) fn resume(s: &mut State) {
    // The chooser result may already have arrived while the window was hidden.
    if !std::mem::take(&mut s.setup.suspended_picker) {
        refresh_profile(s);
    }
}

pub(crate) fn tools_changed(s: &mut State) {
    if s.setup.step == Step::Tools {
        interrupt(s);
    }
}

pub(crate) fn provider_changed(s: &mut State) {
    if active(s, Step::Consciousness) {
        // Validation itself can invalidate the accounts list.
        pages::guidance::provider_changed(s);
    } else {
        interrupt(s);
    }
}

pub(crate) fn restore(s: &mut State, draft: Value) {
    interrupt(s);
    let generation = s.setup.generation.wrapping_add(1);
    let preview_generation = s.setup.preview_generation;
    // Transfers belong to the open profile, not one version of the setup draft.
    let downloads = std::mem::take(&mut s.setup.downloads);
    s.setup = Setup::from_draft(draft);
    s.setup.downloads = downloads;
    s.setup.generation = generation;
    s.setup.preview_generation = preview_generation;
}

/// Reopening setup must inherit the latest profile, not the one at startup.
/// A refreshed default never becomes an edit; in-progress edits win, even clears.
pub(crate) fn refresh_profile(s: &mut State) {
    if !s.interactive() || s.screen != Screen::Onboarding {
        return;
    }
    if s.setup.busy() {
        s.setup.profile = ProfileRead::AfterWrite;
        return;
    }
    interrupt(s);
    // A profile Save survives Back. Retire any earlier read before waiting
    // for its receipt: a settings invalidation can arrive before the receipt.
    s.setup.generation = s.setup.generation.wrapping_add(1);
    if crate::settings::saving_profile(s) {
        s.setup.profile = ProfileRead::AfterWrite;
        return;
    }
    s.setup.profile = ProfileRead::Loading;
    let generation = s.setup.generation;
    s.task(
        |runtime| async move { runtime.onboarding_for_setup().await },
        move |s, result| {
            if generation != s.setup.generation
                || !s.interactive()
                || s.screen != Screen::Onboarding
            {
                return;
            }
            let Ok(mut setup) = result else {
                s.setup.profile = ProfileRead::Failed;
                return;
            };
            for (index, &key) in FIELDS[..3].iter().enumerate() {
                if s.setup.edits.contains(&Edit::Field(index)) {
                    continue;
                }
                let text = setup.draft[key].as_str().unwrap_or_default();
                if s.setup.fields[index].text != text {
                    s.setup.fields[index].replace_text(text);
                }
                s.setup.draft[key] = setup.draft[key].take();
            }
            // An unedited local provider can now resolve to a different saved
            // account. Refresh the selection, never copy its private model path.
            if !s.setup.edits.contains(&Edit::Choice("sttProvider"))
                && !s.setup.edits.contains(&Edit::Field(9))
            {
                s.setup.draft["sttProvider"] = setup.draft["sttProvider"].take();
            }
            s.setup.profile = ProfileRead::Current;
        },
    );
}

fn step_id(step: Step) -> &'static str {
    step.info().1
}

pub(crate) fn committing(s: &State) -> bool {
    s.setup.busy()
}

pub(crate) fn finish_refresh(s: &mut State) {
    s.setup.pending = None;
}

#[derive(Clone, Copy)]
enum Action {
    Go(Step),
    Leave(Screen),
    Skip,
    Launch,
}

fn perform(s: &mut State, action: Action) {
    if !can_navigate(s) {
        return;
    }
    // The old page stays mounted while saving, including after a rejected save.
    interrupt(s);
    if s.setup_completed {
        if let Action::Go(step) = action {
            s.setup.go(step);
        }
        return;
    }
    let target = if let Action::Go(step) = action {
        step
    } else {
        s.setup.step
    };
    let changes = s.setup.snapshot(target);
    let launch = matches!(action, Action::Launch).then(|| {
        (
            s.setup.draft["personaCardId"]
                .as_str()
                .unwrap_or("default")
                .to_owned(),
            s.setup.fields[3].text.to_string(),
            s.setup.reviewed_choices(),
        )
    });
    s.setup.pending = Some(action);
    s.setup.error = None;
    s.setup.all_steps = false;
    s.setup.generation = s.setup.generation.wrapping_add(1);
    let generation = s.setup.generation;
    s.task(move |runtime| async move {
        runtime.save_onboarding_draft(changes).await.map_err(|_| OnboardingError::Store)?;
        if let Some((starter, name, review)) = launch {
            match runtime.commit_reviewed_starter(&starter, &name, review).await {
                Err(OnboardingError::ReviewChanged) => {
                    let saved = runtime.onboarding_for_setup().await.map_err(|_| OnboardingError::Store)?;
                    return Ok(Some(saved.draft));
                }
                other => { other?; }
            }
        } else if matches!(action, Action::Skip) {
            runtime.skip_onboarding().await?;
        }
        Ok::<_, OnboardingError>(None)
    }, move |s, result| {
        if s.setup.generation != generation { return; }
        if let Ok(Some(draft)) = result {
            // Finale has no editable fields. The latest sanitized draft must be
            // reviewed explicitly; never apply another selection on this press.
            restore(s, draft);
            s.setup.error = Some("Your saved choices changed. Review them again before launching.");
            if !s.interactive() {
                s.recover_setup_write();
            }
            return;
        }
        if let Err(error) = result {
            s.setup.pending = None;
            s.setup.error = Some(match error {
                OnboardingError::UnknownVessel => {
                    s.setup.go(Step::Vessel);
                    if s.setup.draft["vesselDisplayModelRevision"].is_string() {
                        "That model changed or was removed. Browse the catalog again or choose no model."
                    } else {
                        "Enter a known catalog ID, not a file path. Choose a model file with “Import local model” or continue without a body."
                    }
                }
                OnboardingError::InvalidReasoning => {
                    s.setup.go(Step::Consciousness);
                    "This reasoning provider is unavailable. Choose another before launching."
                }
                OnboardingError::InvalidVision => {
                    s.setup.go(Step::Vision);
                    "This image provider is unavailable. Choose another before launching."
                }
                OnboardingError::InvalidHearing if s.setup.enabled("hearing") => {
                    s.setup.go(Step::Hearing);
                    "Check your transcription provider and model before launching."
                }
                OnboardingError::InvalidSpeech if s.setup.enabled("speech") => {
                    s.setup.go(Step::Speech);
                    if s.setup.draft["ttsRate"].is_null() && s.setup.draft["ttsPitch"].is_null() {
                        "Check your speech provider and model."
                    } else {
                        "Check your speech provider and model. Choose Clear adjustments to remove rate or pitch overrides."
                    }
                }
                OnboardingError::InvalidHearing | OnboardingError::InvalidSpeech => {
                    s.setup.go(Step::Experience);
                    if matches!(error, OnboardingError::InvalidHearing) {
                        "Include Hearing and check your transcription provider and model."
                    } else {
                        "Include Speech and check your provider, model, rate and pitch."
                    }
                }
                OnboardingError::Busy if matches!(action, Action::Launch) => "The profile is busy. Wait a moment and try again.",
                _ => match action {
                    Action::Launch => "Could not create your companion. Please try again.",
                    Action::Skip => "Could not save your setup choice. Please try again.",
                    _ => "Could not save your setup. Your choices are still here. Please try again.",
                },
            });
            if !s.interactive() {
                s.recover_setup_write();
            } else if s.setup.profile == ProfileRead::AfterWrite {
                refresh_profile(s);
            }
            return;
        }
        // The settings layer can normalize an authored legacy name or biography.
        let refresh = s.setup.profile == ProfileRead::AfterWrite
            || s.setup.edits.iter().any(|edit| matches!(edit, Edit::Field(0..=2)));
        if s.setup.edits.contains(&Edit::Field(9)) {
            // An explicit clear must stay distinct from an inherited model on revisit.
            s.setup.draft["sttModel"] = json!(s.setup.fields[9].text);
        }
        s.setup.edits.clear();
        if s.interactive() && matches!(action, Action::Launch | Action::Skip) {
            // Keep actions disabled until the shell has the committed identity.
            s.setup.ttft = TextEdit::default();
            s.setup.appearance_expanded = false;
            s.finish_setup();
            return;
        }
        s.setup.pending = None;
        if s.interactive() && s.screen == Screen::Onboarding {
            match action {
                Action::Go(step) => {
                    s.setup.go(step);
                    if refresh {
                        refresh_profile(s);
                    }
                }
                Action::Leave(screen) => s.navigate(screen),
                Action::Skip | Action::Launch => unreachable!(),
            }
        }
    });
}

fn start(s: &mut State, quick: bool) {
    if !active(s, Step::Welcome) {
        return;
    }
    s.setup.set("quickStart", Value::Bool(quick));
    perform(
        s,
        Action::Go(if quick {
            Step::Consciousness
        } else {
            Step::Triage
        }),
    );
}

fn needs_local_choice(s: &State) -> bool {
    !s.setup_completed && s.setup.draft["architecture"] == "cloud"
}

fn next(s: &mut State) {
    if s.setup.step == Step::Triage && needs_local_choice(s) {
        return;
    }
    let target = s
        .setup
        .path()
        .skip_while(|step| *step != s.setup.step)
        .nth(1);
    if let Some(step) = target {
        perform(s, Action::Go(step));
    }
}

pub(crate) fn back(s: &mut State) -> bool {
    if s.setup.busy() {
        return true;
    }
    if s.setup.profile != ProfileRead::Current {
        return !s.can_leave_setup();
    }
    if s.setup.all_steps {
        interrupt(s);
        s.setup.all_steps = false;
        return true;
    }
    let target = s
        .setup
        .path()
        .rev()
        .skip_while(|step| *step != s.setup.step)
        .nth(1);
    if let Some(step) = target {
        perform(s, Action::Go(step));
        return true;
    }
    false
}

fn choose_archetype(s: &mut State, id: &'static str) {
    if !active(s, Step::Experience) {
        return;
    }
    s.setup.set("experienceArchetype", json!(id));
    let preset = onboarding_module_preset(id);
    for (_, _, _, _, module) in STEPS {
        if let Some(key) = module {
            s.setup.set_module(key, preset[key] == true);
        }
    }
    if id == "quiet" {
        s.setup.no_vessel();
    } else if s.setup.fields[4].text.is_empty() {
        s.setup.set_text(4, "preset-live2d-2");
    }
    let observing = matches!(id, "copilot" | "roommate" | "swiss-army");
    s.setup.set("screenWatcherEnabled", Value::Bool(observing));
    s.setup.set("heartbeatsEnabled", Value::Bool(observing));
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
    let changed = move |s: &mut State, _: &mut rune::Tx| {
        // Clearing an edited ID is an explicit opt-out, regardless of whether
        // this page originally inherited its starter or restored a fixed ID.
        if index == 4 && s.setup.fields[index].text.is_empty() {
            s.setup.draft["vesselDisplayModelId"] = json!("");
        }
        s.setup.mark(Edit::Field(index));
    };
    let value = &s.setup.fields[index];
    if s.setup_completed {
        // An inert document editor cannot scroll. Let the review itself scroll
        // through the whole value, including long biographies and prompts.
        let text = if value.text.is_empty() {
            "Not set"
        } else {
            value.text.as_str()
        };
        col()
            .key(key)
            .role("group")
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .child(theme::title(&s.theme, label))
            .child(theme::hint(&s.theme, text).wrap_anywhere())
    } else if matches!(index, 1 | 2) {
        let lines = if index == 1 { 3 } else { 2 };
        theme::area_changed(&s.theme, key, label, value, editor(index), lines, changed)
    } else {
        theme::field_changed(&s.theme, key, label, value, editor(index), changed)
    }
}

fn choice(s: &State, key: &str, label: &str, field: &'static str, value: &'static str) -> El {
    let selected = if field == "personaCardId" {
        companion_name(s.setup.draft[field].as_str().unwrap_or_default()) == companion_name(value)
    } else {
        s.setup.draft[field] == value
    };
    let step = s.setup.step;
    let press = move |s: &mut State| {
        if active(s, step) {
            // Re-selecting the displayed default confirms it without clearing
            // its model, including when a retired saved route blocked Launch.
            if s.setup.draft[field] != value {
                match field {
                    "sttProvider" => {
                        s.setup.set_text(9, "");
                    }
                    "ttsProvider" => {
                        // Neither private local IDs nor account-specific choices
                        // are valid inputs for a different provider or account.
                        s.setup.set_text(7, "");
                        s.setup.set_text(8, "");
                        for key in ["ttsRate", "ttsPitch"] {
                            if !s.setup.draft[key].is_null() {
                                s.setup.set(key, Value::Null);
                            }
                        }
                    }
                    _ => {}
                }
            }
            s.setup.set(field, json!(value));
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
    let step = s.setup.step;
    theme::button(
        &s.theme,
        key,
        &format!("{label}: {}", if on { "On" } else { "Off" }),
        move |s| {
            if active(s, step) {
                let on = s.setup.draft[field] == true;
                s.setup.set(field, Value::Bool(!on));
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

fn greeting(s: &State) -> El {
    let setup = &s.setup;
    let starter = setup.draft["personaCardId"].as_str().unwrap_or_default();
    // A malformed legacy name has no editable value, unlike an explicit blank.
    let name = if setup.draft["userName"].is_string() || setup.edits.contains(&Edit::Field(0)) {
        setup.fields[0].text.as_str()
    } else {
        "Richy"
    };
    let text = anima_runtime::onboarding::starter_greeting(starter, name);
    let card = col()
        .key("setup-greeting")
        .role("group")
        .w_full()
        .min_w(0.0)
        .padding(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(s.theme.subtle)
        .child(theme::title(&s.theme, "Opening dialogue preview").key("setup-greeting-title"))
        .child(
            theme::hint(&s.theme, &text)
                .wrap_anywhere()
                .key("setup-greeting-text"),
        );
    let frame = col().key("setup-greeting-frame").w_full().min_w(0.0);
    if setup.step == Step::Finale && !s.mobile {
        frame.padding(24.0).child(card)
    } else {
        frame.py(8.0).child(card)
    }
}

fn storage_choice(s: &State) -> El {
    let choose = needs_local_choice(s);
    let label = if choose {
        "Use local storage"
    } else {
        "Local storage selected"
    };
    let help = if choose {
        "Cloud sync is unavailable. Choose local storage to continue, or inspect a backup before deciding."
    } else {
        "Your setup stays on this device. Cloud providers can still receive what you send."
    };
    col()
        .key("setup-storage")
        .role("group")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(choice(s, "setup-local", label, "architecture", "local").description(help))
        .child(theme::hint(&s.theme, help))
}

fn shortcut(s: &State, step: Step, position: Option<usize>) -> El {
    let (_, id, label, help, _) = *step.info();
    let selected = s.setup.step == step;
    let prefix = if position.is_some() { "near" } else { "jump" };
    let key = format!("setup-{prefix}-{id}");
    let number = position.map(|n| n.to_string());
    let text = number.as_deref().unwrap_or(label);
    let press = move |s: &mut State| perform(s, Action::Go(step));
    let button = if selected {
        theme::primary(&s.theme, &key, text, press)
    } else {
        theme::button(&s.theme, &key, text, press)
    };
    let button = button.description(help).selected(selected);
    if let Some(n) = number {
        button.label(format!("Step {n}: {label}"))
    } else {
        button
    }
}

fn progress(s: &State) -> El {
    let t = &s.theme;
    let mut path = s.setup.path();
    let index = path
        .position(|step| step == s.setup.step)
        .expect("current setup step is reachable");
    let total = index + 1 + path.count();
    let (_, _, label, help, _) = *s.setup.step.info();
    let heading = format!("Step {} of {total} · {label}", index + 1);
    let mut progress = col()
        .key("setup-progress-group")
        .w_full()
        .gap(8.0)
        .child(
            theme::title(t, &heading)
                .key("setup-progress")
                .label(heading),
        )
        .child(theme::hint(t, help).key("setup-subtitle"));
    if !s.setup.busy() && !s.setup.all_steps {
        let mut nearby = row()
            .key("setup-nearby-steps")
            .w_full()
            .flex_wrap()
            .gap(4.0);
        let start = index.saturating_sub(2).min(total.saturating_sub(5));
        for (position, step) in s.setup.path().enumerate().skip(start).take(5) {
            nearby = nearby.child(shortcut(s, step, Some(position + 1)));
        }
        progress = progress.child(nearby);
    }
    if !s.setup.busy() {
        let mut actions = row().key("setup-navigation").w_full().flex_wrap().gap(8.0);
        if index > 0 && !s.setup.all_steps {
            actions = actions.child(
                theme::button(t, "setup-previous-step", "‹", |s| {
                    back(s);
                })
                .label("Previous step"),
            );
        }
        actions = actions.child(
            theme::button(
                t,
                "setup-all-steps",
                if s.setup.all_steps {
                    "Back to setup"
                } else {
                    "All Onboarding Steps"
                },
                |s| {
                    if can_navigate(s) {
                        interrupt(s);
                        s.setup.all_steps = !s.setup.all_steps;
                    }
                },
            )
            .expanded(s.setup.all_steps),
        );
        if index + 1 < total && !s.setup.all_steps {
            actions = actions.child(
                theme::button(t, "setup-next-step", "›", next)
                    .label("Next step")
                    .disabled(s.setup.step == Step::Triage && needs_local_choice(s)),
            );
        }
        progress = progress.child(actions);
    }
    progress
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = cx.safe_area();
    let compact = cx.window_size().0 - left - right < 560.0;
    let mut header = row().w_full().center_y().gap(8.0).child(
        theme::title(
            t,
            if compact || s.mobile {
                "Companion setup"
            } else {
                "Anima Companion Setup"
            },
        )
        .grow(1.0)
        .min_w(0.0)
        .shrink(),
    );
    if let Some(action) = s.setup.pending {
        header = header.child(
            theme::hint(
                t,
                match action {
                    Action::Launch => "Launching your companion…",
                    Action::Skip => "Saving setup for later…",
                    _ => "Saving your choices…",
                },
            )
            .key("setup-saving")
            .role("status")
            .min_w(0.0)
            .shrink(),
        );
    } else if s.setup_completed && s.can_leave_setup() {
        header = header.child(
            theme::button(t, "setup-close-review", "Close", State::back)
                .description("Close setup review and return to Settings."),
        );
    } else if s.ready() && !s.setup_completed && s.setup.profile == ProfileRead::Current {
        header = header.child(
            theme::button(t, "setup-skip", "Setup Later", |s| perform(s, Action::Skip))
                .description(
                    "Close setup and save your draft for later. Reopen it in Settings → Setup.",
                ),
        );
    }
    let mut main = col()
        .key("setup-panel")
        .w_full()
        .min_w(0.0)
        .gap(16.0)
        .padding(if compact { 16.0 } else { 24.0 })
        .radius(24.0)
        .fill(t.surface);
    let refreshing = !s.setup.busy() && s.setup.profile != ProfileRead::Current;
    if refreshing {
        if s.setup.profile == ProfileRead::Failed {
            main = main
                .child(
                    theme::hint(
                        t,
                        "Could not refresh your profile. Retry before continuing.",
                    )
                    .key("setup-profile-error")
                    .role("alert"),
                )
                .child(theme::button(
                    t,
                    "setup-retry-profile",
                    "Retry",
                    refresh_profile,
                ));
        } else if s.setup.profile == ProfileRead::AfterWrite {
            main = main.child(
                theme::hint(t, "Saving your profile…")
                    .key("setup-await-profile-save")
                    .role("status"),
            );
        } else {
            main = main.child(theme::hint(t, "Refreshing your profile…").role("status"));
        }
        if s.can_leave_setup() && !s.setup_completed {
            main = main.child(theme::button(t, "setup-back", "Back", State::back));
        }
    } else if s.setup.all_steps {
        main = main.child(
            theme::title(
                t,
                &format!("All Onboarding Steps ({})", s.setup.visible().count()),
            )
            .key("setup-picker")
            .on_mount(|_: &mut State, tx| tx.scroll_to_y("setup-scroll", 0.0)),
        );
        for step in s.setup.visible() {
            main = main.child(
                col()
                    .w_full()
                    .gap(4.0)
                    .child(shortcut(s, step, None))
                    .child(theme::hint(t, step.info().3)),
            );
        }
    } else {
        let mut content = pages::content(s);
        if !s.setup_completed {
            content = match s.setup.step {
                Step::Triage => content.child(storage_choice(s)),
                Step::Emotions => content.child(theme::hint(t, "Your choices are saved in the setup draft as you change steps. These examples do not change it.").key("setup-expression-draft")),
                Step::Artistry => content.child(theme::hint(t, "You can continue without setting up image generation.").key("setup-module-unavailable")),
                _ => content,
            };
        }
        let content = content.on_mount(|_: &mut State, tx| tx.scroll_to_y("setup-scroll", 0.0));
        main = main.child(if s.setup.busy() || s.setup_completed {
            content.disabled(true).inert()
        } else {
            content
        });
    }
    let mut body = col().w_full().min_w(0.0).gap(16.0);
    if !refreshing {
        body = body.child(progress(s));
        if s.setup_completed {
            body = body.child(theme::hint(t, "Read-only · Setup is complete. Make changes in Settings or the character library.").role("status"));
        }
    }
    if !refreshing && let Some(error) = s.setup.error {
        body = body.child(
            theme::hint(t, error)
                .key("setup-error")
                .role("alert")
                .on_mount(|_: &mut State, tx| tx.scroll_into_view("setup-error")),
        );
    }
    body = body.child(main);
    if let Some(action) = s.setup.pending {
        let label = match action {
            Action::Launch => "Launching…",
            Action::Skip => "Saving for later…",
            _ => "Continue",
        };
        body = body.child(
            theme::primary(t, "setup-pending-action", label, move |s| {
                perform(s, action)
            })
            .disabled(true),
        );
    } else if !refreshing && s.ready() && !s.setup.all_steps {
        let mut footer = row().key("setup-footer").w_full().flex_wrap().gap(8.0);
        if s.setup.step != Step::Welcome || s.can_leave_setup() {
            footer = footer.child(theme::button(t, "setup-back", "Back", |s| {
                if !back(s) && s.can_leave_setup() {
                    s.back();
                }
            }));
        }
        let forward = match s.setup.step {
            Step::Finale if s.setup_completed => {
                theme::primary(t, "setup-finish-review", "Close review", State::back)
            }
            Step::Finale if needs_local_choice(s) => {
                theme::primary(t, "setup-launch", "Choose storage", |s| {
                    perform(s, Action::Go(Step::Triage))
                })
            }
            Step::Finale => {
                let generation = s.setup.preview_generation;
                footer = footer.key(format!("setup-launch-review-{generation}"));
                theme::primary(t, "setup-launch", "Launch Anima Stage", move |s| {
                    if active(s, Step::Finale) && s.setup.preview_generation == generation {
                        perform(s, Action::Launch);
                    }
                })
            }
            Step::Triage if !s.setup_completed => {
                let choose = needs_local_choice(s);
                theme::primary(
                    t,
                    "setup-next",
                    if choose {
                        "Continue"
                    } else {
                        "Continue locally"
                    },
                    next,
                )
                .disabled(choose)
            }
            _ => theme::primary(t, "setup-next", "Continue", next),
        };
        body = body.child(footer.child(forward));
    }
    let frame = col()
        .w_full()
        .max_w(720.0)
        .h_full()
        .gap(16.0)
        .child(header)
        .child(
            col()
                .key("setup-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        );
    el().key("setup-root")
        .role("main")
        .label("Companion setup")
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(
            col()
                .pin(
                    Some(left),
                    Some(top),
                    Some(right),
                    Some(bottom.max(cx.keyboard_inset())),
                )
                .items_center()
                .padding(if compact { 12.0 } else { 32.0 })
                .child(frame),
        )
}
