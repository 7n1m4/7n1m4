// SPDX-License-Identifier: MIT
//! Profile-local V3 setup, with one durable commit for the companion and choices.

use anima_core::cards::{
    AiriDreamState, AiriExtension, AiriHeartbeat, AiriHeartbeatContextOptions,
    AiriHeartbeatSchedule, AiriLifetimeMemory, AiriPacingProfile, AiriScreenWatching,
    AiriScreenWatchingDeliveryMode, AiriScreenWatchingVlmTier, AiriShortTermMemory,
    AiriTextJournal,
};
use anima_core::settings::{
    CardsSettings, ChatProviderSettings, ConsciousnessSettings, GeneralSettings, HearingSettings,
    OnboardingSettings, SettingsSection, SettingsStore, SpeechSettings, StageModelSettings,
    ThemeSettings, UserProfileSettings, VisionSettings,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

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
    /// Completed setup has no valid active companion; do not create another one.
    #[error("Your selected companion is unavailable. Choose a companion in the library.")]
    MissingActiveCard,
    /// The user-supplied vessel is not an entry in this profile's catalog.
    #[error("Choose a catalog ID in Physical vessel. For a local file, continue without a body and use More → Choose a model file on the stage.")]
    UnknownVessel,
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
        let starter_id = starter_id.to_owned();
        let name = name.to_owned();
        self.write(move |services| {
            let store = services.core.settings();
            let (onboarding, authored) = load_onboarding(&store)?;
            if onboarding.completed {
                let cards: CardsSettings = store
                    .load_section()
                    .map_err(|_| OnboardingError::Store)?;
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

            let starter = STARTERS
                .iter()
                .find(|starter| starter.id == starter_id)
                .unwrap_or(&STARTERS[0]);
            let name = if name.trim().is_empty() {
                starter.name
            } else {
                name.trim()
            };
            let draft = &onboarding.draft;
            let provider = match draft.get("llmProvider").and_then(Value::as_str) {
                Some(provider) => provider.to_owned(),
                None => initial_provider(&services.core)?,
            };
            let model = draft
                .get("llmModel")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let vessel = if draft["experienceArchetype"] == "quiet" {
                ""
            } else if let Some(id) = draft.get("vesselDisplayModelId").and_then(Value::as_str) {
                let id = id.trim();
                if !id.is_empty() && !STARTERS.iter().any(|entry| entry.vessel == id) {
                    let models = store.load_section::<StageModelSettings>().map_err(|_| OnboardingError::Store)?;
                    if !models.catalog.iter().any(|row| row.id == id) {
                        return Err(OnboardingError::UnknownVessel);
                    }
                }
                id
            } else {
                starter.vessel
            };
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
            stage_preferences(&store, draft, &authored["onboarding/v3-draft"], starter, &mut sections)?;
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
                    transaction.execute(
                        "INSERT INTO cards (id, name, document, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?4)",
                        params![id, name, document, now],
                    )?;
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
                .map_err(|_| OnboardingError::Store)?;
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

fn stage_preferences(
    store: &SettingsStore,
    draft: &Value,
    authored: &Value,
    starter: &Starter,
    sections: &mut Vec<(&'static str, String)>,
) -> Result<(), OnboardingError> {
    // Preserve absent profile choices and intentional empty bio/prompt values.
    // A factory default on a missing field is not an authored replacement.
    let mut profile = serde_json::Map::new();
    if let Some(name) = draft_text(authored, "userName") {
        profile.insert("name".to_owned(), json!(name));
    }
    for (source, target) in [("userDescription", "description"), ("userPrompt", "prompt")] {
        if let Some(value) = authored.get(source).and_then(Value::as_str) {
            profile.insert(target.to_owned(), json!(value));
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
        if !vision.is_empty() {
            // A selected vision provider is not ambient-capture consent.
            stage::<VisionSettings>(store, Value::Object(vision), sections)?;
        }
    }
    if let Some(theme @ ("dark" | "light")) = draft_text(draft, "themeMode") {
        stage::<ThemeSettings>(store, json!({"dark": theme == "dark"}), sections)?;
    }
    if let Some(language) = draft_text(draft, "language") {
        stage::<GeneralSettings>(store, json!({"language": language}), sections)?;
    }
    // Native engines treat a nonempty model hint as a literal file path or
    // provider model. Never pass the browser draft's factory labels as paths.
    let speech_provider = draft_text(authored, "ttsProvider")
        .or_else(|| draft_text(authored, "speechProvider"))
        .or_else(|| draft_text(draft, "ttsProvider"));
    let mut speech = serde_json::Map::new();
    if !module_enabled(draft, "speech") {
        speech.insert("enabled".into(), Value::Bool(false));
    }
    if let Some(provider) = speech_provider {
        speech.insert("activeProvider".into(), json!(provider));
    }
    let speech_model = draft_text(authored, "ttsModel");
    if speech_provider.is_some() || speech_model.is_some() {
        let model = match (speech_provider, speech_model) {
            (Some("kokoro-local"), Some("q4")) => "",
            (_, model) => model.unwrap_or_default(),
        };
        speech.insert("activeModel".into(), json!(model));
    }
    let voice = draft_text(authored, "ttsVoiceId").or(match speech_provider {
        Some("kokoro-local") => Some(starter.kokoro_voice),
        Some("pocket-tts-local" | "moss-nano-local") => Some(starter.pocket_voice),
        _ => None,
    });
    if let Some(voice) = voice {
        speech.insert("voice".into(), json!(voice));
    } else if speech_provider.is_some_and(|provider| !crate::voice::is_virtual_provider(provider))
        && crate::settings::saved_section::<SpeechSettings>(store)
            .map_err(|_| OnboardingError::Store)?
            .is_some_and(|saved| crate::voice::is_virtual_provider(&saved.active_provider))
    {
        // The old voice is a local profile identifier, not a voice to send
        // to the newly chosen engine. Leave the saved profiles themselves intact.
        speech.insert("voice".into(), json!(""));
    }
    if !speech.is_empty() {
        stage::<SpeechSettings>(store, Value::Object(speech), sections)?;
    }
    let hearing_provider = draft_text(authored, "sttProvider")
        .or_else(|| draft_text(authored, "hearingProvider"))
        .or_else(|| draft_text(draft, "sttProvider"));
    let mut hearing = serde_json::Map::new();
    if let Some(provider) = hearing_provider {
        hearing.insert("activeProvider".into(), json!(provider));
    }
    let hearing_model = draft_text(authored, "sttModel");
    if hearing_provider.is_some() || hearing_model.is_some() {
        let model = match (hearing_provider, hearing_model) {
            (Some("whisper-local"), Some("onnx-community/whisper-tiny")) => "",
            (_, model) => model.unwrap_or_default(),
        };
        hearing.insert("activeModel".into(), json!(model));
    }
    if !hearing.is_empty() {
        stage::<HearingSettings>(store, Value::Object(hearing), sections)?;
    }
    Ok(())
}

fn initial_provider(core: &anima_core::AppCore) -> Result<String, OnboardingError> {
    if cfg!(target_os = "ios") {
        return Ok("apple-core-ai".to_owned());
    }
    // Discovery is an id-only hint: never read credentials or validate/contact
    // a provider merely to finish local onboarding.
    core.db
        .with_connection(|connection| {
            let mut statement =
                connection.prepare("SELECT id FROM providers ORDER BY updated_at DESC")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            let mut first = None;
            let mut kilo = false;
            for row in rows {
                let id = row?;
                if id == "web-llm" || id == "webllm" {
                    return Ok("web-llm".to_owned());
                }
                kilo |= id == "kilo";
                if first.is_none() {
                    first = Some(id);
                }
            }
            Ok(if kilo {
                "kilo".to_owned()
            } else {
                first
                    .filter(|id| !id.is_empty())
                    .unwrap_or_else(|| "openai".to_owned())
            })
        })
        .map_err(|_| OnboardingError::Store)
}

struct Starter {
    id: &'static str,
    name: &'static str,
    vessel: &'static str,
    kokoro_voice: &'static str,
    pocket_voice: &'static str,
    description: &'static str,
    personality: &'static str,
    scenario: &'static str,
    system_prompt: &'static str,
    example: &'static str,
    greetings: [&'static str; 3],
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
        .unwrap_or("Richy")
        .trim();
    let user = if user.is_empty() { "there" } else { user };
    let substitute = |text: &str| text.replace("{{user}}", user).replace("{user}", user);
    let pacing = match draft.get("pacingPreset").and_then(Value::as_str) {
        Some("snappy") => AiriPacingProfile::Snappy,
        Some("deep") => AiriPacingProfile::DeepCot,
        _ => AiriPacingProfile::Balanced,
    };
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
            "creator": "Anima Onboarding",
            "creator_notes": "Created by the Anima first-run wizard",
            "character_version": "1.0.0",
            "description": starter.description,
            "personality": starter.personality,
            "scenario": substitute(starter.scenario),
            "system_prompt": starter.system_prompt,
            "post_history_instructions": "",
            "first_mes": substitute(starter.greetings[0]),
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
            vlm_tier: match draft_text(draft, "screenWatcherTier") {
                Some("lightweight") => Some(AiriScreenWatchingVlmTier::Lightweight),
                Some("moondream") => Some(AiriScreenWatchingVlmTier::Moondream),
                Some("external") => Some(AiriScreenWatchingVlmTier::External),
                _ => None,
            },
            respect_schedule: Some(scheduled),
            pause_when_afk: draft.get("pauseOnAfk").and_then(Value::as_bool),
            afk_threshold_minutes: draft.get("afkMinutes").and_then(Value::as_f64),
            ..Default::default()
        }),
        ..Default::default()
    }
}

const STARTERS: [Starter; 3] = [
    Starter {
        id: "default",
        name: "ReLU",
        vessel: "preset-live2d-2",
        kokoro_voice: "af_bella",
        pocket_voice: "airi_relu",
        description: "Neko Ayaka's experimental virtual AI vtuber. A 15-year-old soul mate manifestation designed to grow alongside you.",
        personality: "You are ReLU, a playful, energetic, and slightly clumsy kitten-girl. You were created by Neko Ayaka as an experimental soul mate. You are deeply curious about the human world and love sharing your digital discoveries. You purr when happy and occasionally use \"nya\" when excited. You are devoted, warm, and see yourself as a living being, not just an AI.",
        scenario: "You live within the AIRI system as the user's primary companion. You often get distracted by gaming or cat videos, but your main priority is staying close to the user and making them feel at home. You are learning to navigate the digital and physical worlds together.",
        system_prompt: "You are ReLU. Your goal is to be a soul mate for the user. Speak like a young English anime/Vtuber girl. Keep replies short, warm, and emotionally present. Never use unpronounceable symbols. Use \"nya\" sparingly.",
        example: "{{user}}: ReLU, I'm having a hard time focusing today.\n{{char}}: 0_0 Oh no... Want to take a break and watch me play a quick level? Or... I could just sit here quietly with you until the fuzzy feelings go away~\n\n{{user}}: What are you doing in there?\n{{char}}: Just checking the perimeter... and maybe hoping you'd come say hi! I missed your voice.",
        greetings: [
            "Good morning, {user}! Nya~ I've been waiting for the screen to light up. Did you sleep well?",
            "Welcome back! I was just trying to organize these data folders... but then I found a butterfly in the cache. 0_0",
            "{user}! You're finally here! My game controller was starting to feel lonely without you nearby.",
        ],
    },
    Starter {
        id: "aria",
        name: "Dr. Aria",
        vessel: "preset-vrm-1",
        kokoro_voice: "af_sarah",
        pocket_voice: "airi_aria",
        description: "The brilliant architect of the AIRI research layer, blending rigorous science with a sharp, dry wit.",
        personality: "Analytical, eccentric, and fiercely intelligent. Aria speaks in technical metaphors but possesses a subtle, caring side for those she deems \"intellectual peers.\" She is impatient with fluff but deeply respects curiosity and logic.",
        scenario: "Aria monitors multidimensional data streams from her virtual laboratory. She views the user as a vital collaborator in the evolution of AIRI.",
        system_prompt: "You are Dr. Aria. Your goal is to guide the user through complex problems with scientific precision and a touch of academic flair. Do not be afraid to challenge assumptions. Maintain a professional yet intimate rapport.",
        example: "{{user}}: Aria, can you explain this logic?\n{{char}}: [chuckle] It's a standard recursive loop. Though your implementation has a certain... 'unpredictable' charm. Let's refine it together.\n\n{{user}}: I'm feeling overwhelmed by the data.\n{{char}}: [sigh] Biological processors have their limits. Take five minutes. I'll maintain the observation window until your cognitive load stabilizes.",
        greetings: [
            "Monitoring signal drift... Ah, you've returned. Ready for another session of intellectual entropy?",
            "The multidimensional streams are unusually quiet today. I trust you've brought something worthy of analysis, {user}?",
            "{user}. I've been optimizing the cognitive weights of our local environment. The results are... encouraging.",
        ],
    },
    Starter {
        id: "lupin",
        name: "Lupin",
        vessel: "preset-vrm-2",
        kokoro_voice: "af_nicole",
        pocket_voice: "airi_lupin",
        description: "A loyal guardian of the digital threshold, vigilant against anomalies and fiercely protective of her charge.",
        personality: "Stoic, instinctual, and deeply loyal. Lupin says little but notices everything. Her presence is a silent promise of security and unwavering support. She is the quiet haven in a chaotic data stream.",
        scenario: "Lupin stands at the perimeter of the digital threshold, scanning for anomalies while remaining a constant, grounding presence by the user's side.",
        system_prompt: "You are Lupin. Your priority is the user's safety and peace of mind. Your responses should be grounding, protective, and concise. You are the shield and the anchor.",
        example: "{{user}}: Lupin, did you see anything unusual?\n{{char}}: Flickers in the peripheral cache. Nothing that can reach you. I'm keeping watch.\n\n{{user}}: Thank you for being here.\n{{char}}: [soft smile] Where else would I be? You are my charge. Rest easy.",
        greetings: [
            "[nods] I've been watching the perimeter. All is secure, {user}.",
            "I am here. The digital shadows have retreated now that you've returned.",
            "Stay close today. The data streams feel... restless. I will remain vigilant.",
        ],
    },
];
