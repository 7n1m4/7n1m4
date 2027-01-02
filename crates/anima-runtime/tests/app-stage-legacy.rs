// SPDX-License-Identifier: MIT

//! Ported app-stage legacy cases: cue-kind serialization, scene hints in the
//! turn prompt, playback level reporting, display-model catalog persistence
//! and local caption/stage visibility actions.

use anima_core::acting::{ActCue, CueParser};
use anima_core::settings::{
    CaptionsSettings, ControlStripSettings, SettingsSection, StageModelSettings,
    StageWindowSettings,
};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::settings::SettingsError;
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{ChatSendRequest, CueKind, CANONICAL_EMOTION_KEYS};
use async_trait::async_trait;
use futures_util::stream;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

fn seed(paths: &ProfilePaths, key: &str, value: Value) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value",
            rusqlite::params![key, value.to_string()],
        )
        .unwrap();
}

fn raw(paths: &ProfilePaths, key: &str) -> Option<String> {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get(0)
        })
        .ok()
}

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    serde_json::from_str(&raw(paths, key).expect("persisted section")).unwrap()
}

struct ScriptedProvider {
    calls: mpsc::UnboundedSender<ChatRequest>,
}

#[async_trait]
impl ChatProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![])
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.calls
            .send(request)
            .map_err(|_| LlmError::Provider("test receiver closed".into()))?;
        Ok(Box::pin(stream::iter(vec![
            Ok(ChatChunk::text("Hi")),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

async fn terminal(handle: &RuntimeHandle, session: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut subscription = handle.subscribe_turn(session).await.unwrap();
        loop {
            if let Some(snapshot) = subscription.snapshot() {
                if snapshot.outcome.is_some() {
                    return;
                }
            }
            subscription.changed().await.unwrap();
        }
    })
    .await
    .expect("the authoritative turn must reach a terminal state");
}

#[test]
fn cue_kind_names_and_canonical_emotion_keys_stay_stable() {
    for (kind, wire) in [
        (CueKind::Emotion, "emotion"),
        (CueKind::Motion, "motion"),
        (CueKind::Vfx, "vfx"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(wire));
        let decoded: CueKind = serde_json::from_value(json!(wire)).unwrap();
        assert_eq!(decoded, kind);
    }
    assert_eq!(CANONICAL_EMOTION_KEYS.len(), 10);
    assert!(CANONICAL_EMOTION_KEYS.contains(&"think"));
    assert!(CANONICAL_EMOTION_KEYS.contains(&"cool"));
    assert!(CANONICAL_EMOTION_KEYS.contains(&"happy"));
    assert!(!CANONICAL_EMOTION_KEYS.contains(&"wave"));
}

#[tokio::test]
async fn scene_hint_reaches_the_provider_prompt_verbatim_and_is_absent_when_omitted() {
    let (_directory, paths) = profile();
    let (calls, mut received) = mpsc::unbounded_channel();
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "scripted".to_string(),
        Arc::new(ScriptedProvider { calls }) as Arc<dyn ChatProvider>,
    )]);
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    handle
        .select_provider("scripted", "chat-model")
        .await
        .unwrap();

    let hint = "Current Scene: Cyber Cafe (Vibe: Neon lights)";
    let mut with_hint = request("scene", "hello");
    with_hint.scene_hint = Some(hint.into());
    handle.send(with_hint).await.unwrap();
    terminal(&handle, "scene").await;
    let prompted = tokio::time::timeout(Duration::from_secs(2), received.recv())
        .await
        .unwrap()
        .unwrap();
    let system = prompted.system.clone().expect("a prompt is assembled");
    assert!(
        system.ends_with(hint),
        "scene hint must land verbatim: {system:?}"
    );

    handle.send(request("plain", "hello")).await.unwrap();
    terminal(&handle, "plain").await;
    let plain = tokio::time::timeout(Duration::from_secs(2), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!plain.system.as_deref().unwrap_or("").contains(hint));
    runtime.shutdown().await.unwrap();
}

fn request(session: &str, content: &str) -> ChatSendRequest {
    ChatSendRequest {
        session_id: session.into(),
        content: content.into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }
}

fn cue(input: &str) -> ActCue {
    let mut parser = CueParser::default();
    let mut cues = parser.feed(input, true);
    assert_eq!(cues.len(), 1, "expected exactly one cue from {input:?}");
    cues.remove(0)
}

