// SPDX-License-Identifier: MIT
//! Profile-local V3 setup, with one durable commit for the companion and choices.

use anima_core::cards::{
    AiriDreamState, AiriExtension, AiriHeartbeat, AiriHeartbeatContextOptions,
    AiriHeartbeatSchedule, AiriLifetimeMemory, AiriScreenWatching, AiriScreenWatchingDeliveryMode,
    AiriScreenWatchingVlmTier, AiriShortTermMemory, AiriTextJournal,
};
use anima_core::settings::{
    CardsSettings, ChatProviderSettings, ConsciousnessSettings, GeneralSettings, HearingSettings,
    OnboardingSettings, SettingsSection, SettingsStore, SpeechSettings, ThemeSettings,
    UserProfileSettings, VisionSettings,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

mod selection;
mod starters;
pub use selection::{
    hearing_engine, pacing_preset_for_ttft, speech_engine, SetupHearing, SetupSpeech,
    SETUP_SPEECH_SAMPLE,
};
pub(crate) use selection::{valid_tts_pitch, valid_tts_rate};
use starters::{Starter, STARTERS};

/// The persisted V3 routing decision; an unreadable section is an error instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingState {
    /// No explicit completion or setup-later choice has been committed.
    Required,
    /// The starter commit completed.
    Completed,
    /// The user explicitly chose to set up later, without completing setup.
    Skipped,
}

/// A setup failure safe to display without storage details or provider secrets.
#[derive(Debug, thiserror::Error)]
pub enum OnboardingError {
    /// The profile is closed or its worker could not complete the operation.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
    /// Setup data could not be read, validated or committed; retry retains it.
    #[error("Could not save your setup. Please try again.")]
    Store,
    /// SQLite could not acquire the lock needed to commit this starter.
    #[error("The profile is busy. Wait a moment and try again.")]
    Busy,
    /// Completed setup has no valid active companion; do not create another one.
    #[error("Your selected companion is unavailable. Choose a companion in the library.")]
    MissingActiveCard,
    /// A retired chat route requires an explicit replacement before launch.
    #[error("Choose an available provider in Reasoning engine.")]
    InvalidReasoning,
    /// The chosen image account cannot be used in this version.
    #[error("Choose an available image provider in Vision.")]
    InvalidVision,
    /// A malformed speech selection cannot safely be applied to this profile.
    #[error("Review the provider, model, voice, rate and pitch in Speech.")]
    InvalidSpeech,
    /// A malformed transcription selection must not fall back to a sibling.
    #[error("Review the provider and model in Hearing.")]
    InvalidHearing,
    /// The user-supplied vessel is not an entry in this profile's catalog.
    #[error(
        "Choose a catalog ID in Physical vessel, import a local model or continue without a body."
    )]
    UnknownVessel,
    /// Another editor replaced a reviewed choice before the writer took the gate.
    #[error("Your saved choices changed. Review them again before launching.")]
    ReviewChanged,
}

/// The wizard's displayed choices, not a source of card content or tool authority.
/// A preset and a catalog selection can share an ID; only the latter has a revision.
pub struct StarterReview {
    archetype: String,
    cloud: bool,
    reasoning: String,
    hearing_provider: Option<String>,
    hearing_model: Option<String>,
    speech_provider: Option<String>,
    modules: [bool; 9],
    check_ins: Option<f64>,
    screen: Option<(f64, String, Option<AiriScreenWatchingVlmTier>)>,
    vessel: Option<String>,
    revision: Option<String>,
    interests: Option<[bool; 3]>,
}

