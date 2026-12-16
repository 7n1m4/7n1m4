// SPDX-License-Identifier: MIT
pub mod core;
pub mod provider_validation;

#[cfg(test)]
mod tdd_w041_tests {
    use super::core::{
        mask_argv, mask_secret_arg, normalize_speech_provider_id, sanitize_provider_error,
        settings_section_names, settings_section_requires_actions, MCP_SECRET_MASK,
        SPEECH_SYNTHESIZE_ALLOWED,
    };
    use super::provider_validation::{
        config_hash, ProviderValidationState, HASH_ALGORITHM, SETTINGS_KEY,
    };
    use std::collections::BTreeSet;

    #[test]
    fn crate_root_settings_registry_and_action_gate_agree() {
        let names: Vec<&str> = settings_section_names().collect();
        assert!(!names.is_empty());
        // No duplicate wire keys: a duplicate would make settings.get/set
        // routing ambiguous for gateway consumers.
        let unique: BTreeSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "duplicate section names: {names:?}");
        for expected in ["general", "chat", "mcp", "discord", "twitter", "voices"] {
            assert!(names.contains(&expected), "missing section {expected}");
        }
        // Deliberately unregistered on this build (see settings_sections! note).
        assert!(!names.contains(&"local-llm"));
        assert!(!names.contains(&""));

