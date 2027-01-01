// SPDX-License-Identifier: MIT

//! Edge-case tests for `SpeechError` error-type semantics.
//!
//! `SpeechError` lives in a private module (`mod error;` in `src/lib.rs`) and is not
//! re-exported by name, so these tests exercise the public exports only:
//! `build_tts_client`, `TtsProviderConfig`, `TtsProviderKind`, `TTS_PROVIDER_DEFS` and
//! `KokoroSynthesizer`. The concrete `SpeechError` is bound inline in each test (via
//! `match` on a public `Result<T, SpeechError>`) so its `Display`, `Debug` and `source`
//! can be observed without naming the private type.
//!
//! Coverage: variant `Display`/`Debug`, string-variant payloads carried verbatim,
//! `Io`/`Provider`/`InvalidConfig`/`UnsupportedProvider` categories, `source()` absence,
//! non-empty messages with no secret leakage, and `From<std::io::Error>` surfaced
//! through kokoro's internal `map_err` path.

use anima_speech::{
    build_tts_client, find_tts_provider, TtsProviderConfig, TtsProviderKind, TTS_PROVIDER_DEFS,
};
#[cfg(feature = "kokoro")]
use anima_speech::{KokoroConfig, KokoroSynthesizer};

/// Build a config targeting an unsupported catalog row (no key, no network).
fn unsupported_cfg(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_string(),
        kind: Some(TtsProviderKind::Unsupported),
        ..Default::default()
    }
}

#[test]
fn error_unknown_provider_id_is_invalid_config_with_non_empty_message() {
    let err = match build_tts_client(TtsProviderConfig {
        id: "no-such-provider".to_string(),
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("unknown speech provider id: no-such-provider"),
        "unknown id must surface as InvalidConfig naming the id, got: {display}"
    );
    assert!(
        display.contains("no-such-provider"),
        "message must repeat the offending id, got: {display}"
    );
    assert!(
        debug.starts_with("InvalidConfig("),
        "Debug must name the variant, got: {debug}"
    );
    assert!(!display.is_empty(), "message must be non-empty");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );
}

#[test]
fn error_missing_api_key_is_invalid_config_carrying_id_without_secret_leak() {
    // No key at all.
    let err = match build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("API key required"),
        "expected 'API key required', got: {display}"
    );
    assert!(display.contains("openai-audio-speech"), "{display}");
    assert!(!display.contains("sk-"), "{display}");
    assert!(!debug.contains("sk-"), "{debug}");
    assert!(!display.is_empty());
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );

    // Blank key is still rejected and must not be echoed.
    let err = match build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        api_key: Some("   ".to_string()),
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    assert!(
        display.contains("API key required"),
        "blank key must still fail: {display}"
    );
    assert!(
        !display.contains("   "),
        "blank key payload must not be echoed: {display}"
    );
    assert!(!display.is_empty());
}

#[test]
fn error_missing_base_url_where_catalog_has_no_default_is_invalid_config() {
    let err = match build_tts_client(TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_string(),
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("base_url required for openai-compatible-audio-speech"),
        "expected 'base_url required for openai-compatible-audio-speech', got: {display}"
    );
    assert!(!display.is_empty());
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );

    // Supplying an explicit base_url builds the same provider.
    let client = build_tts_client(TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_string(),
        base_url: Some("http://127.0.0.1:9/v1/".to_string()),
        ..Default::default()
    })
    .expect("builds once base_url supplied");
    assert_eq!(client.id(), "openai-compatible-audio-speech");
}

#[test]
fn error_unsupported_catalog_rows_carry_id_and_note_non_empty() {
    for id in [
        "moss-nano-local",
        "pocket-tts-local",
        "ming3-local",
        "virtual-audio-studio",
    ] {
        let row = find_tts_provider(id).expect("catalog row exists");
        assert_eq!(row.kind, TtsProviderKind::Unsupported, "{id} kind");
        let err = match build_tts_client(unsupported_cfg(id)) {
            Err(e) => e,
            Ok(_) => panic!("expected an error for {id}, got Ok"),
        };
        let display = err.to_string();
        let debug = format!("{err:?}");
        assert!(
            display.contains("unsupported provider"),
            "expected 'unsupported provider' for {id}, got: {display}"
        );
        assert!(display.contains(id), "expected id {id} in {display}");
        assert!(debug.starts_with("UnsupportedProvider("), "{debug}");
        assert!(
            display.contains(row.note),
            "expected note {note:?} in {display}",
            note = row.note
        );
        assert!(!display.is_empty(), "{id} message must be non-empty");
        assert!(
            std::error::Error::source(&err).is_none(),
            "{id} string variant must have no source: {display}"
        );
    }
}