impl StarterReview {
    /// Capture the disclosed routes, vessel and interests. The edited reasoning
    /// and vessel fields live outside the projected draft. `None` follows the
    /// starter; `Some("")` explicitly opts out of a vessel.
    pub fn new(draft: &Value, reasoning: &str, vessel: Option<&str>) -> Self {
        Self {
            archetype: draft["experienceArchetype"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            cloud: draft["architecture"] == "cloud",
            reasoning: reasoning.to_owned(),
            hearing_provider: draft["sttProvider"].as_str().map(str::to_owned),
            hearing_model: draft["sttModel"].as_str().map(str::to_owned),
            speech_provider: draft["ttsProvider"].as_str().map(str::to_owned),
            modules: Self::modules(draft),
            check_ins: Self::check_ins(draft),
            screen: Self::screen(draft)
                .map(|(interval, mode, tier)| (interval, mode.to_owned(), tier)),
            vessel: vessel.map(str::to_owned),
            revision: draft["vesselDisplayModelRevision"]
                .as_str()
                .map(str::to_owned),
            interests: Self::interests(draft),
        }
    }

    // Match the setup switches, not unrecognized extension data in `modules`.
    // The tools switch is part of the optional interest selection below.
    fn modules(draft: &Value) -> [bool; 9] {
        [
            "hearing",
            "speech",
            "thinking",
            "emotions",
            "memory",
            "vision",
            "screen",
            "proactivity",
            "artistry",
        ]
        .map(|module| module_enabled(draft, module))
    }

    fn check_ins(draft: &Value) -> Option<f64> {
        (module_enabled(draft, "proactivity") && draft["heartbeatsEnabled"] == true)
            .then(|| draft_number(draft, "heartbeatsInterval"))
    }

    fn screen(draft: &Value) -> Option<(f64, &str, Option<AiriScreenWatchingVlmTier>)> {
        (module_enabled(draft, "screen") && draft["screenWatcherEnabled"] == true).then(|| {
            (
                draft_number(draft, "screenWatcherInterval"),
                draft["screenWatcherMode"]
                    .as_str()
                    .unwrap_or_default()
                    .trim(),
                screen_tier(draft),
            )
        })
    }

    fn interests(draft: &Value) -> Option<[bool; 3]> {
        module_enabled(draft, "tools").then(|| {
            [
                "mcpWebSearchEnabled",
                "mcpFilesystemEnabled",
                "toolMotionGeneratorEnabled",
            ]
            .map(|field| draft[field] == true)
        })
    }

    fn matches(&self, draft: &Value, authored: &Value, starter: &Starter, name: &str) -> bool {
        let current = Starter::selected(draft["personaCardId"].as_str().unwrap_or_default());
        current.id == starter.id
            && draft["companionName"].as_str().unwrap_or_default().trim() == name.trim()
            && self.interests == Self::interests(draft)
            && self.archetype == draft["experienceArchetype"].as_str().unwrap_or_default()
            && self.cloud == (draft["architecture"] == "cloud")
            && self.reasoning == draft["llmProvider"].as_str().unwrap_or_default()
            && self.hearing_provider.as_deref() == draft["sttProvider"].as_str()
            && self.hearing_model.as_deref() == authored["sttModel"].as_str()
            && self.speech_provider.as_deref() == draft["ttsProvider"].as_str()
            && self.modules == Self::modules(draft)
            && self.check_ins == Self::check_ins(draft)
            && self
                .screen
                .as_ref()
                .map(|(interval, mode, tier)| (*interval, mode.as_str(), *tier))
                == Self::screen(draft)
            && (self.archetype == "quiet"
                || (self.vessel.as_deref() == draft["vesselDisplayModelId"].as_str()
                    && self.revision.as_deref() == draft["vesselDisplayModelRevision"].as_str()))
    }
}

impl crate::RuntimeHandle {
    /// Read the actual V3 flags, failing closed on malformed or unreadable data.
    ///
    /// An absent section is a new setup. Legacy flags and the presence of cards
    /// are not substitutes for an explicit V3 completion or dismissal.
    pub async fn onboarding_state(&self) -> Result<OnboardingState, OnboardingError> {
        self.read(|services| {
            let (state, _) = load_onboarding(&services.core.settings())?;
            Ok(if state.completed {
                OnboardingState::Completed
            } else if state.skipped {
                OnboardingState::Skipped
            } else {
                OnboardingState::Required
            })
        })
        .await
    }

    /// Read the sanitized wizard with existing profile text in untouched fields.
    /// The inherited values are for display, not edits to the draft or profile.
    pub async fn onboarding_for_setup(
        &self,
    ) -> Result<OnboardingSettings, crate::settings::SettingsError> {
        self.read(|services| {
            use crate::settings::{section_for_setup, SettingsError};

            let store = services.core.settings();
            let (mut setup, stored) =
                load_onboarding(&store).map_err(|_| SettingsError::Storage)?;
            crate::settings::project_onboarding(&mut setup, &stored);
            let authored = &stored["onboarding/v3-draft"];
            if !setup.completed && implicit_hearing_provider(&setup.draft, authored) {
                // A malformed optional selector must not block startup or a
                // repair in Voice. Launch still validates the original row.
                match section_for_setup::<HearingSettings>(&store) {
                    Ok(saved) => selection::inherit_local_account(&mut setup.draft, saved.as_ref()),
                    Err(SettingsError::Invalid) => {}
                    Err(error) => return Err(error),
                }
            }
            let missing = |key: &str| !authored[key].is_string();
            if ["userName", "userDescription", "userPrompt"]
                .into_iter()
                .any(missing)
            {
                // A malformed profile can still be repaired in Settings. A
                // failed read must not offer defaults over potentially valid text.
                let profile = match section_for_setup::<UserProfileSettings>(&store) {
                    Ok(Some(profile)) => profile,
                    Ok(None) | Err(SettingsError::Invalid) => return Ok(setup),
                    Err(error) => return Err(error),
                };
                for (key, text) in [
                    ("userName", profile.name),
                    ("userDescription", profile.description),
                    ("userPrompt", profile.prompt),
                ] {
                    if missing(key) {
                        setup.draft[key] = Value::String(text);
                    }
                }
            }
            Ok(setup)
        })
        .await
    }

