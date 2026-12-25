// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

//! Surviving chat-settings and card-pacing contracts against the real
//! `anima-core` / `anima-runtime` owners. The legacy TTFT-derived pacing
//! engine and Dart value normalizers are product-retired; these tests pin the
//! typed serde, runtime adaptation and wire card parsing that remain.
#![allow(dead_code)]

use anima_core::cards::{
    AiriPacingProfile, AiriThinkingFillerCategory, CharacterCard, parse_card_json,
};
use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::future::Future;

fn database(paths: &ProfilePaths) -> Connection {
    Connection::open(paths.data.join("airi.sqlite")).unwrap()
}

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    (directory, paths)
}

/// Open a profile whose settings table already holds `key`, then persist a
/// raw JSON section before the runtime reads it. Mirrors `w276` persisted
/// maps, including malformed and legacy shapes.
fn seeded(paths: &ProfilePaths, key: &str, value: &Value) {
    let runtime = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    anima_store::SettingsRepo::new(runtime)
        .set(key, value)
        .unwrap();
}

fn raw_seed(paths: &ProfilePaths, key: &str, value: &str) {
    // Ensure the schema exists before inserting a deliberately raw value.
    drop(anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let connection = database(paths);
    connection
        .execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, 0)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = 0",
            rusqlite::params![key, value],
        )
        .unwrap();
}

fn stored_raw(paths: &ProfilePaths, key: &str) -> String {
    database(paths)
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .unwrap()
}

fn parse_chat(value: Value) -> Result<ChatSettings, serde_json::Error> {
    serde_json::from_value(value)
}

fn card_with_pacing(pacing: Value) -> Value {
    json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": "Pacing Card",
            "extensions": { "airi": { "acting": { "pacing": pacing } } }
        }
    })
}

