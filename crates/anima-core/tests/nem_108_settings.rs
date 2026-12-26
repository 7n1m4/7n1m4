// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::settings`. Uses only exported items and isolated temp dirs.
//!
//! Covers: partial merge filling missing fields from defaults, secret
//! projection/stripping (Discord token, Twitter credentials), unknown
//! section rejection (bad enums, wrong types, malformed blobs), and default
//! values round-tripping through the store.

use anima_core::settings::{
    ChatSendMode, ChatSettings, ChatSuggestMode, DiscordSettings, GeneralSettings, HearingSettings,
    SettingsSection, SettingsStore, SpeechSettings, ThemeSettings, TwitterSettings, VisionSettings,
};
use anima_core::CoreEvent;
use anima_store::Database;
use serde_json::{json, Map, Value};
use tempfile::Builder;
use tokio::sync::broadcast;

fn new_store(
    label: &str,
) -> (
    tempfile::TempDir,
    SettingsStore,
    broadcast::Receiver<CoreEvent>,
) {
    let dir = Builder::new()
        .prefix(label)
        .tempdir()
        .expect("failed to create isolated temp dir");
    let db = Database::open(&dir.path().join("settings.sqlite")).expect("open db");
    let (tx, rx) = broadcast::channel(16);
    let store = SettingsStore::new(db, tx);
    (dir, store, rx)
}

// ============================================================================
// Partial merge: missing fields fall back to defaults
// ============================================================================

#[test]
fn partial_blob_fills_missing_from_defaults() {
    let (_dir, store, _rx) = new_store("nem108-partial");

    // A thin client's partial settings.set omits most fields.
    store
        .save("settings/chat", &json!({ "sendMode": "ctrl-enter" }))
        .unwrap();

    let chat = store.load_section::<ChatSettings>().unwrap();
    assert_eq!(chat.send_mode, ChatSendMode::CtrlEnter);
    // Omitted fields fall back to their documented defaults.
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 600_000);

    // A second partial write on a different section does not disturb it.
    store
        .save("settings/theme", &json!({ "hue": 10.0 }))
        .unwrap();
    let theme = store.load_section::<ThemeSettings>().unwrap();
    assert_eq!(theme.hue, 10.0);
    assert!(theme.dark);
    assert_eq!(theme.chroma_multiplier, 1.0);
    assert!(!theme.hue_dynamic);
}

// ============================================================================
// Secret projection/stripping
// ============================================================================

#[test]
fn discord_public_view_strips_token() {
    let discord = DiscordSettings {
        token: "MT-DISCORD-SECRET".to_string(),
        enabled: true,
        chat_mode: "steer".to_string(),
        ..DiscordSettings::default()
    };

    let view = discord.public_view();
    let wire = serde_json::to_value(&view).unwrap();

    assert!(wire.get("token").is_none(), "token must not be projected");
    assert!(!wire.to_string().contains("MT-DISCORD-SECRET"));
    assert_eq!(wire["hasToken"], true);
    assert_eq!(wire["enabled"], true);
    assert_eq!(wire["chatMode"], "steer");
    assert_eq!(wire["executionMode"], "local");

    // Empty token => hasToken is false.
    let empty_view = DiscordSettings::default().public_view();
    let empty_wire = serde_json::to_value(&empty_view).unwrap();
    assert_eq!(empty_wire["hasToken"], false);
}

#[test]
fn twitter_public_view_strips_credentials() {
    let twitter = TwitterSettings {
        enabled: true,
        api_key: "consumer-key".to_string(),
        api_secret: "consumer-secret".to_string(),
        access_token: "access-token".to_string(),
        access_token_secret: "access-secret".to_string(),
    };

    let view = twitter.public_view();
    let wire = serde_json::to_value(&view).unwrap();

    for field in ["apiKey", "apiSecret", "accessToken", "accessTokenSecret"] {
        assert!(wire.get(field).is_none(), "{field} must not be projected");
    }
    let raw = wire.to_string();
    for leak in [
        "consumer-key",
        "consumer-secret",
        "access-token",
        "access-secret",
    ] {
        assert!(!raw.contains(leak), "credential leaked: {leak}");
    }
    assert_eq!(wire["hasApiKey"], true);
    assert_eq!(wire["hasApiSecret"], true);
    assert_eq!(wire["hasAccessToken"], true);
    assert_eq!(wire["hasAccessTokenSecret"], true);
    assert_eq!(wire["enabled"], true);

    // Empty credentials => all has_* flags are false.
    let empty_view = TwitterSettings::default().public_view();
    let empty_wire = serde_json::to_value(&empty_view).unwrap();
    assert_eq!(empty_wire["hasApiKey"], false);
    assert_eq!(empty_wire["hasApiSecret"], false);
    assert_eq!(empty_wire["hasAccessToken"], false);
    assert_eq!(empty_wire["hasAccessTokenSecret"], false);
}

