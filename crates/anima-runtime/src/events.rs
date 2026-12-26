// SPDX-License-Identifier: MIT

//! Profile invalidations and renderer-neutral acting cues for local subscribers.

pub use anima_core::acting::{ActCue, CueParser};
use anima_core::CoreEvent;
use tokio::sync::broadcast;

use crate::AppEvent;

pub(super) async fn relay_core_events(
    mut source: broadcast::Receiver<CoreEvent>,
    events: broadcast::Sender<AppEvent>,
) {
    loop {
        let event = match source.recv().await {
            Ok(event) => AppEvent::Core(event),
            Err(broadcast::error::RecvError::Lagged(_)) => AppEvent::CoreResyncRequired,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let _ = events.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::{broadcast, relay_core_events, AppEvent, CoreEvent};
    use crate::{providers::ProviderEdit, ProfilePaths, Runtime};
    use anima_core::settings::{
        ChatSendMode, ChatSettings, GeneralSettings, SettingsSection, SpeechSettings, ThemeSettings,
    };
    use anima_core::SettingsStore;
    use anima_store::Database;
    use std::{path::Path, time::Duration};
    use tokio::sync::broadcast::error::TryRecvError;

    async fn next(events: &mut broadcast::Receiver<AppEvent>) -> AppEvent {
        tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("committed change must reach the subscriber")
            .unwrap()
    }

    async fn expect_key(events: &mut broadcast::Receiver<AppEvent>, expected: &str) {
        let AppEvent::Core(CoreEvent::SettingsChanged { key }) = next(events).await else {
            panic!("expected a settings invalidation");
        };
        assert_eq!(key, expected);
    }

    #[tokio::test]
    async fn paused_listener_loses_only_the_oldest_setting_while_a_peer_keeps_up() {
        let (source, changes) = broadcast::channel(2);
        let store = SettingsStore::new(Database::open(Path::new(":memory:")).unwrap(), source);
        let (events, mut paused) = broadcast::channel(2);
        let mut live = events.subscribe();
        let relay = tokio::spawn(relay_core_events(changes, events));

        // Wait for each commit at the live listener so only the other
        // listener's cursor can fall behind, never the core relay itself.
        store
            .save_section(&ThemeSettings {
                hue: 42.,
                ..Default::default()
            })
            .unwrap();
        expect_key(&mut live, ThemeSettings::KEY).await;
        store
            .save_section(&ChatSettings {
                send_mode: ChatSendMode::CtrlEnter,
                ..Default::default()
            })
            .unwrap();
        expect_key(&mut live, ChatSettings::KEY).await;
        store
            .save_section(&GeneralSettings {
                language: "ja".into(),
                ..Default::default()
            })
            .unwrap();
        expect_key(&mut live, GeneralSettings::KEY).await;

        assert!(matches!(paused.try_recv(), Err(TryRecvError::Lagged(1))));
        expect_key(&mut paused, ChatSettings::KEY).await;
        expect_key(&mut paused, GeneralSettings::KEY).await;
        assert!(matches!(paused.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(store.load_section::<ThemeSettings>().unwrap().hue, 42.);
        drop(store);
        relay.await.unwrap();
    }

    #[tokio::test]
    async fn lost_core_changes_invalidate_the_profile_before_the_surviving_tail() {
        let (source, changes) = broadcast::channel(2);
        let store = SettingsStore::new(
            Database::open(Path::new(":memory:")).unwrap(),
            source.clone(),
        );
        let (events, mut chat) = broadcast::channel(4);
        let mut voice = events.subscribe();
        // Both changes fall out of the core queue before forwarding. Even
        // listeners that never lagged themselves must now reload their state.
        store
            .save_section(&ChatSettings {
                send_mode: ChatSendMode::CtrlEnter,
                ..Default::default()
            })
            .unwrap();
        store
            .save_section(&SpeechSettings {
                voice: "narrator".into(),
                ..Default::default()
            })
            .unwrap();
        source.send(CoreEvent::ProvidersChanged).unwrap();
        store
            .save_section(&GeneralSettings {
                language: "ko".into(),
                ..Default::default()
            })
            .unwrap();
        drop(source);
        let relay = tokio::spawn(relay_core_events(changes, events));

        assert!(matches!(
            next(&mut chat).await,
            AppEvent::CoreResyncRequired
        ));
        assert_eq!(
            store.load_section::<ChatSettings>().unwrap().send_mode,
            ChatSendMode::CtrlEnter
        );
        assert!(matches!(
            next(&mut voice).await,
            AppEvent::CoreResyncRequired
        ));
        assert_eq!(
            store.load_section::<SpeechSettings>().unwrap().voice,
            "narrator"
        );
        for listener in [&mut chat, &mut voice] {
            assert!(matches!(
                next(listener).await,
                AppEvent::Core(CoreEvent::ProvidersChanged)
            ));
            expect_key(listener, GeneralSettings::KEY).await;
        }
        assert_eq!(
            store.load_section::<GeneralSettings>().unwrap().language,
            "ko"
        );
        drop(store);
        relay.await.unwrap();
        for mut listener in [chat, voice] {
            assert!(matches!(listener.try_recv(), Err(TryRecvError::Closed)));
        }
    }

    #[tokio::test]
    async fn mixed_profile_changes_preserve_typed_settings_identity_and_pending_voice_reads() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let mut events = handle.subscribe();
        handle
            .update::<SpeechSettings>(|s| s.voice = "narrator".into())
            .await
            .unwrap();
        expect_key(&mut events, SpeechSettings::KEY).await;
        let voice = handle.voice_profile_settings().await.unwrap();
        let stale = handle.voice_profile_settings().await.unwrap();

        handle
            .save_provider(ProviderEdit {
                id: "openai-compatible".into(),
                api_key: Some("synthetic-private-provider-key".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(matches!(
            next(&mut events).await,
            AppEvent::Core(CoreEvent::ProvidersChanged)
        ));
        let created = handle.create_session("private title").await.unwrap();
        // Session creation invalidates both the core row and the list. The
        // two publishers have independent scheduling, not a shared sequence.
        let session = [next(&mut events).await, next(&mut events).await];
        assert!(session.iter().any(
            |e| matches!(e, AppEvent::Core(CoreEvent::SessionCreated { id }) if id == &created.id)
        ));
        assert!(session
            .iter()
            .any(|e| matches!(e, AppEvent::SessionsChanged)));

        handle
            .update::<ChatSettings>(|s| s.send_mode = ChatSendMode::DoubleEnter)
            .await
            .unwrap();
        // The native consumer matches the complete section key. Noncanonical
        // notifications must not alias it or disappear during forwarding.
        let others = ["chat", "settings/", "settings", "", "speech"];
        {
            let store = handle.acquire().unwrap().core.settings();
            for key in others {
                store.notify_changed(key);
            }
        }
        expect_key(&mut events, ChatSettings::KEY).await;
        for key in others {
            expect_key(&mut events, key).await;
        }
        assert_eq!(
            handle.settings::<ChatSettings>().await.unwrap().send_mode,
            ChatSendMode::DoubleEnter
        );
        assert_eq!(voice.into_current().unwrap().unwrap().0.voice, "narrator");

        handle
            .update::<SpeechSettings>(|s| s.voice = "new choice".into())
            .await
            .unwrap();
        expect_key(&mut events, SpeechSettings::KEY).await;
        assert!(stale.into_current().unwrap().is_none());
        runtime.shutdown().await.unwrap();
    }
}