        // Secret-bearing sections require the allowActions opt-in; public
        // sections and unknown names (fail-closed elsewhere) do not.
        for section in ["mcp", "discord", "twitter"] {
            assert!(settings_section_requires_actions(section), "{section}");
        }
        for section in ["general", "chat", "voices", "bogus-section", "", "MCP"] {
            assert!(
                !settings_section_requires_actions(section),
                "{section:?} must not be gated"
            );
        }
    }

    #[test]
    fn crate_root_sanitizer_scrubs_each_credential_marker_and_caps_length() {
        for (input, secret) in [
            ("GET /v1?key=S3CR3T-KEY denied", "S3CR3T-KEY"),
            ("upstream apikey=ABC123 failed", "ABC123"),
            ("upstream api_key=XYZ789 failed", "XYZ789"),
            ("upstream token=TOK42 failed", "TOK42"),
            ("upstream access_token=ACC99 failed", "ACC99"),
            ("401 Bearer eyJhbGciOi-secret denied", "eyJhbGciOi-secret"),
        ] {
            let out = sanitize_provider_error(input);
            assert!(!out.contains(secret), "{input:?} leaked in {out:?}");
            assert!(out.contains("***"), "no mask in {out:?} for {input:?}");
        }
        // Control characters collapse to single-space separators, and the
        // wire reason is hard-capped at 300 chars.
        assert_eq!(sanitize_provider_error("a\tb\nc\x07d"), "a b c d");
        assert_eq!(sanitize_provider_error("  spaced   out  "), "spaced out");
        let long = sanitize_provider_error(&"x".repeat(400));
        assert_eq!(long.chars().count(), 300);
        assert_eq!(sanitize_provider_error(""), "");
    }

    #[test]
    fn crate_root_masking_reexports_preserve_flags_and_env_refs() {
        // Bare secret flag masks the following element only; an env-var
        // reference is pass-through in both bare and equals forms.
        let items = serde_json::json!([
            "--token", "s3cr3t", "--model", "gpt-4", "${TOKEN}",
            "--api-key=abc123", "--token=${TOKEN}", "plain-positional", 42
        ]);
        let masked = mask_argv(items.as_array().unwrap(), |v| v.clone());
        assert_eq!(
            serde_json::Value::Array(masked),
            serde_json::json!([
                "--token", MCP_SECRET_MASK, "--model", "gpt-4", "${TOKEN}",
                format!("--api-key={MCP_SECRET_MASK}"),
                "--token=${TOKEN}", "plain-positional", 42
            ])
        );
        assert_eq!(
            mask_secret_arg("--password=hunter2"),
            format!("--password={MCP_SECRET_MASK}")
        );
        assert_eq!(mask_secret_arg("just-a-path"), "just-a-path");
        assert_eq!(MCP_SECRET_MASK, "********");

        // Stateful two-token masking must not consume the element after an
        // env-var value: the element following ${TOKEN} stays visible.
        let items = serde_json::json!(["--token", "${MY_TOKEN}", "visible"]);
        let masked = mask_argv(items.as_array().unwrap(), |v| v.clone());
        assert_eq!(
            serde_json::Value::Array(masked),
            serde_json::json!(["--token", "${MY_TOKEN}", "visible"])
        );
    }

    #[test]
    fn crate_root_provider_validation_hash_and_state_shape() {
        assert_eq!(SETTINGS_KEY, "settings/provider-validation");
        assert_eq!(HASH_ALGORITHM, "sha256-v1");

        // Length-delimited canonical encoding: shifting a boundary between
        // adjacent fields must change the digest (no concatenation collision),
        // while key order alone must not.
        let left = serde_json::json!({ "base": "ab", "model": "c" });
        let right = serde_json::json!({ "base": "a", "model": "bc" });
        let reordered = serde_json::json!({ "model": "c", "base": "ab" });
        assert_ne!(config_hash(&left), config_hash(&right));
        assert_eq!(config_hash(&left), config_hash(&reordered));

        let hash = config_hash(&serde_json::json!({ "apiKey": "sk-1" }));
        assert_eq!(hash.algorithm, HASH_ALGORITHM);
        assert_eq!(hash.value.len(), 64);
        assert!(hash.value.bytes().all(|b| b.is_ascii_hexdigit()));

        // Wire shape: camelCase keys, no lastValidated when unknown, and no
        // credential-bearing field names ever serialized.
        let state = ProviderValidationState {
            instance_id: "openai:*".to_string(),
            is_configured: true,
            validated: false,
            validation_bypassed: true,
            hash: hash.clone(),
            last_validated: None,
        };
        let value = serde_json::to_value(&state).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(
            obj.get("instanceId").and_then(|v| v.as_str()),
            Some("openai:*")
        );
        assert_eq!(obj.get("isConfigured"), Some(&serde_json::json!(true)));
        assert_eq!(obj.get("validationBypassed"), Some(&serde_json::json!(true)));
        assert!(!obj.contains_key("lastValidated"));
        for forbidden in ["apiKey", "config", "secret", "token"] {
            assert!(!obj.contains_key(forbidden), "state leaked {forbidden}");
        }
        // Round-trip restores the exact state (validated flag included).
        let back: ProviderValidationState = serde_json::from_value(value).unwrap();
        assert_eq!(back, state);
    }

    #[test]
    fn crate_root_speech_aliases_normalize_into_allowed_table() {
        // Every TS alias normalizes to an id the synthesize gate admits, so
        // validate/capabilities/synthesize cannot drift on alias handling.
        for (alias, canonical) in [
            ("kokoro", "kokoro-local"),
            ("elevenlabs-native", "elevenlabs"),
            ("moss", "moss-nano-local"),
            ("pocket", "pocket-tts-local"),
            ("ming3", "ming3-local"),
        ] {
            assert_eq!(normalize_speech_provider_id(alias), canonical, "{alias}");
            assert!(
                SPEECH_SYNTHESIZE_ALLOWED.contains(&canonical),
                "{alias} -> {canonical} not admitted"
            );
        }
        // Whitespace is trimmed; unknown and differently-cased ids pass
        // through unchanged (gate then rejects them honestly).
        assert_eq!(normalize_speech_provider_id("  kokoro  "), "kokoro-local");
        assert_eq!(normalize_speech_provider_id("totally-bogus"), "totally-bogus");
        assert_eq!(normalize_speech_provider_id("Kokoro"), "Kokoro");
        assert!(!SPEECH_SYNTHESIZE_ALLOWED.contains(&"Kokoro"));

        // The admission table itself has no duplicates to hide behind.
        let unique: BTreeSet<&&str> = SPEECH_SYNTHESIZE_ALLOWED.iter().collect();
        assert_eq!(unique.len(), SPEECH_SYNTHESIZE_ALLOWED.len());
        assert!(SPEECH_SYNTHESIZE_ALLOWED.contains(&"speech-noop"));
    }
}