// ============================================================================
// Unknown section rejection
// ============================================================================

#[test]
fn invalid_enum_and_type_values_rejected() {
    // Unknown enum literals are rejected, not silently normalized.
    assert!(serde_json::from_value::<HearingSettings>(json!({ "detectionMode": "auto" })).is_err());
    assert!(serde_json::from_value::<VisionSettings>(json!({ "strategy": "sideways" })).is_err());

    // Wrong field types are rejected rather than coerced.
    assert!(serde_json::from_value::<HearingSettings>(json!({ "vadThreshold": "high" })).is_err());
    assert!(
        serde_json::from_value::<VisionSettings>(json!({ "contextWindow": "several" })).is_err()
    );
    assert!(serde_json::from_value::<SpeechSettings>(json!({ "rate": "fast" })).is_err());

    // A malformed stored blob is an error, not a silent default fallback.
    let (_dir, store, _rx) = new_store("nem108-malformed");
    store
        .save("bad/key", &json!({ "streamIdleTimeoutMs": "not-a-number" }))
        .unwrap();
    assert!(store.load_opt::<ChatSettings>("bad/key").is_err());
}

// ============================================================================
// Default values round-trip through the store
// ============================================================================

#[test]
fn default_settings_round_trip_through_store() {
    let (_dir, store, _rx) = new_store("nem108-roundtrip");

    let general = GeneralSettings::default();
    assert_eq!(general.language, "");
    assert!(general.disable_transitions);
    assert!(general.use_page_specific_transitions);
    assert!(!general.remote_sync_enabled);
    assert!(!general.websocket_secure_enabled);
    assert!(!general.autostart);

    store.save_section(&general).unwrap();
    assert_eq!(
        store.load::<Value>("settings/general").unwrap(),
        json!({
            "language":"", "disableTransitions":true, "usePageSpecificTransitions":true,
            "remoteSyncEnabled":false, "websocketSecureEnabled":false, "autostart":false
        })
    );
    let reloaded = store.load_section::<GeneralSettings>().unwrap();
    assert_eq!(reloaded, general);

    let theme = ThemeSettings::default();
    assert_eq!(theme.hue, 220.44);
    assert_eq!(theme.chroma_multiplier, 1.0);
    assert!(!theme.hue_dynamic);
    assert!(theme.dark);

    store.save_section(&theme).unwrap();
    assert_eq!(
        store.load::<Value>("settings/theme").unwrap(),
        json!({
            "hue":220.44, "hueDynamic":false, "chromaMultiplier":1.0, "dark":true
        })
    );
    let reloaded = store.load_section::<ThemeSettings>().unwrap();
    assert_eq!(reloaded, theme);

    store
        .save(
            "settings/general",
            &json!({
                "language":"es-419", "disableTransitions":false, "autostart":true
            }),
        )
        .unwrap();
    let legacy = store.load_section::<GeneralSettings>().unwrap();
    assert_eq!(legacy.language, "es-419");
    assert!(!legacy.disable_transitions);
    assert!(legacy.autostart);
    assert!(legacy.use_page_specific_transitions);
    assert!(!legacy.remote_sync_enabled);
    assert!(!legacy.websocket_secure_enabled);
    store
        .save("settings/theme", &json!({"dark":false}))
        .unwrap();
    let light = store.load_section::<ThemeSettings>().unwrap();
    assert!(!light.dark);
    assert_eq!(light.hue, 220.44);
    assert_eq!(light.chroma_multiplier, 1.0);
    assert!(!light.hue_dynamic);
    assert_ne!(light, theme);
}