    /// Commit the selected starter, active identity, provider and preferences.
    ///
    /// The trusted starter catalog supplies the persona and an empty tool
    /// allowlist. The saved wizard draft supplies user-authored choices only;
    /// it cannot supply a card document or grant tools. Blank names use the
    /// starter's name, and an unknown starter uses the existing ReLU fallback.
    ///
    /// Every write lands in one SQLite transaction, including preferences that
    /// the old UI saved independently. A failed preference cannot strand a
    /// completed flag or create another companion on retry. Repeated or
    /// concurrent successful launches return the existing active card id.
    pub async fn commit_starter(
        &self,
        starter_id: &str,
        name: &str,
    ) -> Result<String, OnboardingError> {
        self.commit_selection(starter_id, name, None).await
    }

    /// Commit only if the wizard still describes the saved companion, provider
    /// routes, vessel and tool interests. A conflict requires a fresh review.
    pub async fn commit_reviewed_starter(
        &self,
        starter_id: &str,
        name: &str,
        review: StarterReview,
    ) -> Result<String, OnboardingError> {
        self.commit_selection(starter_id, name, Some(review)).await
    }

    async fn commit_selection(
        &self,
        starter_id: &str,
        name: &str,
        review: Option<StarterReview>,
    ) -> Result<String, OnboardingError> {
        let starter = Starter::selected(starter_id);
        let name = name.to_owned();
        self.write(move |services| {
            let store = services.core.settings();
            let (mut onboarding, authored) = load_onboarding(&store)?;
            if onboarding.completed {
                let cards: CardsSettings = store
                    .load_section()
                    .map_err(|_| OnboardingError::Store)?;
                if cards.active_card_id.trim().is_empty() {
                    return Err(OnboardingError::MissingActiveCard);
                }
                let exists = services.core.db.with_connection(|connection| {
                    Ok(connection.query_row(
                        "SELECT EXISTS(SELECT 1 FROM cards WHERE id = ?1)",
                        [&cards.active_card_id],
                        |row| row.get::<_, bool>(0),
                    )?)
                }).map_err(|_| OnboardingError::Store)?;
                return if exists {
                    Ok(cards.active_card_id)
                } else {
                    Err(OnboardingError::MissingActiveCard)
                };
            }

            let authored = &authored["onboarding/v3-draft"];
            let saved_hearing = if draft_text(&onboarding.draft, "sttProvider").is_some() {
                crate::settings::saved_section::<HearingSettings>(&store)
                    .map_err(|_| OnboardingError::Store)?
            } else {
                None
            };
            if implicit_hearing_provider(&onboarding.draft, authored) {
                selection::inherit_local_account(&mut onboarding.draft, saved_hearing.as_ref());
            }
            if review.is_some_and(|review| !review.matches(&onboarding.draft, authored, starter, &name)) {
                return Err(OnboardingError::ReviewChanged);
            }
            let name = if name.trim().is_empty() {
                starter.name
            } else {
                name.trim()
            };
            // A resumed Quick Start can skip Profile entirely. Use the same
            // person for the greeting as for chat, without authoring a new
            // setup preference or treating an explicitly blank name as absent.
            if !authored["userName"].is_string() {
                if let Some(profile) = crate::settings::saved_section::<UserProfileSettings>(&store)
                    .map_err(|_| OnboardingError::Store)?
                {
                    onboarding.draft["userName"] = Value::String(profile.name);
                }
            }
            let draft = &onboarding.draft;
            let provider = selection::initial_provider(&services.core.db, draft, cfg!(target_os = "ios"))?;
            validate_routes(&services.core, &store, draft, authored, &provider, saved_hearing.as_ref())?;
            let model = draft
                .get("llmModel")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let vessel = selected_vessel(services, draft, starter)?;
            let document = starter_document(starter, name, draft, &provider, model, vessel)?;
            let document = serde_json::to_string(&document)
                .map_err(|_| OnboardingError::Store)?;
            let id = anima_core::new_card_id();

            // Merge and validate with the shared settings policy before taking
            // the DB mutex. No repo or SettingsStore call runs inside the tx.
            let mut sections = Vec::with_capacity(10);
            stage::<CardsSettings>(&store, json!({"activeCardId": &id}), &mut sections)?;
            stage::<ChatProviderSettings>(
                &store,
                json!({"activeProvider": &provider, "activeModel": model}),
                &mut sections,
            )?;
            stage::<ConsciousnessSettings>(
                &store,
                json!({"activeProvider": &provider, "activeModel": model, "activeCustomModel": ""}),
                &mut sections,
            )?;
            stage_preferences(&store, draft, authored, starter, saved_hearing.as_ref(), &mut sections)?;
            stage::<OnboardingSettings>(
                &store,
                json!({"onboarding/v3-completed": true, "onboarding/v3-skipped": false}),
                &mut sections,
            )?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| OnboardingError::Store)?
                .as_millis() as i64;
            services
                .core
                .db
                .with_connection(|connection| {
                    // Same rollback and stale-stamp guards as the store's
                    // create_card_and_set_setting, extended to all chosen rows.
                    let transaction = connection.unchecked_transaction()?;
                    let inserted = transaction.execute(
                        "INSERT INTO cards (id, name, document, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?4)",
                        params![id, name, document, now],
                    )?;
                    anyhow::ensure!(inserted == 1, "starter card was not inserted");
                    for (key, value) in &sections {
                        let affected = transaction.execute(
                            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
                             WHERE excluded.updated_at >= settings.updated_at",
                            params![key, value, now],
                        )?;
                        anyhow::ensure!(affected == 1, "setup settings write was not applied");
                    }
                    transaction.commit()?;
                    Ok(())
                })
                .map_err(|error| match error.downcast_ref::<rusqlite::Error>() {
                    Some(rusqlite::Error::SqliteFailure(failure, _))
                        if failure.code == rusqlite::ErrorCode::DatabaseBusy => OnboardingError::Busy,
                    _ => OnboardingError::Store,
                })?;
            for (key, _) in sections {
                services.voice.invalidate_settings(key);
                store.notify_changed(key);
            }
            services.publish(crate::AppEvent::CardsChanged);
            Ok(id)
        })
        .await
    }

