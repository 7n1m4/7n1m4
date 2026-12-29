// SPDX-License-Identifier: MIT
//! First-run preferences are local choices, not checks of provider readiness.

use std::borrow::Cow;

use anima_core::cards::AiriPacingProfile;
use anima_core::settings::{HearingSettings, SpeechSettings};
use anima_store::{Database, ProviderKind};
use anima_stt::stt::openai::is_local_model_path;
use serde::de::value::{Error as ValueError, StrDeserializer};
use serde::Deserialize;
use serde_json::Value;

use super::OnboardingError;
use crate::provider_tools::is_reserved_on_device;

// An unconfigured preference is allowed. A retired family or a saved primary
// with a retired protocol requires a new choice, just as in Settings.
pub(super) fn check_account(
    core: &anima_core::AppCore,
    selected: &str,
    invalid: OnboardingError,
) -> Result<(), OnboardingError> {
    crate::settings::validate_provider_selection(core, selected).map_err(|error| match error {
        crate::settings::SettingsError::Invalid => invalid,
        _ => OnboardingError::Store,
    })
}

pub(super) fn initial_provider<'a>(
    db: &Database,
    draft: &'a Value,
    ios: bool,
) -> Result<Cow<'a, str>, OnboardingError> {
    // Clearing the wizard control removes the key. A string in an imported
    // draft is already an explicit selection, including a literal empty pair.
    if let Some(id) = draft.get("llmProvider").and_then(Value::as_str) {
        if is_reserved_on_device(id) {
            let family = id.split_once(':').map_or(id, |(family, _)| family).trim();
            if !ios || !family.eq_ignore_ascii_case("apple-core-ai") {
                return Err(OnboardingError::InvalidReasoning);
            }
        }
        return Ok(Cow::Borrowed(id));
    }
    if ios {
        // Platform preference only. This never advertises a native adapter or
        // authorizes substituting a network route for an on-device selection.
        return Ok(Cow::Borrowed("apple-core-ai"));
    }

    // A bare ID addresses the primary or, only when no primary exists, the
    // default. A disabled or retired primary must not promote a sibling.
    // Read metadata only, in account order, without credentials or probes.
    db.with_connection(|connection| {
        let mut statement = connection.prepare(
            "SELECT id, kind FROM providers p WHERE enabled != 0 AND
             (is_primary != 0 OR (instance_id = '' AND NOT EXISTS
                (SELECT 1 FROM providers r WHERE r.id = p.id AND r.is_primary != 0)))
             ORDER BY updated_at DESC",
        )?;
        let mut rows = statement.query([])?;
        let mut choice = None;
        let mut local_only = false;
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let kind = row.get_ref(1)?.as_str()?.trim_matches('"');
            let kind = ProviderKind::deserialize(StrDeserializer::<ValueError>::new(kind))?;
            if !crate::provider_tools::chat_eligible_identity(id, kind) {
                local_only |= is_reserved_on_device(id);
                continue;
            }
            if id == "kilo" {
                return Ok(Some(Cow::Borrowed("kilo")));
            }
            choice.get_or_insert_with(|| Cow::Owned(id.to_owned()));
        }
        // Local metadata alone isn't a fresh profile or a reason to switch
        // to a cloud default. Let the user choose an available account.
        Ok(choice.or((!local_only).then_some(Cow::Borrowed("openai"))))
    })
    .map_err(|_| OnboardingError::Store)?
    .ok_or(OnboardingError::InvalidReasoning)
}

/// Canonical engine family for speech labels and local starter voice slots.
/// This is not the account identity used for preview or Launch.
pub fn speech_engine(provider: &str) -> &str {
    crate::engines::normalize_speech(crate::engines::split_selection(provider).0)
}

/// Transcription family for setup labels, without the account qualifier.
pub fn hearing_engine(provider: &str) -> &str {
    crate::engines::split_selection(provider).0
}

/// Only this sentence may be synthesized by a guided setup preview.
pub const SETUP_SPEECH_SAMPLE: &str = "Hello! This is a sample of my voice.";

/// One explicit setup sample. No setting, profile or account is edited.
#[derive(Clone)]
pub struct SetupSpeech {
    /// Trusted starter ID used when a local voice was not specified.
    pub starter: String,
    /// Exact family or qualified account selected on the speech page.
    pub provider: String,
    /// Draft model or an empty string for the provider default.
    pub model: String,
    /// Explicit voice or an empty string to use the launch choice.
    pub voice: String,
    /// Temporary speed multiplier; absent keeps the profile's saved rate.
    pub rate: Option<f64>,
    /// Temporary pitch adjustment; absent keeps the profile's saved pitch.
    pub pitch: Option<f64>,
}