#[test]
fn saved_palette_fields_keep_explicit_zero_and_independent_defaults() {
    let (_dir, store, _rx) = new_store("theme-fields");
    for (fixture, expected) in [
        (json!({}), (220.44, false, 1.0, true)),
        (
            json!({"dark":false,"chromaMultiplier":0.5}),
            (220.44, false, 0.5, false),
        ),
        (
            json!({"hue":210.5,"hueDynamic":true,"chromaMultiplier":1.3,"dark":false}),
            (210.5, true, 1.3, false),
        ),
        (
            json!({"hue":10.0,"hueDynamic":true,"chromaMultiplier":0.0,"dark":false}),
            (10.0, true, 0.0, false),
        ),
    ] {
        store.save("settings/theme", &fixture).unwrap();
        let theme = store.load_section::<ThemeSettings>().unwrap();
        assert_eq!(
            (
                theme.hue,
                theme.hue_dynamic,
                theme.chroma_multiplier,
                theme.dark
            ),
            expected
        );
        assert_eq!(
            ThemeSettings::for_display(fixture.as_object().unwrap()),
            theme
        );
    }
    let saved = ThemeSettings {
        hue: 210.5,
        hue_dynamic: true,
        chroma_multiplier: 1.3,
        dark: false,
    };
    store.save_section(&saved).unwrap();
    assert_eq!(
        store.load::<Value>("settings/theme").unwrap(),
        json!({
            "hue":210.5, "hueDynamic":true, "chromaMultiplier":1.3, "dark":false
        })
    );
}

#[test]
fn damaged_theme_members_recover_only_for_display_and_leave_storage_intact() {
    let (_dir, store, _rx) = new_store("theme-recovery");
    let defaults = (220.44, false, 1.0, true);
    for (fixture, expected) in [
        // serde_json persists a non-finite number as null, not a JSON NaN token.
        (
            json!({"hue":"not-a-number","hueDynamic":"yes","chromaMultiplier":f64::NAN,"dark":1}),
            defaults,
        ),
        (
            json!({"hue":"blue","hueDynamic":"yes","chromaMultiplier":null,"dark":42}),
            defaults,
        ),
        (
            json!({"hue":"not-a-number","chromaMultiplier":0.0,"dark":false}),
            (220.44, false, 0.0, false),
        ),
        (
            json!({"hue":12.5,"hueDynamic":true,"chromaMultiplier":"not a number","dark":false,"futureKey":"keep-me"}),
            (12.5, true, 1.0, false),
        ),
        (
            json!({"hue":15,"hueDynamic":1,"chromaMultiplier":0.5,"dark":"false"}),
            (15.0, false, 0.5, true),
        ),
    ] {
        store.save("settings/theme", &fixture).unwrap();
        let fields = store.load::<Map<String, Value>>("settings/theme").unwrap();
        let theme = ThemeSettings::for_display(&fields);
        assert_eq!(
            (
                theme.hue,
                theme.hue_dynamic,
                theme.chroma_multiplier,
                theme.dark
            ),
            expected
        );
        assert!(store.load_section::<ThemeSettings>().is_err());
        assert_eq!(store.load::<Value>("settings/theme").unwrap(), fixture);
    }
}

#[test]
fn fresh_store_reloads_over_same_db() {
    let dir = Builder::new()
        .prefix("nem108-fresh")
        .tempdir()
        .expect("failed to create isolated temp dir");
    let path = dir.path().join("shared.sqlite");

    let chat = ChatSettings {
        suggest_mode: ChatSuggestMode::Disabled,
        stream_idle_timeout_ms: 7,
        ..ChatSettings::default()
    };
    {
        let (tx, _rx) = broadcast::channel(8);
        let s1 = SettingsStore::new(Database::open(&path).unwrap(), tx);
        s1.save_section(&chat).unwrap();
    }

    // A fresh store handle over the same DB file reads the persisted value.
    let (tx2, _rx2) = broadcast::channel(8);
    let s2 = SettingsStore::new(Database::open(&path).unwrap(), tx2);
    assert_eq!(s2.load_section::<ChatSettings>().unwrap(), chat);
    assert_eq!(
        s2.list_keys(Some("settings/")).unwrap(),
        vec!["settings/chat".to_string()]
    );
}

// `SettingsSection::KEY` constants match the documented names.
#[test]
fn section_keys_match_documented_names() {
    assert_eq!(GeneralSettings::KEY, "settings/general");
    assert_eq!(ChatSettings::KEY, "settings/chat");
    assert_eq!(ThemeSettings::KEY, "settings/theme");
    assert_eq!(DiscordSettings::KEY, "settings/discord");
    assert_eq!(TwitterSettings::KEY, "settings/twitter");
    assert_eq!(HearingSettings::KEY, "settings/hearing");
    assert_eq!(VisionSettings::KEY, "settings/vision");
}