#[cfg(feature = "kokoro")]
#[test]
fn error_kokoro_missing_model_surfaces_provider_category_non_empty() {
    // `KokoroSynthesizer::with_config` maps io errors into `SpeechError::Io` internally
    // and reports a missing model as `SpeechError::Provider` when auto-download is off.
    let dir = tempfile::tempdir().expect("tempdir");
    let kcfg = KokoroConfig {
        model_path: dir.path().join("kokoro-v1.0.onnx"),
        voices_dir: dir.path().join("voices"),
        voice: "am_michael".to_string(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    };
    let err = KokoroSynthesizer::with_config(kcfg).unwrap_err();
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("not found") || display.contains("auto-download disabled"),
        "expected missing-model error, got: {display}"
    );
    assert!(
        debug.starts_with("Provider("),
        "Debug must name the Provider variant, got: {debug}"
    );
    assert!(!display.is_empty());
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );
}

#[cfg(feature = "kokoro")]
#[test]
fn error_io_variant_from_failed_create_dir_all_surfaces_io_category() {
    // Force `create_dir_all` to fail: `model_path.parent()` is a regular file, so
    // kokoro's internal `map_err(|e| SpeechError::Io(e.to_string()))` yields Io.
    let dir = tempfile::tempdir().expect("tempdir");
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").expect("write blocker file");
    let err = KokoroSynthesizer::with_config(KokoroConfig {
        model_path: blocker.join("kokoro-v1.0.onnx"),
        voices_dir: dir.path().to_path_buf(),
        voice: "am_michael".to_string(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    })
    .unwrap_err();
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        debug.starts_with("Io("),
        "Debug must name the Io variant, got: {debug}"
    );
    assert!(
        display.starts_with("io error: "),
        "Display must carry the io prefix, got: {display}"
    );
    assert!(!display.is_empty());
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );
}

#[test]
fn error_payload_is_verbatim_in_display_escaped_in_debug_and_leaks_no_secrets() {
    // A secret-bearing config: missing base_url → InvalidConfig; the secret must not
    // appear in Display or Debug, and the message must be non-empty.
    let err = match build_tts_client(TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_string(),
        api_key: Some("sk-live-real-secret-12345".to_string()),
        base_url: None,
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        !display.contains("sk-live-real-secret-12345"),
        "secret must not appear in Display: {display}"
    );
    assert!(
        !debug.contains("sk-live-real-secret-12345"),
        "secret must not appear in Debug: {debug}"
    );
    assert!(!display.contains("secret"), "{display}");
    assert!(!debug.contains("secret"), "{debug}");
    assert!(
        display.contains("base_url"),
        "missing base_url must be reported, got: {display}"
    );
    assert!(!display.is_empty());
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {display}"
    );

    // Non-empty payload carried verbatim in Display (Unicode, braces, percent, quotes,
    // newline, tab, emoji) and escaped in Debug; the two must differ.
    let payload = "héllo {0} %s \nsecond line \"quoted\" \t tabbed 💬".to_string();
    let err = match build_tts_client(TtsProviderConfig {
        id: payload.clone(),
        ..Default::default()
    }) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert_eq!(
        display,
        format!("invalid config: unknown speech provider id: {payload}"),
        "payload must be verbatim in the invalid-config message"
    );
    assert!(display.contains("héllo"), "{display}");
    assert!(display.contains("💬"), "{display}");
    assert!(
        debug.contains("\\n"),
        "Debug must escape the newline, got: {debug}"
    );
    assert!(
        debug.contains("\\\""),
        "Debug must escape quotes, got: {debug}"
    );
    assert_ne!(display, debug, "Display and Debug must differ");
    assert!(!display.is_empty());

    // Catalog sanity: every id is documented (exercises the public export used above).
    assert!(!TTS_PROVIDER_DEFS.is_empty());
    for def in TTS_PROVIDER_DEFS.iter() {
        assert!(!def.id.is_empty(), "catalog row with empty id");
        assert!(!def.note.is_empty(), "empty note for {}", def.id);
    }
}