/// Whole-utterance setup selection, independent of microphone consent.
#[derive(Clone)]
pub struct SetupHearing {
    /// Exact family or qualified account selected on the hearing page.
    pub provider: String,
    /// An untouched local selection keeps its saved model. An explicit empty
    /// string resets it to the account default, just like Launch.
    pub model: Option<String>,
}

pub(crate) fn valid_tts_rate(value: f64) -> bool {
    (0.25..=4.0).contains(&value)
}

pub(crate) fn valid_tts_pitch(value: f64) -> bool {
    (-20.0..=20.0).contains(&value)
}

pub(super) fn speech_choice<'a>(
    starter: &super::Starter,
    provider: &str,
    model: &'a str,
    voice: &'a str,
) -> Result<(&'a str, Option<&'a str>), OnboardingError> {
    let family = speech_engine(provider);
    let model = model.trim();
    let voice = voice.trim();
    if crate::engines::engine_selection(provider).is_none()
        || (!matches!(family, "kokoro-local" | "piper-local")
            && (is_local_model_path(model) || is_local_model_path(voice)))
    {
        return Err(OnboardingError::InvalidSpeech);
    }
    let model = if family == "kokoro-local" && model == "q4" {
        ""
    } else {
        model
    };
    let voice = if voice.is_empty() {
        starter.voice(provider)
    } else {
        Some(voice)
    };
    Ok((model, voice))
}

// A factory provider is not a request to leave a saved local account. Bind
// its exact qualifier for both review and preview; never project its file.
pub(super) fn inherit_local_account(draft: &mut Value, saved: Option<&HearingSettings>) {
    if let Some(saved) = saved {
        let provider = saved.active_provider.trim();
        if provider.starts_with("whisper-local:")
            && crate::engines::engine_selection(provider).is_some()
        {
            draft["sttProvider"] = Value::String(provider.to_owned());
        }
    }
}

// None leaves the entire saved selection alone, including a custom model
// path. An authored blank or browser factory label instead selects the default.
pub(super) fn hearing_choice<'a>(
    provider: &str,
    authored: Option<&'a str>,
    saved: Option<&HearingSettings>,
) -> Result<Option<(&'a str, bool)>, OnboardingError> {
    let model = authored.unwrap_or_default().trim();
    let local = hearing_engine(provider) == "whisper-local";
    if crate::engines::engine_selection(provider).is_none()
        || (!local && is_local_model_path(model))
    {
        return Err(OnboardingError::InvalidHearing);
    }
    if local
        && authored.is_none()
        && saved.is_some_and(|saved| saved.active_provider.trim() == provider)
    {
        return Ok(None);
    }
    let model = if local && model == "onnx-community/whisper-tiny" {
        ""
    } else {
        model
    };
    let reset = saved.map_or(Ok(false), |saved| {
        reset_custom_model(saved, provider, model)
    })?;
    Ok(Some((model, reset)))
}

// Preview and Launch must clear settings inherited from another route, but
// they must also refuse an unsafe local hint already on the selected account.
pub(super) fn reset_voice(saved: &SpeechSettings, provider: &str) -> Result<bool, OnboardingError> {
    if saved.active_provider.trim() != provider {
        return Ok(true);
    }
    if !matches!(speech_engine(provider), "kokoro-local" | "piper-local")
        && is_local_model_path(saved.voice.trim())
    {
        return Err(OnboardingError::InvalidSpeech);
    }
    Ok(false)
}

fn reset_custom_model(
    saved: &HearingSettings,
    provider: &str,
    model: &str,
) -> Result<bool, OnboardingError> {
    if saved.active_provider.trim() != provider || saved.active_model != model {
        return Ok(true);
    }
    if hearing_engine(provider) != "whisper-local"
        && model == "custom"
        && is_local_model_path(saved.active_custom_model.trim())
    {
        return Err(OnboardingError::InvalidHearing);
    }
    Ok(false)
}

impl SetupSpeech {
    pub(crate) fn apply(self, settings: &mut SpeechSettings) -> Result<(), OnboardingError> {
        let provider = self.provider.trim();
        let (model, voice) = speech_choice(
            super::Starter::selected(&self.starter),
            provider,
            &self.model,
            &self.voice,
        )?;
        if let Some(rate) = self.rate {
            if !valid_tts_rate(rate) {
                return Err(OnboardingError::InvalidSpeech);
            }
            settings.rate = rate;
        }
        if let Some(pitch) = self.pitch {
            if !valid_tts_pitch(pitch) {
                return Err(OnboardingError::InvalidSpeech);
            }
            settings.pitch = pitch;
        }
        if let Some(voice) = voice {
            voice.clone_into(&mut settings.voice);
        } else if reset_voice(settings, provider)? {
            settings.voice.clear();
        }
        provider.clone_into(&mut settings.active_provider);
        model.clone_into(&mut settings.active_model);
        Ok(())
    }
}