    /// Persist only the explicit setup-later choice, preserving draft and flags.
    ///
    /// Skipping never creates a companion, applies preferences or marks setup
    /// completed. Storage failures remain errors so the choice can be retried.
    pub async fn skip_onboarding(&self) -> Result<(), OnboardingError> {
        self.write(|services| {
            let store = services.core.settings();
            let (onboarding, _) = load_onboarding(&store)?;
            if onboarding.skipped {
                return Ok(());
            }
            let merged = crate::settings::merged_section::<OnboardingSettings>(
                &store,
                json!({"onboarding/v3-skipped": true}),
            )
            .map_err(|_| OnboardingError::Store)?;
            store
                .save(OnboardingSettings::KEY, &merged)
                .map_err(|_| OnboardingError::Store)
        })
        .await
    }
}

fn load_onboarding(store: &SettingsStore) -> Result<(OnboardingSettings, Value), OnboardingError> {
    match store
        .load_opt::<Value>(OnboardingSettings::KEY)
        .map_err(|_| OnboardingError::Store)?
    {
        None => Ok((OnboardingSettings::default(), Value::Null)),
        Some(value) if value.is_object() => {
            let parsed =
                OnboardingSettings::deserialize(&value).map_err(|_| OnboardingError::Store)?;
            Ok((parsed, value))
        }
        Some(_) => Err(OnboardingError::Store),
    }
}

fn stage<S: crate::settings::PublicSection>(
    store: &SettingsStore,
    patch: Value,
    sections: &mut Vec<(&'static str, String)>,
) -> Result<(), OnboardingError> {
    let value =
        crate::settings::merged_section::<S>(store, patch).map_err(|_| OnboardingError::Store)?;
    sections.push((
        S::KEY,
        serde_json::to_string(&value).map_err(|_| OnboardingError::Store)?,
    ));
    Ok(())
}

fn draft_text<'a>(draft: &'a Value, key: &str) -> Option<&'a str> {
    draft
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn implicit_hearing_provider(draft: &Value, authored: &Value) -> bool {
    draft["sttProvider"] == "whisper-local"
        && draft_text(authored, "sttProvider").is_none()
        && draft_text(authored, "hearingProvider").is_none()
}

fn validate_routes(
    core: &anima_core::AppCore,
    store: &SettingsStore,
    draft: &Value,
    authored: &Value,
    provider: &str,
    saved_hearing: Option<&HearingSettings>,
) -> Result<(), OnboardingError> {
    use selection::check_account;

    // A factory default is not consent to replace a retired active route.
    // Require an explicit choice, including when resuming a sparse Quick Start.
    if !draft["llmProvider"].is_string() {
        for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
            if let Some(saved) = store
                .load_opt::<Value>(key)
                .map_err(|_| OnboardingError::Store)?
            {
                if let Some(id) = draft_text(&saved, "activeProvider") {
                    if crate::provider_tools::is_reserved_on_device(id) && id != provider {
                        return Err(OnboardingError::InvalidReasoning);
                    }
                    check_account(core, id, OnboardingError::InvalidReasoning)?;
                }
            }
        }
    }
    check_account(core, provider, OnboardingError::InvalidReasoning)?;
    if module_enabled(draft, "vision") {
        if let Some(id) = draft_text(authored, "visionProvider") {
            check_account(core, id, OnboardingError::InvalidVision)?;
        }
    }
    if let Some(id) = draft_text(draft, "ttsProvider") {
        if draft_text(authored, "ttsProvider").is_none()
            && draft_text(authored, "speechProvider").is_none()
        {
            if let Some(saved) = crate::settings::saved_section::<SpeechSettings>(store)
                .map_err(|_| OnboardingError::Store)?
            {
                check_account(core, &saved.active_provider, OnboardingError::InvalidSpeech)?;
            }
        }
        check_account(core, id, OnboardingError::InvalidSpeech)?;
    }
    if let Some(id) = draft_text(draft, "sttProvider") {
        if implicit_hearing_provider(draft, authored) {
            if let Some(saved) = saved_hearing {
                check_account(
                    core,
                    &saved.active_provider,
                    OnboardingError::InvalidHearing,
                )?;
            }
        }
        check_account(core, id, OnboardingError::InvalidHearing)?;
    }
    Ok(())
}

