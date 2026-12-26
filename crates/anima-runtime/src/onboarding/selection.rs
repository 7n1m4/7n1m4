// SPDX-License-Identifier: MIT
//! First-run preferences are local choices, not checks of provider readiness.

use std::borrow::Cow;

use anima_core::cards::AiriPacingProfile;
use anima_store::Database;
use serde_json::Value;

use super::OnboardingError;

pub(super) fn initial_provider<'a>(
    db: &Database,
    draft: &'a Value,
    ios: bool,
) -> Result<Cow<'a, str>, OnboardingError> {
    // Clearing the wizard control removes the key. A string in an imported
    // draft is already an explicit selection, including a literal empty pair.
    if let Some(id) = draft.get("llmProvider").and_then(Value::as_str) {
        return Ok(Cow::Borrowed(id));
    }
    if ios {
        return Ok(Cow::Borrowed("apple-core-ai"));
    }

    // Read only IDs, in the same order as the account list. Do not load
    // credentials, probe providers, or silently skip a blank first entry.
    db.with_connection(|connection| {
        let mut statement =
            connection.prepare("SELECT id FROM providers ORDER BY updated_at DESC")?;
        let mut rows = statement.query([])?;
        let mut choice = Cow::Borrowed("openai");
        let mut first = true;
        while let Some(row) = rows.next()? {
            match row.get_ref(0)?.as_str()? {
                "web-llm" | "webllm" => return Ok(Cow::Borrowed("web-llm")),
                "kilo" => choice = Cow::Borrowed("kilo"),
                id if first && !id.is_empty() => choice = Cow::Owned(id.to_owned()),
                _ => {}
            }
            first = false;
        }
        Ok(choice)
    })
    .map_err(|_| OnboardingError::Store)
}

// Only use an engine family to interpret local model hints and starter voice
// slots. The provider preference itself retains its exact account identity.
pub(super) fn speech_engine(provider: &str) -> &str {
    crate::engines::normalize_speech(crate::engines::split_selection(provider).0)
}

pub(super) fn hearing_engine(provider: &str) -> &str {
    crate::engines::split_selection(provider).0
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

    use anima_core::settings::OnboardingSettings;
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
    use serde_json::json;

    use super::super::{starter_document, starters::Starter};
    use super::{initial_provider, OnboardingError};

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
                    is_primary: false,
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
            (false, &["", "groq"], "openai"),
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
        let cases: &[(&[&str], &str)] = &[
            (&["kilo", "web-llm"], "web-llm"),
            (&["groq", "webllm"], "web-llm"),
            (&["", "", "webllm"], "web-llm"),
            (&["groq", "anthropic", "web-llm"], "web-llm"),
            (&["kilo", "webllm"], "web-llm"),
            (&["openai", "web-llm"], "web-llm"),
            (&["webllm", "kilo"], "web-llm"),
            (&["groq", "kilo"], "kilo"),
            (&["kilo", "openai"], "kilo"),
            (&["groq", "anthropic"], "groq"),
            (&["", "groq"], "openai"),
            (&["", "kilo"], "kilo"),
            (&["", "webllm"], "web-llm"),
            (&["", ""], "openai"),
            (&[" ", "groq"], " "),
            (&[" groq"], " groq"),
            (&["groq"], "groq"),
            (&["web-llm"], "web-llm"),
            (&["webllm"], "web-llm"),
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
