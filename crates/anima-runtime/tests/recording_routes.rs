// SPDX-License-Identifier: MIT
//! Recording consent survives output-only stops, but not an explicit stop of all audio.

use anima_core::settings::HearingSettings;
use anima_runtime::{voice::VoiceError, ProfilePaths, Runtime};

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