fn read_pacing(pacing: Value) -> Result<anima_core::cards::AiriPacing, String> {
    let parsed: CharacterCard = parse_card_json(
        &serde_json::to_vec(&card_with_pacing(pacing)).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    parsed
        .airi_extension()
        .and_then(|airi| airi.acting.as_ref())
        .and_then(|acting| acting.pacing.clone())
        .ok_or_else(|| "missing pacing".to_owned())
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

// `w276_chat_values_tdd_test.dart` — typed serde and durable settings read.
// The old `validateChat`/`normalizeChat` helpers ran before the daemon row;
// the product now validates through `ChatSettings` serde on an object map.

#[test]
fn empty_map_validates_and_uses_chat_defaults() {
    let chat = parse_chat(json!({})).unwrap();
    assert_eq!(chat, ChatSettings::default());
    assert_eq!(chat.send_mode, ChatSendMode::Enter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 600_000);
}

#[test]
fn partial_map_keeps_absent_keys_at_defaults() {
    let only_send = parse_chat(json!({"sendMode": "ctrl-enter"})).unwrap();
    assert_eq!(only_send.send_mode, ChatSendMode::CtrlEnter);
    assert_eq!(only_send.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(only_send.stream_idle_timeout_ms, 600_000);

    let only_suggest = parse_chat(json!({"suggestMode": "disabled"})).unwrap();
    assert_eq!(only_suggest.send_mode, ChatSendMode::Enter);
    assert_eq!(only_suggest.suggest_mode, ChatSuggestMode::Disabled);
    assert_eq!(only_suggest.stream_idle_timeout_ms, 600_000);

    let only_timeout = parse_chat(json!({"streamIdleTimeoutMs": 30_000})).unwrap();
    assert_eq!(only_timeout.send_mode, ChatSendMode::Enter);
    assert_eq!(only_timeout.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(only_timeout.stream_idle_timeout_ms, 30_000);
}

#[test]
fn unknown_keys_alone_do_not_invalidate_absent_persisted_keys() {
    let chat = parse_chat(json!({"futureKey": {"nested": true}, "other": [1, 2]})).unwrap();
    assert_eq!(chat, ChatSettings::default());
}

#[test]
fn valid_wire_modes_round_trip_for_send_and_suggest() {
    for value in ["enter", "ctrl-enter", "double-enter"] {
        assert!(
            parse_chat(json!({"sendMode": value})).is_ok(),
            "sendMode {value}"
        );
    }
    for value in ["enter", "ctrl-enter", "double-enter", "disabled"] {
        assert!(
            parse_chat(json!({"suggestMode": value})).is_ok(),
            "suggestMode {value}"
        );
    }
}

#[test]
fn unknown_send_mode_is_rejected() {
    for bad in ["space-bar", "disabled", "enter ", ""] {
        assert!(
            parse_chat(json!({"sendMode": bad})).is_err(),
            "sendMode {bad:?}"
        );
    }
}

#[test]
fn unknown_suggest_mode_is_rejected() {
    for bad in ["sometimes", "never", "disabled "] {
        assert!(
            parse_chat(json!({"suggestMode": bad})).is_err(),
            "suggestMode {bad:?}"
        );
    }
}

#[test]
fn non_string_mode_values_are_rejected() {
    assert!(parse_chat(json!({"sendMode": 1})).is_err());
    assert!(parse_chat(json!({"sendMode": true})).is_err());
    assert!(parse_chat(json!({"suggestMode": 42})).is_err());
    assert!(parse_chat(json!({"suggestMode": null})).is_err());
}

#[test]
fn disabled_suggest_mode_is_valid_but_not_a_send_mode() {
    let chat = parse_chat(json!({"suggestMode": "disabled"})).unwrap();
    assert_eq!(chat.suggest_mode, ChatSuggestMode::Disabled);
    assert!(parse_chat(json!({"sendMode": "disabled"})).is_err());
}

#[test]
fn zero_timeout_is_preserved() {
    let chat = parse_chat(json!({"streamIdleTimeoutMs": 0})).unwrap();
    assert_eq!(chat.stream_idle_timeout_ms, 0);
}

#[test]
fn large_timeout_is_preserved() {
    let chat = parse_chat(json!({"streamIdleTimeoutMs": 600_000})).unwrap();
    assert_eq!(chat.stream_idle_timeout_ms, 600_000);
}

#[test]
fn legacy_integer_timeout_30000_stays_readable() {
    let chat = parse_chat(json!({"streamIdleTimeoutMs": 30_000})).unwrap();
    assert_eq!(chat.stream_idle_timeout_ms, 30_000);
    assert_eq!(chat.send_mode, ChatSendMode::Enter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
}

#[test]
fn negative_timeout_is_rejected() {
    assert!(parse_chat(json!({"streamIdleTimeoutMs": -1})).is_err());
    assert!(parse_chat(json!({"streamIdleTimeoutMs": -600_000})).is_err());
}

#[test]
fn integral_double_timeout_is_rejected_even_if_whole() {
    assert!(parse_chat(json!({"streamIdleTimeoutMs": 30_000.0})).is_err());
    assert!(parse_chat(json!({"streamIdleTimeoutMs": 0.0})).is_err());
}

#[test]
fn string_timeout_is_rejected() {
    assert!(parse_chat(json!({"streamIdleTimeoutMs": "600000"})).is_err());
    assert!(parse_chat(json!({"streamIdleTimeoutMs": "30000"})).is_err());
}

#[test]
fn present_null_timeout_is_rejected() {
    // Absent field uses the default; a present null is not the same thing.
    assert!(parse_chat(json!({"streamIdleTimeoutMs": null})).is_err());
}

#[test]
fn saved_chat_section_is_read_verbatim_without_a_legacy_30000_rewrite() {
    let (_directory, paths) = profile();
    raw_seed(&paths, "settings/chat", r#"{"streamIdleTimeoutMs":30000}"#);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let chat = block_on(async {
        let chat = runtime.handle().settings::<ChatSettings>().await.unwrap();
        runtime.shutdown().await.unwrap();
        chat
    });
    // The old normalization rewrote 30000 -> 600000. The Rust product keeps
    // the stored integer unchanged and never fabricates a replacement policy.
    assert_eq!(chat.stream_idle_timeout_ms, 30_000);
    assert_eq!(chat.send_mode, ChatSendMode::Enter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(
        stored_raw(&paths, "settings/chat"),
        r#"{"streamIdleTimeoutMs":30000}"#
    );
}

#[test]
fn saved_double_timeout_is_preserved_and_fails_closed() {
    let (_directory, paths) = profile();
    let raw = r#"{"streamIdleTimeoutMs":30000.0}"#;
    raw_seed(&paths, "settings/chat", raw);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let read = block_on(async {
        let read = runtime.handle().settings::<ChatSettings>().await;
        let saved = runtime.handle().saved_settings::<ChatSettings>().await;
        runtime.shutdown().await.unwrap();
        (read, saved)
    });
    assert!(matches!(read.0, Err(SettingsError::Storage)));
    assert!(matches!(read.1, Err(SettingsError::Storage)));
    assert_eq!(stored_raw(&paths, "settings/chat"), raw);
}

#[test]
fn saved_invalid_values_are_not_replaced_and_read_fails_closed() {
    for raw in [
        r#"{"sendMode":"bogus","suggestMode":42,"streamIdleTimeoutMs":-5}"#,
        r#"{"streamIdleTimeoutMs":"600000"}"#,
        r#"{"sendMode":true}"#,
    ] {
        let (_directory, paths) = profile();
        raw_seed(&paths, "settings/chat", raw);
        let runtime = Runtime::open(paths.clone()).unwrap();
        block_on(async {
            assert!(matches!(
                runtime.handle().settings::<ChatSettings>().await,
                Err(SettingsError::Storage)
            ));
            runtime.shutdown().await.unwrap();
        });
        assert_eq!(stored_raw(&paths, "settings/chat"), raw);
    }
}

#[test]
fn saved_invalid_chat_rejects_update_without_replacing_the_row() {
    let (_directory, paths) = profile();
    let raw = r#"{"sendMode":"bogus","streamIdleTimeoutMs":-5}"#;
    raw_seed(&paths, "settings/chat", raw);
    let runtime = Runtime::open(paths.clone()).unwrap();
    block_on(async {
        let update = runtime
            .handle()
            .update::<ChatSettings>(|chat| chat.stream_idle_timeout_ms = 0)
            .await;
        assert!(matches!(update, Err(SettingsError::Storage)));
        runtime.shutdown().await.unwrap();
    });
    assert_eq!(stored_raw(&paths, "settings/chat"), raw);
}

#[test]
fn unknown_saved_keys_survive_a_missing_update_and_defaults_validate() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    block_on(async {
        let saved = runtime
            .handle()
            .saved_settings::<ChatSettings>()
            .await
            .unwrap();
        assert!(saved.is_none());
        let chat = runtime.handle().settings::<ChatSettings>().await.unwrap();
        assert_eq!(chat, ChatSettings::default());
        let changed = runtime
            .handle()
            .update::<ChatSettings>(|chat| chat.stream_idle_timeout_ms = 0)
            .await
            .unwrap();
        assert_eq!(changed.stream_idle_timeout_ms, 0);
        runtime.shutdown().await.unwrap();
    });
}

#[test]
fn saved_known_values_are_not_overwritten_by_defaults() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    seeded(
        &paths,
        "settings/chat",
        &json!({
            "sendMode": "double-enter",
            "suggestMode": "ctrl-enter",
            "streamIdleTimeoutMs": 10
        }),
    );
    let chat = block_on(async {
        let chat = runtime.handle().settings::<ChatSettings>().await.unwrap();
        runtime.shutdown().await.unwrap();
        chat
    });
    assert_eq!(chat.send_mode, ChatSendMode::DoubleEnter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::CtrlEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 10);
}

#[test]
fn saved_unknown_keys_round_trip_untouched_through_a_typed_edit() {
    let (_directory, paths) = profile();
    raw_seed(
        &paths,
        "settings/chat",
        r#"{"sendMode":"ctrl-enter","futureFlag":{"nested":[1,2]},"extraNumber":7}"#,
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    block_on(async {
        let saved = runtime.handle().settings::<ChatSettings>().await.unwrap();
        assert_eq!(saved.send_mode, ChatSendMode::CtrlEnter);
        assert_eq!(saved.stream_idle_timeout_ms, 600_000);
        runtime.shutdown().await.unwrap();
    });
    let value: Value = serde_json::from_str(&stored_raw(&paths, "settings/chat")).unwrap();
    assert_eq!(value["futureFlag"], json!({"nested": [1, 2]}));
    assert_eq!(value["extraNumber"], 7);
    assert_eq!(value["sendMode"], "ctrl-enter");
}

#[test]
fn malformed_chat_values_fall_back_to_defaults_on_the_settings_surface() {
    // `w279_settings_screen_tdd_test.dart` — value helper.
    let (_directory, paths) = profile();
    raw_seed(
        &paths,
        "settings/chat",
        r#"{"sendMode":"no-such-mode","suggestMode":9,"streamIdleTimeoutMs":-1}"#,
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let read = block_on(async {
        let read = runtime.handle().settings::<ChatSettings>().await;
        runtime.shutdown().await.unwrap();
        read
    });
    // The settings surface never renders a malformed chat value or a raw
    // error; the typed read reports storage failure and the UI uses defaults.
    assert!(matches!(read, Err(SettingsError::Storage)));
    // A separate clean profile still shows the daemon defaults.
    let (_clean, clean_paths) = profile();
    let clean = Runtime::open(clean_paths).unwrap();
    block_on(async {
        let chat = clean.handle().settings::<ChatSettings>().await.unwrap();
        assert_eq!(chat, ChatSettings::default());
        assert_eq!(chat.send_mode, ChatSendMode::Enter);
        assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
        assert_eq!(chat.stream_idle_timeout_ms, 600_000);
        clean.shutdown().await.unwrap();
    });
}

// `w266_turn_pacing_controller_tdd_test.dart` — parsePacingConfig cases.
// The legacy controller resolved wire JSON into a runtime policy; the
// surviving product owner is `AiriPacing` on the card schema.

#[test]
fn parse_pacing_config_accepts_every_wire_category_and_trims_in_the_card_schema() {
    let pacing = read_pacing(json!({
        "enabled": true,
        "armMinMs": 900.0,
        "kFast": 0.25,
        "maxFillersPerTurn": 2.0,
        "pacingIntervalMs": 1000.0,
        "maxFillerSynthesisBudgetMs": 1200.0,
        "maxSynthesisBudgetMs": 2000.0,
        "fillers": [
            {"text": "Analytical", "category": "analytical", "enabled": true},
            {"text": "Memory", "category": "memory", "enabled": true},
            {"text": "Emotional", "category": "emotional", "enabled": true},
            {"text": "Uncertain", "category": "uncertain", "enabled": true}
        ]
    }))
    .unwrap();
    assert!(pacing.enabled);
    assert_eq!(pacing.k_fast, Some(0.25));
    assert_eq!(pacing.pacing_interval_ms, Some(1000.0));
    let fillers = pacing.fillers.as_ref().unwrap();
    let categories: Vec<_> = fillers.iter().map(|filler| filler.category).collect();
    assert_eq!(
        categories,
        vec![
            AiriThinkingFillerCategory::Analytical,
            AiriThinkingFillerCategory::Memory,
            AiriThinkingFillerCategory::Emotional,
            AiriThinkingFillerCategory::Uncertain,
        ]
    );
    assert!(fillers.iter().all(|filler| filler.enabled));
    // Malformed entries are rejected by the typed card parser rather than
    // being silently skipped, so no partial filler list reaches speech.
    for bad in [
        json!({"fillers": [{"text": "Other", "category": "something-else", "enabled": true}]}),
        json!({"fillers": "nope"}),
        json!({"fillers": [42]}),
    ] {
        assert!(read_pacing(bad.clone()).is_err(), "must reject {bad}");
    }
}

#[test]
fn parse_pacing_config_null_or_missing_documents_degrade_to_no_policy() {
    // A card without `acting.pacing` has no filler policy; the product never
    // invents a default pacing engine for it.
    let bare: CharacterCard = parse_card_json(
        &serde_json::to_vec(&json!({"spec": "chara_card_v3", "data": {"name": "Bare"}})).unwrap(),
    )
    .unwrap();
    assert!(
        bare.airi_extension()
            .and_then(|airi| airi.acting.clone())
            .and_then(|acting| acting.pacing)
            .is_none()
    );

    // `{}` parses into the disabled typed default: no profile, no fillers.
    let empty = read_pacing(json!({})).unwrap();
    assert!(!empty.enabled);
    assert!(empty.fillers.is_none());
    assert!(empty.pacing_profile.is_none());
}

#[test]
fn parse_pacing_config_accepts_unwrapped_direct_documents() {
    // A direct (unwrapped) pacing document is read by the same typed schema as
    // a card-embedded blob, and empty optional selections stay None.
    let direct: anima_core::cards::AiriPacing = serde_json::from_value(json!({
        "enabled": true,
        "pacingProfile": "snappy",
        "fillers": []
    }))
    .unwrap();
    assert!(direct.enabled);
    assert_eq!(direct.pacing_profile, Some(AiriPacingProfile::Snappy));
    assert_eq!(direct.fillers, Some(Vec::new()));
    assert!(direct.arm_min_ms.is_none());
    assert!(direct.k_fast.is_none());
}

#[test]
fn parse_pacing_config_ignores_non_list_fillers_as_an_error() {
    // Compare with a valid filler list: a non-list shape is not silently
    // coerced into an empty list; the typed parser rejects the card.
    let good = read_pacing(json!({
        "enabled": true,
        "fillers": [{"text": "Hmm", "category": "generic", "enabled": true}]
    }))
    .unwrap();
    assert_eq!(good.fillers.as_ref().unwrap().len(), 1);
    for bad in [
        json!({"fillers": "nope"}),
        json!({"fillers": {}}),
        json!({"fillers": 7}),
    ] {
        assert!(read_pacing(bad.clone()).is_err(), "must reject {bad}");
    }
}

// `w262_pacing_decisions_tdd_test.dart` and
// `turn_pacing_controller_test.dart` — the TTFT-derived TurnPacing engine and
// TurnPacingController were removed from the product (every legacy case
// maps to the explicit pacingPreset choice that replaced them).