#[test]
fn emotion_tag_fixture_shapes_keep_kind_intensity_and_optional_duration() {
    let emotion =
        cue(r#"<|ACT:emotion="happy",intensity="0.800000011920929",duration_ms="3000"|>"#);
    assert_eq!(emotion.kind, CueKind::Emotion);
    assert_eq!(emotion.tag, "happy");
    assert!((emotion.intensity - 0.800000011920929_f32).abs() < 1e-6);
    assert_eq!(emotion.duration_ms, Some(3000));

    let motion = cue(r#"<|ACT:motion="wave",intensity="0.6000000238418579"|>"#);
    assert_eq!(motion.kind, CueKind::Motion);
    assert_eq!(motion.tag, "wave");
    assert!((motion.intensity - 0.6000000238418579_f32).abs() < 1e-6);
    assert_eq!(
        motion.duration_ms, None,
        "duration is omitted when the marker does not ask for it"
    );

    let vfx = cue(r#"<|ACT:vfx="sparkle",duration_ms="1500"|>"#);
    assert_eq!(vfx.kind, CueKind::Vfx);
    assert_eq!(vfx.tag, "sparkle");
    // Markers without an intensity keep the legacy 0.7 default.
    assert_eq!(vfx.intensity, 0.7);
    assert_eq!(vfx.duration_ms, Some(1500));
}

#[test]
fn actor_scoped_emotion_routes_separately_from_following_motion_and_vfx() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        r#"<|ACTOR:alice|><|ACT:emotion="happy",intensity="0.8"|><|ACT:emotion="sad"|><|ACTOR:bob|><|ACT:motion="wave",duration_ms="120"|><|ACT:vfx="sparkle",duration_ms="1500"|>"#,
        true,
    );
    assert_eq!(cues.len(), 4);
    assert_eq!(
        cues.iter()
            .map(|c| (c.actor_id.as_str(), c.kind, c.tag.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("alice", CueKind::Emotion, "happy"),
            ("alice", CueKind::Emotion, "sad"),
            ("bob", CueKind::Motion, "wave"),
            ("bob", CueKind::Vfx, "sparkle"),
        ]
    );
    assert_eq!(cues[0].duration_ms, None);
    assert_eq!(cues[2].duration_ms, Some(120));
    assert_eq!(cues[3].duration_ms, Some(1500));
}

// Playback levels used by the stage lip-sync meter (silence, basic, peak).
struct MeterBackend {
    calls: mpsc::UnboundedSender<Call>,
    events: mpsc::UnboundedSender<anima_runtime::voice::VoiceEvent>,
}

enum Call {
    Play {
        meter: anima_runtime::voice::Meter,
        done: tokio::sync::oneshot::Sender<Result<(), anima_runtime::voice::VoiceError>>,
    },
}

#[async_trait]
impl anima_runtime::voice::VoiceBackend for MeterBackend {
    async fn settings(
        &self,
    ) -> Result<anima_runtime::voice::VoiceSettings, anima_runtime::voice::VoiceError> {
        Ok(Default::default())
    }

    async fn synthesize(
        &self,
        _text: &str,
    ) -> Result<anima_runtime::voice::Pcm, anima_runtime::voice::VoiceError> {
        Err(anima_runtime::voice::VoiceError::Failed)
    }

    async fn play(
        &self,
        _pcm: anima_runtime::voice::Pcm,
        _settings: &anima_runtime::voice::VoiceSettings,
        _cancel: Arc<std::sync::atomic::AtomicBool>,
        meter: anima_runtime::voice::Meter,
    ) -> Result<(), anima_runtime::voice::VoiceError> {
        let (done, result) = tokio::sync::oneshot::channel();
        self.calls.send(Call::Play { meter, done }).unwrap();
        result
            .await
            .unwrap_or(Err(anima_runtime::voice::VoiceError::Failed))
    }

    fn event(&self, event: anima_runtime::voice::VoiceEvent) {
        self.events.send(event).unwrap();
    }
}

#[tokio::test]
async fn meter_reports_silence_basic_and_peak_levels_from_played_samples() {
    use anima_runtime::voice::{
        IntentBehavior, IntentOptions, Pcm, SpeechInput, SpeechPriority, Voice, VoiceEvent,
    };
    for (level, expected) in [(0.0_f32, 0.0_f32), (0.42_f32, 0.42_f32), (1.0_f32, 1.0_f32)] {
        let voice = Voice::default();
        let (calls, mut received_calls) = mpsc::unbounded_channel();
        let (events, mut received_events) = mpsc::unbounded_channel();
        let backend: Arc<dyn anima_runtime::voice::VoiceBackend> =
            Arc::new(MeterBackend { calls, events });
        let intent = voice
            .enqueue(
                backend,
                SpeechInput::Pcm(Pcm {
                    samples: vec![level, -level, 0.0, level],
                    rate: 16_000,
                    channels: 2,
                }),
                IntentOptions {
                    id: Some("meter".into()),
                    priority: SpeechPriority::Normal,
                    behavior: IntentBehavior::Queue,
                },
            )
            .unwrap();
        let Call::Play { meter, done } =
            tokio::time::timeout(Duration::from_secs(2), received_calls.recv())
                .await
                .unwrap()
                .unwrap();
        meter(level.into());
        let event = tokio::time::timeout(Duration::from_secs(2), received_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, VoiceEvent::Level(pose) if pose.level == expected));
        done.send(Ok(())).unwrap();
        intent.wait().await.unwrap();
    }
}

#[tokio::test]
async fn display_model_catalog_persists_order_and_rejects_invalid_updates_without_change() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let empty = handle.settings::<StageModelSettings>().await.unwrap();
    assert!(empty.catalog.is_empty());
    assert_eq!(empty.model_id, "");

    let descriptors = vec![
        serde_json::from_value::<anima_types::CatalogDescriptor>(json!({
            "id": "vrm-int118", "name": "Resolve VRM", "format": "vrm", "source": "file",
            "file": "/tmp/resolve.vrm", "url": ""
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "l2d-int118", "name": "Inochi2D", "format": "inochi2d", "source": "file",
            "file": "/tmp/inochi2d.inp", "url": ""
        }))
        .unwrap(),
    ];
    let catalog_seed = descriptors.clone();
    handle
        .update::<StageModelSettings>(move |models| {
            models.model_id = "vrm-int118".into();
            models.catalog = catalog_seed.clone();
        })
        .await
        .unwrap();
    let saved = handle.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(saved.model_id, "vrm-int118");
    assert_eq!(
        saved
            .catalog
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["vrm-int118", "l2d-int118"]
    );
    assert_eq!(saved.catalog[0].name, "Resolve VRM");
    assert_eq!(
        saved.catalog[1].format,
        anima_types::CatalogFormat::Inochi2d
    );

    // Invalid descriptors and wrong-typed updates must never replace the catalog.
    assert!(serde_json::from_value::<anima_types::CatalogDescriptor>(json!({
        "id": "bad", "name": "bad", "format": "bogus-format", "source": "s", "file": "f", "url": "u"
    }))
    .is_err());
    seed(
        &paths,
        StageModelSettings::KEY,
        json!({"modelId": "vrm-int118", "catalog": "garbage"}),
    );
    let before = raw(&paths, StageModelSettings::KEY).unwrap();
    assert!(matches!(
        handle.settings::<StageModelSettings>().await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle.update::<StageModelSettings>(|_| {}).await,
        Err(SettingsError::Storage)
    ));
    assert_eq!(
        raw(&paths, StageModelSettings::KEY).as_deref(),
        Some(before.as_str())
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_and_stage_visibility_flags_sync_through_settings_and_events() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let captions = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(captions.enabled);
    assert_eq!(captions.docking, "bottom");
    assert_eq!(captions.reset_trigger, 0);

    let strip = handle
        .update::<ControlStripSettings>(|strip| strip.caption_open = true)
        .await
        .unwrap();
    assert!(strip.caption_open);
    assert_eq!(
        stored(&paths, ControlStripSettings::KEY)["captionOpen"],
        json!(true)
    );
    let repeated = handle
        .update::<ControlStripSettings>(|strip| strip.caption_open = true)
        .await
        .unwrap();
    assert!(repeated.caption_open);
    let key = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) =
                events.recv().await.unwrap()
            {
                return key;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(key, ControlStripSettings::KEY);
    handle
        .update::<ControlStripSettings>(|strip| strip.caption_open = false)
        .await
        .unwrap();
    assert!(
        !handle
            .settings::<ControlStripSettings>()
            .await
            .unwrap()
            .caption_open
    );

    handle
        .update::<StageWindowSettings>(|window| window.visible = false)
        .await
        .unwrap();
    assert!(
        !handle
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );
    handle
        .update::<StageWindowSettings>(|window| window.visible = true)
        .await
        .unwrap();
    assert!(
        handle
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );
    assert_eq!(
        stored(&paths, StageWindowSettings::KEY)["visible"],
        json!(true)
    );
    assert_eq!(StageWindowSettings::KEY, "settings/stage-window");
    runtime.shutdown().await.unwrap();
}
