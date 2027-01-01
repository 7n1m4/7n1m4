// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anima_core::settings::{SettingsSection, VisionSettings};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::vision::VisionError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::VisionDescribeRequest;
use async_trait::async_trait;
use rusqlite::Connection;
use serde_json::json;

struct RecordingProvider {
    requests: Mutex<Vec<ChatRequest>>,
    reply: Option<&'static str>,
    fail: Option<&'static str>,
}

impl RecordingProvider {
    fn replying(reply: &'static str) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            reply: Some(reply),
            fail: None,
        })
    }

    fn failing(message: &'static str) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            reply: None,
            fail: Some(message),
        })
    }

    fn calls(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

#[async_trait]
impl ChatProvider for RecordingProvider {
    fn id(&self) -> &str {
        "describe"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(Vec::new())
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.requests.lock().unwrap().push(request);
        if let Some(message) = self.fail {
            return Err(LlmError::Provider(message.into()));
        }
        let reply = self.reply.unwrap_or_default();
        Ok(Box::pin(futures_util::stream::iter([
            Ok(ChatChunk::text(reply)),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

fn seed_vision(paths: &ProfilePaths, row: &serde_json::Value) {
    let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute(
        "insert or replace into settings (key, value, updated_at) values (?1, ?2, 0)",
        [VisionSettings::KEY, &row.to_string()],
    )
    .unwrap();
}

fn open(
    provider: Arc<RecordingProvider>,
    vision: &serde_json::Value,
) -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "openai-compatible".into(),
        provider as Arc<dyn ChatProvider>,
    )]);
    let runtime = Runtime::open_with_providers(paths.clone(), providers).unwrap();
    seed_vision(&paths, vision);
    (directory, runtime)
}

fn image_request(bytes: &[u8]) -> VisionDescribeRequest {
    VisionDescribeRequest {
        provider_id: None,
        model: None,
        image: Arc::from(bytes),
        mime_type: "image/png".into(),
        prompt: None,
        timeout_ms: None,
    }
}

const SAVED: &str = r#"{
    "activeProvider": "openai-compatible",
    "activeModel": "vision-model"
}"#;

#[tokio::test]
async fn saved_vision_account_and_model_route_one_bounded_description() {
    let provider = RecordingProvider::replying("a snow globe");
    let vision: serde_json::Value = serde_json::from_str(SAVED).unwrap();
    let (_directory, runtime) = open(provider.clone(), &vision);
    let reply = runtime
        .handle()
        .describe_vision(image_request(b"hello"))
        .await
        .unwrap();
    assert_eq!(reply.caption, "a snow globe");
    assert_eq!(reply.provider_id, "openai-compatible");
    assert_eq!(reply.model, "vision-model");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let message = &requests[0].messages[0];
    assert_eq!(message.images[0].mime_type, "image/png");
    assert_eq!(message.images[0].data_b64, "aGVsbG8=");
    assert_eq!(requests[0].max_tokens, Some(1024));
    drop(requests);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_engine_is_rejected_before_any_provider_request() {
    let provider = RecordingProvider::replying("unused");
    let vision = json!({"activeProvider": "llama-cpp-local", "activeModel": "local-model"});
    let (_directory, runtime) = open(provider.clone(), &vision);
    let error = runtime
        .handle()
        .describe_vision(image_request(b"hello"))
        .await
        .unwrap_err();
    assert!(matches!(error, VisionError::LocalEngine), "{error}");
    assert_eq!(provider.calls(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_provider_configuration_fails_without_a_provider_request() {
    let provider = RecordingProvider::replying("unused");
    let (_directory, runtime) = open(provider.clone(), &json!({}));
    let error = runtime
        .handle()
        .describe_vision(image_request(b"hello"))
        .await
        .unwrap_err();
    assert!(matches!(error, VisionError::Unavailable), "{error}");
    assert_eq!(provider.calls(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_image_bad_mime_and_long_prompt_are_refused_before_any_request() {
    let provider = RecordingProvider::replying("unused");
    let vision: serde_json::Value = serde_json::from_str(SAVED).unwrap();
    let (_directory, runtime) = open(provider.clone(), &vision);
    let handle = runtime.handle();

    let huge = vec![0u8; anima_runtime::vision::MAX_IMAGE_BYTES + 1];
    let error = handle
        .describe_vision(image_request(&huge))
        .await
        .unwrap_err();
    assert!(matches!(error, VisionError::Invalid(_)), "{error}");

    let mut bad_mime = image_request(b"hello");
    bad_mime.mime_type = "image/bmp".into();
    let error = handle.describe_vision(bad_mime).await.unwrap_err();
    assert!(matches!(error, VisionError::Invalid(_)), "{error}");

    let mut long_prompt = image_request(b"hello");
    long_prompt.prompt = Some("x".repeat(anima_runtime::vision::MAX_PROMPT_BYTES + 1));
    let error = handle.describe_vision(long_prompt).await.unwrap_err();
    assert!(matches!(error, VisionError::Invalid(_)), "{error}");

    let mut empty = image_request(b"hello");
    empty.image = Arc::from(&b""[..]);
    let error = handle.describe_vision(empty).await.unwrap_err();
    assert!(matches!(error, VisionError::Invalid(_)), "{error}");

    assert_eq!(provider.calls(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_failure_is_soft_and_never_leaks_the_provider_message() {
    let provider = RecordingProvider::failing("sk-live-secret-token rejected");
    let vision: serde_json::Value = serde_json::from_str(SAVED).unwrap();
    let (_directory, runtime) = open(provider.clone(), &vision);
    let error = runtime
        .handle()
        .describe_vision(image_request(b"hello"))
        .await
        .unwrap_err();
    assert!(matches!(error, VisionError::Failed), "{error}");
    let message = error.to_string();
    assert!(!message.contains("sk-live-secret-token"), "{message}");
    assert_eq!(provider.calls(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn saved_vision_changes_send_no_image_request() {
    let provider = RecordingProvider::replying("unused");
    let vision: serde_json::Value = serde_json::from_str(SAVED).unwrap();
    let (_directory, runtime) = open(provider.clone(), &vision);
    let handle = runtime.handle();
    handle
        .update::<VisionSettings>(|settings| {
            settings.active_provider = "openai-compatible".into();
            settings.active_model = "other-model".into();
            settings.context_window = 3;
        })
        .await
        .unwrap();
    let before = handle.vision_preference().await.unwrap();
    handle
        .update_vision_temperature(before, Some(0.4))
        .await
        .unwrap();
    assert_eq!(provider.calls(), 0);
    runtime.shutdown().await.unwrap();
}
