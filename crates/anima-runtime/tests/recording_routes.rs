// SPDX-License-Identifier: MIT
//! Recording consent belongs to one exact, reviewable transcription route.

use anima_core::settings::{HearingSettings, SettingsSection};
use anima_runtime::engines::{is_safe_recording_label, TranscriptionDestination};
use anima_runtime::onboarding::SetupHearing;
use anima_runtime::providers::ProviderEdit;
use anima_runtime::voice::{VoiceError, VoiceRoute};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use serde_json::json;

const FAMILY: &str = "openai-audio-transcription";

// Seed the original profile directly, including identities the account editor cannot save.
fn legacy_primary(primary: &str, kind: ProviderKind) -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(db.clone())
        .set(HearingSettings::KEY, &json!({"activeProvider": FAMILY}))
        .unwrap();
    let repo = ProviderRepo::new(db);
    for (instance, kind) in [("", ProviderKind::OpenAiCompatible), (primary, kind)] {
        repo.upsert_instance(&StoredProvider {
            id: FAMILY.into(),
            instance_id: instance.into(),
            kind,
            config: json!({
                "apiKey": "fixture-key",
                "baseUrl": "https://example.invalid/v1?token=fixture-query",
                "model": "fixture-model"
            }),
            enabled: true,
            is_primary: instance == primary,
            label: "fixture-label".into(),
            updated_at: 0,
        })
        .unwrap();
    }
    drop(repo);
    (directory, Runtime::open(paths).unwrap())
}

async fn select(handle: &RuntimeHandle, provider: String) -> VoiceRoute {
    handle
        .update::<HearingSettings>(move |settings| settings.active_provider = provider)
        .await
        .unwrap();
    handle.voice_route().unwrap()
}