fn selected_vessel<'a>(
    services: &crate::Services,
    draft: &'a Value,
    starter: &Starter,
) -> Result<&'a str, OnboardingError> {
    if draft["experienceArchetype"] == "quiet" {
        return Ok("");
    }
    let revision = draft
        .get("vesselDisplayModelRevision")
        .map(|value| value.as_str().ok_or(OnboardingError::UnknownVessel))
        .transpose()?;
    let id = draft["vesselDisplayModelId"].as_str().map(str::trim);
    if revision.is_none() {
        let Some(id) = id else {
            return Ok(starter.vessel);
        };
        if id.is_empty() || STARTERS.iter().any(|entry| entry.vessel == id) {
            return Ok(id);
        }
    }
    // A picked catalog row is revision-bound even if its ID is also a preset.
    // Validate its original JSON, including unknown fields, under the writer gate.
    let id = id
        .filter(|id| !id.is_empty())
        .ok_or(OnboardingError::UnknownVessel)?;
    crate::models::validate_model_selection(services, id, revision)
        .map_err(|error| match error {
            crate::models::ModelEditError::Storage => OnboardingError::Store,
            _ => OnboardingError::UnknownVessel,
        })?
        .then_some(id)
        .ok_or(OnboardingError::UnknownVessel)
}

fn stage_preferences(
    store: &SettingsStore,
    draft: &Value,
    authored: &Value,
    starter: &Starter,
    saved_hearing: Option<&HearingSettings>,
    sections: &mut Vec<(&'static str, String)>,
) -> Result<(), OnboardingError> {
    // Preserve absent profile choices and intentional empty bio/prompt values.
    // A factory default on a missing field is not an authored replacement.
    let mut profile = serde_json::Map::new();
    // Raw presence denotes intent, but the shared draft has already migrated
    // the old placeholder name and biography used by earlier wizards.
    if let Some(name) = draft_text(draft, "userName").filter(|_| authored["userName"].is_string()) {
        profile.insert("name".to_owned(), json!(name));
    }
    for (source, target) in [("userDescription", "description"), ("userPrompt", "prompt")] {
        if authored[source].is_string() {
            profile.insert(target.to_owned(), draft[source].clone());
        }
    }
    if !profile.is_empty() {
        stage::<UserProfileSettings>(store, Value::Object(profile), sections)?;
    }
    if module_enabled(draft, "vision") {
        let mut vision = serde_json::Map::new();
        for (source, target) in [
            ("visionProvider", "activeProvider"),
            ("visionModel", "activeModel"),
            ("visionStrategy", "strategy"),
            ("visionPromptShimDirect", "promptShim"),
            ("visionPromptShimForward", "promptShimForward"),
        ] {
            if let Some(value) = draft_text(authored, source) {
                vision.insert(target.to_owned(), json!(value));
            }
        }
        if vision.contains_key("activeProvider")
            && authored["visionModel"]
                .as_str()
                .is_some_and(|model| model.trim().is_empty())
        {
            vision.insert("activeModel".into(), json!(""));
        }
        if !vision.is_empty() {
            // A selected vision provider is not ambient-capture consent.
            stage::<VisionSettings>(store, Value::Object(vision), sections)?;
        }
    }
    let mut theme = serde_json::Map::new();
    if let Some(mode @ ("dark" | "light")) = draft_text(authored, "themeMode") {
        theme.insert("dark".into(), json!(mode == "dark"));
    }
    if let Some(hue) = authored["themeHue"]
        .as_f64()
        .filter(|hue| (0.0..360.0).contains(hue))
    {
        theme.insert("hue".into(), json!(hue));
        theme.insert("hueDynamic".into(), Value::Bool(false));
    }
    if !theme.is_empty() {
        stage::<ThemeSettings>(store, Value::Object(theme), sections)?;
    }
    if let Some(language) = draft_text(draft, "language") {
        stage::<GeneralSettings>(store, json!({"language": language}), sections)?;
    }
    // Native engines treat a nonempty model hint as a literal file path or
    // provider model. Never pass the browser draft's factory labels as paths.
    let speech_provider = draft_text(draft, "ttsProvider");
    let mut speech = serde_json::Map::new();
    if !module_enabled(draft, "speech")
        || speech_provider.is_some_and(|id| speech_engine(id) == "speech-noop")
    {
        speech.insert("enabled".into(), Value::Bool(false));
    }
    for (key, field, valid) in [
        ("ttsRate", "rate", valid_tts_rate as fn(f64) -> bool),
        ("ttsPitch", "pitch", valid_tts_pitch),
    ] {
        if let Some(value) = authored.get(key).filter(|value| !value.is_null()) {
            if !value.as_f64().is_some_and(valid) {
                return Err(OnboardingError::InvalidSpeech);
            }
            speech.insert(field.into(), value.clone());
        }
    }
    let mut voice = draft_text(authored, "ttsVoiceId");
    let speech_model = draft_text(authored, "ttsModel");
    if let Some(provider) = speech_provider {
        let (model, selection) = selection::speech_choice(
            starter,
            provider,
            speech_model.unwrap_or_default(),
            voice.unwrap_or_default(),
        )?;
        voice = selection;
        speech.insert("activeProvider".into(), json!(provider));
        speech.insert("activeModel".into(), json!(model));
    } else if speech_model.is_some() || voice.is_some() {
        // A whitespace-only selector means keep the existing route. The
        // imported hints have no confirmed destination, which could be remote.
        return Err(OnboardingError::InvalidSpeech);
    }
    if let Some(voice) = voice {
        speech.insert("voice".into(), json!(voice));
    } else if let Some(provider) = speech_provider {
        // Never carry an engine voice or local profile ID to another account.
        // Keep both the old profiles and a same-account selection intact.
        if crate::settings::saved_section::<SpeechSettings>(store)
            .map_err(|_| OnboardingError::Store)?
            .map_or(Ok(false), |saved| selection::reset_voice(&saved, provider))?
        {
            speech.insert("voice".into(), json!(""));
        }
    }
    if !speech.is_empty() {
        stage::<SpeechSettings>(store, Value::Object(speech), sections)?;
    }
    if let Some(provider) = draft_text(draft, "sttProvider") {
        if let Some((model, reset)) =
            selection::hearing_choice(provider, authored["sttModel"].as_str(), saved_hearing)?
        {
            let mut hearing = json!({"activeProvider": provider, "activeModel": model});
            if reset {
                hearing["activeCustomModel"] = json!("");
            }
            stage::<HearingSettings>(store, hearing, sections)?;
        }
    } else if draft_text(authored, "sttModel").is_some() {
        return Err(OnboardingError::InvalidHearing);
    }
    Ok(())
}

/// Trusted display name for a restored speech family, never its account suffix.
/// A known label does not imply engine availability or a configured account.
pub fn setup_speech_name(provider: &str) -> Option<&'static str> {
    match speech_engine(provider) {
        "piper-local" => Some("Piper"),
        family => anima_speech::find_tts_provider(family).map(|entry| entry.name),
    }
}