impl SetupHearing {
    pub(crate) fn apply(self, settings: &mut HearingSettings) -> Result<(), OnboardingError> {
        let provider = self.provider.trim();
        let Some((model, reset)) = hearing_choice(provider, self.model.as_deref(), Some(settings))?
        else {
            return Ok(());
        };
        if reset {
            settings.active_custom_model.clear();
        }
        provider.clone_into(&mut settings.active_provider);
        model.clone_into(&mut settings.active_model);
        Ok(())
    }
}

/// Suggest a setup preset for a known time to first token, in milliseconds.
/// This is a local choice, not a provider probe or a playback deadline.
pub fn pacing_preset_for_ttft(ttft_ms: i64) -> &'static str {
    match ttft_ms {
        ..800 => "snappy",
        800..=2500 => "balanced",
        _ => "deep",
    }
}

pub(super) fn pacing(draft: &Value) -> AiriPacingProfile {
    match draft.get("pacingPreset").and_then(Value::as_str) {
        Some("snappy") => AiriPacingProfile::Snappy,
        Some("deep") => AiriPacingProfile::DeepCot,
        _ => AiriPacingProfile::Balanced,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anima_core::settings::{HearingSettings, OnboardingSettings};
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
    use serde_json::json;

    use super::super::{starter_document, starters::Starter};
    use super::{initial_provider, OnboardingError, SetupHearing};
    use crate::engines::MANAGED_WHISPER_MODEL;

    #[test]
    fn hearing_preview_inherits_only_the_same_local_account() {
        let saved = HearingSettings {
            active_provider: "whisper-local:work".into(),
            active_model: MANAGED_WHISPER_MODEL.into(),
            ..Default::default()
        };
        let preview = |provider: &str, model: Option<&str>| {
            let mut settings = saved.clone();
            SetupHearing {
                provider: provider.into(),
                model: model.map(str::to_owned),
            }
            .apply(&mut settings)?;
            Ok::<_, OnboardingError>(settings)
        };
        assert_eq!(preview("whisper-local:work", None).unwrap(), saved);
        for (provider, model) in [
            ("whisper-local:work", Some("")),
            ("whisper-local:*", None),
            ("whisper-local", None),
            ("openai-audio-transcription:work", None),
        ] {
            let selected = preview(provider, model).unwrap();
            assert_eq!(selected.active_provider, provider);
            assert!(selected.active_model.is_empty());
        }
        assert!(matches!(
            preview(
                "openai-audio-transcription:work",
                Some(MANAGED_WHISPER_MODEL)
            ),
            Err(OnboardingError::InvalidHearing)
        ));
    }

    fn registry(ids: &[&str]) -> Database {
        let db = Database::open(Path::new(":memory:")).unwrap();
        let accounts = ProviderRepo::new(db.clone());
        for (index, id) in ids.iter().enumerate() {
            accounts
                .upsert_instance(&StoredProvider {
                    id: (*id).into(),
                    instance_id: index.to_string(),
                    kind: ProviderKind::OpenAiCompatible,
                    config: json!({}),
                    enabled: true,
                    updated_at: (ids.len() - index) as i64,
                    label: String::new(),
                    is_primary: true,
                })
                .unwrap();
        }
        db
    }

    #[test]
    fn native_default_precedes_registered_accounts_but_not_authored_ids() {
        let setup: OnboardingSettings = serde_json::from_value(json!({
            "onboarding/v3-draft": {"personaCardId":"default"}
        }))
        .unwrap();
        let starter = Starter::selected(setup.draft["personaCardId"].as_str().unwrap());
        for ids in [
            &[][..],
            &["webllm", "kilo", "groq"],
            &["web-llm", "kilo", "openai"],
        ] {
            let db = registry(ids);
            let provider = initial_provider(&db, &setup.draft, true).unwrap();
            let document = starter_document(
                starter,
                starter.name,
                &setup.draft,
                &provider,
                "default",
                starter.vessel,
            )
            .unwrap();
            assert_eq!(
                document["data"]["extensions"]["airi"]["generation"]["provider"],
                "apple-core-ai"
            );
            assert_eq!(document["data"]["tags"], json!(["starter", "default"]));
            assert_eq!(starter.voice("kokoro-local"), Some("af_bella"));
        }
        for (choice, ios, ids) in [
            ("groq", true, &["web-llm", "kilo"][..]),
            ("Groq", false, &[]),
            (" groq ", true, &["web-llm"]),
            (" ", false, &["kilo"]),
            (" groq ", true, &[]),
            ("Groq", false, &["kilo"]),
            ("custom", true, &["web-llm", "kilo"]),
            ("custom", false, &[]),
            ("apple-core-ai:personal", true, &["kilo"]),
            ("ollama:apple-core-ai", false, &["kilo"]),
        ] {
            let draft = json!({"llmProvider":choice});
            assert_eq!(
                initial_provider(&registry(ids), &draft, ios).unwrap(),
                choice
            );
        }
    }

    #[test]
    fn cleared_selection_uses_platform_or_registry_but_literal_saved_strings_survive() {
        for (ios, ids, expected) in [
            (true, &[][..], "apple-core-ai"),
            (false, &[], "openai"),
            (false, &["kilo"], "kilo"),
            (false, &["", "groq"], "groq"),
        ] {
            let db = registry(ids);
            for draft in [json!({}), json!({"llmProvider":null})] {
                assert_eq!(initial_provider(&db, &draft, ios).unwrap(), expected);
            }
            let explicit = json!({"llmProvider":""});
            assert_eq!(initial_provider(&db, &explicit, ios).unwrap(), "");
        }
    }

    #[test]
    fn quick_start_priority_considers_every_preferred_id_but_only_the_first_fallback() {
        let db = registry(&["web-llm", "kilo"]);
        let authored = json!({"llmProvider":"groq"});
        assert_eq!(initial_provider(&db, &authored, true).unwrap(), "groq");
        let draft = json!({});
        assert_eq!(
            initial_provider(&db, &draft, true).unwrap(),
            "apple-core-ai"
        );
        let db = registry(&["kilo"]);
        let literal = json!({"llmProvider":""});
        assert_eq!(initial_provider(&db, &literal, false).unwrap(), "");
        assert_eq!(initial_provider(&db, &draft, false).unwrap(), "kilo");
        for aliases in [
            &["web-llm"][..],
            &["webllm"],
            &["", "", "webllm"],
            &["web-rwkv", "apple-core-ai", "moondream-local", "blip-local"],
        ] {
            assert!(matches!(
                initial_provider(&registry(aliases), &draft, false),
                Err(OnboardingError::InvalidReasoning)
            ));
        }
        let cases: &[(&[&str], &str)] = &[
            (&["webllm", "ollama"], "ollama"),
            (&["lm-studio", "web-llm"], "lm-studio"),
            (&["groq", "kilo"], "kilo"),
            (&["kilo", "openai"], "kilo"),
            (&["groq", "anthropic"], "groq"),
            (&["anthropic", "groq"], "groq"),
            (
                &["google-generative-ai", "whisper-local", "ollama"],
                "ollama",
            ),
            (&["", "groq"], "groq"),
            (&["", "kilo"], "kilo"),
            (&["", ""], "openai"),
            (&[" ", "groq"], "groq"),
            (&[" groq"], " groq"),
            (&["groq"], "groq"),
            (&[""], "openai"),
            (&[], "openai"),
        ];
        for &(ids, expected) in cases {
            assert_eq!(
                initial_provider(&registry(ids), &draft, false).unwrap(),
                expected,
                "{ids:?}"
            );
        }
    }

    #[test]
    fn preferred_ids_are_case_sensitive_and_never_trimmed_or_fuzzy_matched() {
        let draft = json!({});
        for variant in [
            "WEB-LLM", "Web-LLM", "WEBLLM", "Webllm", " web-llm", "web-llm ", "web_llm", "KILO",
            "Kilo", " kilo", "kilo ", "kilos",
        ] {
            let db = registry(&["groq", variant]);
            assert_eq!(
                initial_provider(&db, &draft, false).unwrap(),
                "groq",
                "{variant:?}"
            );
        }
        let db = registry(&["groq", "anthropic", "kilo"]);
        assert_eq!(initial_provider(&db, &draft, false).unwrap(), "kilo");
    }

    #[test]
    fn inactive_primaries_do_not_seed_their_compatible_siblings() {
        let db = registry(&["custom", "kilo", "groq"]);
        db.with_connection(|connection| {
            connection.execute_batch(
                "UPDATE providers SET kind = 'google-gemini' WHERE id = 'custom';
                 UPDATE providers SET enabled = 0 WHERE id = 'kilo';
                 INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
                 SELECT id, 'open-ai-compatible', '{}', 1, 99, '', '', 0 FROM providers
                 WHERE id IN ('custom', 'kilo');",
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(initial_provider(&db, &json!({}), false).unwrap(), "groq");
    }

    #[test]
    fn unreadable_registry_is_not_empty_and_does_not_block_an_explicit_choice() {
        let db = registry(&["groq", "kilo"]);
        db.with_connection(|connection| {
            connection.execute("UPDATE providers SET id = X'FF' WHERE id = 'groq'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            initial_provider(&db, &json!({}), false),
            Err(OnboardingError::Store)
        ));
        let draft = json!({"llmProvider":"chosen:work"});
        assert_eq!(initial_provider(&db, &draft, false).unwrap(), "chosen:work");
        assert_eq!(
            initial_provider(&db, &json!({}), true).unwrap(),
            "apple-core-ai"
        );
    }
}