#[tokio::test]
async fn destination_for_review_never_disguises_a_literal_star_primary_as_the_default() {
    // Legacy profiles can contain both rows. Only the empty instance is addressed by :*.
    let (_directory, runtime) = legacy_primary("*", ProviderKind::OpenAiCompatible);
    let route = runtime.handle().voice_route().unwrap();
    let selection = |provider| SetupHearing {
        provider,
        model: None,
    };
    route
        .check_setup_hearing(selection(format!("{FAMILY}:*")))
        .await
        .unwrap();
    assert!(matches!(
        route.check_setup_hearing(selection(FAMILY.into())).await,
        Err(VoiceError::Unavailable)
    ));
    assert!(matches!(
        route.transcription_destination().await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn destination_for_review_follows_primary_and_exact_choices_until_revoked() {
    let (_directory, runtime) = legacy_primary("work:desk", ProviderKind::OpenAiCompatible);
    let handle = runtime.handle();
    let route = handle.voice_route().unwrap();
    let named = TranscriptionDestination::Remote {
        selector: format!("{FAMILY}:work:desk"),
    };
    handle.stop_speech().unwrap();
    assert_eq!(route.transcription_destination().await.unwrap(), named);
    let default = select(&handle, format!("{FAMILY}:*")).await;
    assert!(matches!(
        route.transcription_destination().await,
        Err(VoiceError::Cancelled)
    ));
    assert_eq!(
        default.transcription_destination().await.unwrap(),
        TranscriptionDestination::Remote {
            selector: format!("{FAMILY}:*")
        }
    );
    let exact = select(&handle, format!("{FAMILY}:work:desk")).await;
    assert_eq!(exact.transcription_destination().await.unwrap(), named);
    // Rotating the key must invalidate the review even when the visible identity is unchanged.
    handle
        .save_provider(ProviderEdit {
            id: FAMILY.into(),
            instance_id: "work:desk".into(),
            enabled: true,
            primary: true,
            api_key: Some("fixture-rotated".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        exact.transcription_destination().await,
        Err(VoiceError::Cancelled)
    ));
    let current = handle.voice_route().unwrap();
    assert_eq!(current.transcription_destination().await.unwrap(), named);
    handle.stop_audio().unwrap();
    assert!(matches!(
        current.transcription_destination().await,
        Err(VoiceError::Cancelled)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn destination_for_review_identifies_local_whisper_without_a_model_or_device() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    for selected in ["", "whisper-local"] {
        let route = select(&handle, selected.into()).await;
        assert_eq!(
            route.transcription_destination().await.unwrap(),
            TranscriptionDestination::LocalWhisper
        );
    }
    assert!(!handle.engine_prepared("whisper-local", "").await.unwrap());
    for missing in [
        "whisper-local:*",
        "whisper-local:missing",
        "openai-audio-transcription:missing",
    ] {
        let route = select(&handle, missing.into()).await;
        assert!(matches!(
            route.transcription_destination().await,
            Err(VoiceError::Unavailable)
        ));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn destination_for_review_rejects_unusable_accounts_and_local_paths_on_cloud_routes() {
    let (_directory, runtime) = legacy_primary("retired", ProviderKind::GoogleGemini);
    let handle = runtime.handle();
    let retired = handle.voice_route().unwrap();
    assert!(matches!(
        retired.transcription_destination().await,
        Err(VoiceError::Unavailable)
    ));
    for (instance, enabled, key) in [
        ("disabled", false, Some("fixture-disabled")),
        ("no-key", true, None),
    ] {
        handle
            .save_provider(ProviderEdit {
                id: FAMILY.into(),
                instance_id: instance.into(),
                enabled,
                api_key: key.map(String::from),
                ..Default::default()
            })
            .await
            .unwrap();
        let route = select(&handle, format!("{FAMILY}:{instance}")).await;
        assert!(matches!(
            route.transcription_destination().await,
            Err(VoiceError::Unavailable)
        ));
    }
    handle
        .update::<HearingSettings>(|settings| {
            settings.active_provider = format!("{FAMILY}:*");
            settings.active_model = "custom".into();
            settings.active_custom_model = "/private/fixture.bin".into();
        })
        .await
        .unwrap();
    let cloud = handle.voice_route().unwrap();
    assert!(matches!(
        cloud.transcription_destination().await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn destination_for_review_refuses_unsafe_or_secret_bearing_identities_without_substitution() {
    for primary in [
        "work\u{202e}desk",
        "sk-unsafe",
        "fixture-key",
        "fixture-query",
        "work ",
    ] {
        let (_directory, runtime) = legacy_primary(primary, ProviderKind::OpenAiCompatible);
        let route = runtime.handle().voice_route().unwrap();
        assert!(matches!(
            route.transcription_destination().await,
            Err(VoiceError::Unavailable)
        ));
        runtime.shutdown().await.unwrap();
    }
    assert!(is_safe_recording_label("Studio USB – entrée 2"));
    for label in [
        "USB\nmic",
        "USB\u{200b}mic",
        "mic\u{2066}",
        "https://example.invalid",
        "ghp_fixture",
        "Bearer fixture",
        "API-Key = fixture",
        "password=fixture",
    ] {
        assert!(!is_safe_recording_label(label));
    }
}

#[tokio::test]
async fn stop_audio_revokes_pending_recordings_but_stop_speech_does_not() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    // A missing account distinguishes normal admission from revocation without network I/O.
    handle
        .update::<HearingSettings>(|settings| {
            settings.active_provider = "openai-compatible-audio-transcription:missing".into();
        })
        .await
        .unwrap();

    let route = handle.voice_route().unwrap();
    handle.stop_speech().unwrap();
    assert!(matches!(
        route.transcribe(vec![1, -2]).await,
        Err(VoiceError::Unavailable)
    ));

    let route = handle.voice_route().unwrap();
    let pending = route.transcribe(vec![1, -2]);
    handle.stop_audio().unwrap();
    assert!(matches!(pending.await, Err(VoiceError::Cancelled)));
    assert!(matches!(
        handle.transcribe(vec![1, -2]).await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}