/// Catalog model ID for a starter, not a guarantee that its assets are installed.
pub fn starter_vessel(id: &str) -> &'static str {
    Starter::selected(id).vessel
}

/// Preview the trusted starter's first message with the same name as Launch.
pub fn starter_greeting(id: &str, user_name: &str) -> String {
    Starter::selected(id).opening(user_name)
}

fn substitute_user(template: &str, user_name: &str) -> String {
    let user = user_name.trim();
    let user = if user.is_empty() { "there" } else { user };
    template.replace("{{user}}", user).replace("{user}", user)
}

const STARTER_CREATOR: &str = "Anima Onboarding";

/// Only generated starters with two explicit opt-out mirrors suppress the
/// profile fallback. Inspect this after explicit models and malformed choices.
pub fn starter_without_body(document: &Value) -> bool {
    let data = &document["data"];
    let airi = &data["extensions"]["airi"];
    data["creator"] == STARTER_CREATOR
        && airi["active_state"]["displayModelId"] == ""
        && airi["modules"]["displayModelId"] == ""
}

fn starter_document(
    starter: &Starter,
    name: &str,
    draft: &Value,
    provider: &str,
    model: &str,
    vessel: &str,
) -> Result<Value, OnboardingError> {
    let user = draft
        .get("userName")
        .and_then(Value::as_str)
        .unwrap_or("Richy");
    let substitute = |text: &str| substitute_user(text, user);
    let pacing = selection::pacing(draft);
    let mut airi =
        serde_json::to_value(card_preferences(draft)).map_err(|_| OnboardingError::Store)?;
    airi["modules"] =
        json!({"displayModelId": vessel, "consciousness": {"provider": provider, "model": model}});
    airi["active_state"] = json!({"displayModelId": vessel});
    airi["generation"] = json!({"enabled": true, "provider": provider, "model": model, "known": {"allowedTools": []}});
    airi["acting"] = json!({"pacing": {
        "enabled": module_enabled(draft, "thinking"),
        "pacingProfile": pacing,
        "dynamicAsidesEnabled": module_enabled(draft, "thinking") && draft["subconsciousAsides"] == true
    }});
    Ok(json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": name,
            "nickname": name,
            "creator": STARTER_CREATOR,
            "creator_notes": "Created by the Anima first-run wizard",
            "character_version": "1.0.0",
            "description": starter.description,
            "personality": starter.personality,
            "scenario": substitute(starter.scenario),
            "system_prompt": starter.system_prompt,
            "post_history_instructions": "",
            "first_mes": starter.opening(user),
            "alternate_greetings": [substitute(starter.greetings[1]), substitute(starter.greetings[2])],
            "mes_example": starter.example,
            "tags": ["starter", starter.id],
            "extensions": {"airi": airi}
        }
    }))
}

fn module_enabled(draft: &Value, module: &str) -> bool {
    draft["modules"][module] == true
}

fn draft_number(draft: &Value, field: &str) -> f64 {
    draft.get(field).and_then(Value::as_f64).unwrap_or_default()
}

fn screen_tier(draft: &Value) -> Option<AiriScreenWatchingVlmTier> {
    match draft_text(draft, "screenWatcherTier") {
        Some("lightweight") => Some(AiriScreenWatchingVlmTier::Lightweight),
        Some("moondream") => Some(AiriScreenWatchingVlmTier::Moondream),
        Some("external") => Some(AiriScreenWatchingVlmTier::External),
        _ => None,
    }
}

fn card_preferences(draft: &Value) -> AiriExtension {
    let memory = module_enabled(draft, "memory");
    let dream = memory && draft["memoryDreamStateEnabled"] == true;
    let scheduled = draft["operatingScheduleEnabled"] == true;
    AiriExtension {
        short_term_memory: Some(AiriShortTermMemory {
            enabled: memory && draft["memoryShortTermEnabled"] == true,
            window_size: draft_number(draft, "memoryShortTermWindowSize"),
            token_budget_per_day: draft_number(draft, "memoryShortTermTokenBudget"),
        }),
        text_journal: Some(AiriTextJournal {
            inject_journal_context: Some(memory && draft["memoryLongTermJournalEnabled"] == true),
            ..Default::default()
        }),
        lifetime_memory: Some(AiriLifetimeMemory {
            enabled: memory && draft["memoryLifetimeEnabled"] == true,
            ..Default::default()
        }),
        dream_state: Some(AiriDreamState {
            enabled: dream,
            inject_dream_context: Some(dream),
            max_sessions_per_day: 4.0,
            session_timeout_minutes: 60.0,
            min_conversation_turns: 4.0,
            afk_threshold_minutes: draft_number(draft, "afkMinutes"),
            ..Default::default()
        }),
        heartbeats: Some(AiriHeartbeat {
            enabled: module_enabled(draft, "proactivity") && draft["heartbeatsEnabled"] == true,
            interval_minutes: draft_number(draft, "heartbeatsInterval"),
            schedule: if scheduled {
                AiriHeartbeatSchedule {
                    start: draft_text(draft, "wakeUpTime")
                        .unwrap_or_default()
                        .to_owned(),
                    end: draft_text(draft, "bedTime").unwrap_or_default().to_owned(),
                }
            } else {
                AiriHeartbeatSchedule::default()
            },
            pause_when_afk: draft.get("pauseOnAfk").and_then(Value::as_bool),
            afk_threshold_minutes: draft.get("afkMinutes").and_then(Value::as_f64),
            context_options: Some(AiriHeartbeatContextOptions {
                window_history: draft["heartbeatsContextWindowHistory"] == true,
                // Module choices never authorize collection of host telemetry.
                system_load: false,
                usage_metrics: false,
            }),
            ..Default::default()
        }),
        screen_watching: Some(AiriScreenWatching {
            // Retain harmless presentation choices, not a capture grant. The
            // preference remains in the draft; neither setup nor a card can
            // authorize a future observer or grant device permission.
            enabled: false,
            delivery_mode: Some(match draft_text(draft, "screenWatcherMode") {
                Some("bubble-only") => AiriScreenWatchingDeliveryMode::BubbleOnly,
                Some("voice-only") => AiriScreenWatchingDeliveryMode::TtsOnly,
                Some("muted") => AiriScreenWatchingDeliveryMode::Off,
                _ => AiriScreenWatchingDeliveryMode::Both,
            }),
            capture_interval_ms: draft.get("screenWatcherInterval").and_then(Value::as_f64),
            enable_vlm: Some(false),
            vlm_tier: screen_tier(draft),
            respect_schedule: Some(scheduled),
            pause_when_afk: draft.get("pauseOnAfk").and_then(Value::as_bool),
            afk_threshold_minutes: draft.get("afkMinutes").and_then(Value::as_f64),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CardsSettings, OnboardingError, OnboardingSettings, OnboardingState, SettingsSection,
    };
    use crate::{ProfilePaths, Runtime};
    use anima_store::SettingsRepo;
    use serde_json::json;

    #[tokio::test]
    async fn setup_profile_preview_distinguishes_bad_fields_from_storage_failures() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let db = handle.acquire().unwrap().core.db.clone();
        let repo = SettingsRepo::new(db.clone());
        repo.set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep": "profile", "userDescription": "authored bio", "llmApiKey": "private"
            }}),
        )
        .unwrap();
        for profile in [
            json!({"name": 42, "prompt": "private"}),
            json!(["private", "bio", "prompt"]),
        ] {
            repo.set("settings/user-profile", &profile).unwrap();
            let preview = handle.onboarding_for_setup().await.unwrap();
            assert_eq!(preview.draft["userDescription"], "authored bio");
            assert_ne!(preview.draft["userName"], "private");
            assert!(preview.draft.get("llmApiKey").is_none());
            assert!(preview.draft.get("userPrompt").is_none());
            assert!(matches!(
                handle.commit_starter("default", "").await,
                Err(OnboardingError::Store)
            ));
        }
        let row = repo
            .get::<serde_json::Value>(OnboardingSettings::KEY)
            .unwrap()
            .unwrap();
        assert!(row["onboarding/v3-draft"].get("userName").is_none());
        assert!(handle.cards().await.unwrap().is_empty());

        // Keep onboarding readable, but make the profile lookup itself fail
        // in SQLite rather than returning data the decoder can reject.
        db.with_connection(|connection| {
            connection.execute_batch(
                "CREATE TEMP VIEW settings AS SELECT key, updated_at,
                 CASE WHEN key = 'settings/user-profile' THEN abs(-9223372036854775808)
                      ELSE value END AS value FROM main.settings;",
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Required
        );
        assert!(matches!(
            handle.onboarding_for_setup().await,
            Err(crate::settings::SettingsError::Storage)
        ));
        drop(repo);
        drop(db);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn starter_lock_timeout_reaches_the_caller_once_and_rolls_back_until_retry() {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let db = handle.acquire().unwrap().core.db.clone();
        SettingsRepo::new(db.clone())
            .set(
                OnboardingSettings::KEY,
                &json!({"onboarding/v3-draft": {
                    "personaCardId": "lupin", "companionName": " ", "currentStep": "finale"
                }}),
            )
            .unwrap();
        let before = handle.settings::<OnboardingSettings>().await.unwrap();
        // In rollback-journal mode a reader lets the writer stage every row,
        // but holds off COMMIT until SQLite exhausts its real busy timeout.
        db.with_connection(|connection| {
            connection.pragma_update(None, "journal_mode", "DELETE")?;
            connection.busy_timeout(std::time::Duration::from_millis(1))?;
            Ok(())
        })
        .unwrap();
        let reader = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM cards;")
            .unwrap();
        let changes = || {
            db.with_connection(|connection| {
                Ok(connection
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))?)
            })
            .unwrap()
        };
        let baseline = changes();
        let mut events = handle.subscribe();
        let error = handle.commit_starter("lupin", " ").await.unwrap_err();
        assert!(matches!(error, OnboardingError::Busy));
        assert_eq!(
            error.to_string(),
            "The profile is busy. Wait a moment and try again."
        );
        let failed = changes();
        assert!(
            failed > baseline,
            "the timeout must occur after staging the starter"
        );
        reader.execute_batch("ROLLBACK").unwrap();
        drop(reader);
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(handle.cards().await.unwrap().is_empty());
        assert!(handle
            .saved_settings::<CardsSettings>()
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            handle.settings::<OnboardingSettings>().await.unwrap(),
            before
        );
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Required
        );

        let id = handle.commit_starter("lupin", " ").await.unwrap();
        // total_changes includes rolled-back writes. Compare with exactly one
        // successful submission rather than hard-coding the preference count.
        assert_eq!(failed - baseline, changes() - failed);
        let cards = handle.cards().await.unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, id);
        assert_eq!(cards[0].name, "Lupin");
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Completed
        );
        drop(db);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rejected_insert_is_attempted_once_until_the_user_retries() {
        for (starter, alias, expected) in [("aria", "", "Dr. Aria"), ("lupin", " ", "Lupin")] {
            let root = tempfile::tempdir().unwrap();
            let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
            let handle = runtime.handle();
            let mut draft = json!({"personaCardId": starter});
            if !alias.is_empty() {
                draft["companionName"] = json!(alias);
            }
            SettingsRepo::new(handle.acquire().unwrap().core.db.clone())
                .set(
                    OnboardingSettings::KEY,
                    &json!({"onboarding/v3-draft": draft}),
                )
                .unwrap();
            let before = handle.settings::<OnboardingSettings>().await.unwrap();
            // FAIL leaves the inserted row for the transaction to roll back.
            // SQLite's connection-local total_changes still counts it, so an
            // automatic second attempt cannot hide behind an empty library.
            let changes = |sql: &str| {
                handle
                    .acquire()
                    .unwrap()
                    .core
                    .db
                    .with_connection(|connection| {
                        connection.execute_batch(sql)?;
                        Ok(connection
                            .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))?)
                    })
                    .unwrap()
            };
            let baseline = changes(
                "CREATE TEMP TRIGGER reject_launch AFTER INSERT ON cards
                 BEGIN SELECT RAISE(FAIL, 'private storage detail'); END",
            );
            let mut events = handle.subscribe();
            let error = handle.commit_starter(starter, alias).await.unwrap_err();
            assert!(matches!(error, OnboardingError::Store));
            assert_eq!(
                error.to_string(),
                "Could not save your setup. Please try again."
            );
            assert_eq!(changes("DROP TRIGGER reject_launch"), baseline + 1);
            assert!(matches!(
                events.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ));
            assert!(handle.cards().await.unwrap().is_empty());
            assert!(handle
                .saved_settings::<CardsSettings>()
                .await
                .unwrap()
                .is_none());
            assert_eq!(
                handle.settings::<OnboardingSettings>().await.unwrap(),
                before
            );
            assert_eq!(
                handle.onboarding_state().await.unwrap(),
                OnboardingState::Required
            );

            let id = handle.commit_starter(starter, alias).await.unwrap();
            let cards = handle.cards().await.unwrap();
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].id, id);
            assert_eq!(cards[0].name, expected);
            assert_eq!(
                handle.onboarding_state().await.unwrap(),
                OnboardingState::Completed
            );
            runtime.shutdown().await.unwrap();
        }
    }
}
