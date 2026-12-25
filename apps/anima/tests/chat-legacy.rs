// SPDX-License-Identifier: MIT
//! Behavior carried over from the Flutter chat widget cases.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_core::cards::parse_card_json;
use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const SIZE: (f32, f32) = (1000.0, 700.0);
const DT: f64 = 1.0 / 60.0;

struct ControlledProvider {
    streams: Mutex<std::collections::VecDeque<UnboundedReceiver<Result<ChatChunk, LlmError>>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ControlledProvider {
    fn new(count: usize) -> (Arc<Self>, Vec<UnboundedSender<Result<ChatChunk, LlmError>>>) {
        let mut streams = Vec::new();
        let mut inputs = Vec::new();
        for _ in 0..count {
            let (input, stream) = unbounded_channel();
            streams.push(stream);
            inputs.push(input);
        }
        (
            Arc::new(Self {
                streams: Mutex::new(streams.into()),
                requests: Mutex::new(Vec::new()),
            }),
            inputs,
        )
    }
}

#[async_trait::async_trait]
impl ChatProvider for ControlledProvider {
    fn id(&self) -> &str {
        "openai-compatible"
    }
    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(Vec::new())
    }
    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.requests.lock().unwrap().push(request);
        let stream = self
            .streams
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| LlmError::Provider("No controlled stream remains".into()))?;
        Ok(Box::pin(futures_util::stream::unfold(
            Some(stream),
            |stream| async move {
                let mut stream = stream?;
                let item = stream.recv().await?;
                let live = matches!(&item, Ok(chunk) if chunk.finish_reason.is_none());
                Some((item, live.then_some(stream)))
            },
        )))
    }
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn field_value(tree: &Value, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(tree, key).and_then(walk).unwrap_or_default()
}

fn text_in(tree: &Value, value: &str) -> bool {
    tree.get("name")
        .and_then(Value::as_str)
        .is_some_and(|text| text.contains(value))
        || tree
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|children| children.iter().any(|child| text_in(child, value)))
}

fn wait_for(rt: &mut Runtime<State>, predicate: impl Fn(&Value) -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        rt.frame(DT);
        if predicate(&rt.accessibility_json()) {
            return;
        }
        assert!(
            Instant::now() < end,
            "chat did not reach the expected visible state"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn type_text(rt: &mut Runtime<State>, value: &str) {
    for character in value.chars() {
        rt.key(KeyEvent::from(Key::Text(character.to_string())));
    }
    rt.frame(DT);
}

fn fixture(
    mode: ChatSendMode,
    provider: Option<Arc<dyn ChatProvider>>,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
) {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let selected = provider.is_some();
    let runtime = executor.block_on(async {
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        match provider {
            Some(provider) => Companion::open_with_providers(
                paths,
                HashMap::from([("openai-compatible".into(), provider)]),
            )
            .unwrap(),
            None => Companion::open(paths).unwrap(),
        }
    });
    let handle = runtime.handle();
    let first = executor.block_on(async {
        let card = handle
            .create_card(
                "Mira",
                r#"{"name":"Mira","description":"A thoughtful companion"}"#.into(),
            )
            .await
            .unwrap();
        let first = handle
            .create_session_with_metadata(
                "First conversation",
                serde_json::json!({"characterId":card.id}),
            )
            .await
            .unwrap();
        handle
            .update::<ChatSettings>(move |settings| {
                settings.send_mode = mode;
                settings.suggest_mode = ChatSuggestMode::Disabled;
            })
            .await
            .unwrap();
        if selected {
            handle
                .select_provider("openai-compatible", "controlled")
                .await
                .unwrap();
        }
        first.id
    });
    let mut rt = test_app_with_runtime("floating", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "composer").is_some() && node(tree, "chat-loading").is_none()
    });
    (directory, executor, rt, handle, first)
}

fn rwkv_archetype(bytes: &[u8]) -> Option<String> {
    let card = parse_card_json(bytes).ok()?;
    card.airi_extension()?.rwkv.as_ref()?.archetype.clone()
}

#[test]
fn rwkv_archetype_key_parses_from_bare_and_data_wrapped_cards() {
    let bare = serde_json::json!({
        "name": "Mira",
        "extensions": {"airi": {"rwkv": {"archetype": "happy"}}}
    });
    assert_eq!(
        rwkv_archetype(bare.to_string().as_bytes()).as_deref(),
        Some("happy")
    );

    let wrapped = serde_json::json!({
        "spec": "chara_card_v2",
        "data": {"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": "sad"}}}}
    });
    assert_eq!(
        rwkv_archetype(wrapped.to_string().as_bytes()).as_deref(),
        Some("sad")
    );

    let root_wins = serde_json::json!({
        "name": "Mira",
        "extensions": {"airi": {"rwkv": {"archetype": "angry"}}},
        "data": {"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": "sad"}}}}
    });
    assert_eq!(
        rwkv_archetype(root_wins.to_string().as_bytes()).as_deref(),
        Some("angry")
    );

    let malformed_data_falls_back_to_root = serde_json::json!({
        "spec": "chara_card_v2",
        "name": "Mira",
        "extensions": {"airi": {"rwkv": {"archetype": "angry"}}},
        "data": {"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": 42}}}}
    });
    assert_eq!(
        rwkv_archetype(malformed_data_falls_back_to_root.to_string().as_bytes()).as_deref(),
        Some("angry")
    );

    let unknown = serde_json::json!({
        "name": "Mira",
        "extensions": {"airi": {"rwkv": {"archetype": "not-an-archetype"}}}
    });
    assert_eq!(
        rwkv_archetype(unknown.to_string().as_bytes()).as_deref(),
        Some("not-an-archetype")
    );
}

#[test]
fn invalid_rwkv_archetype_levels_and_values_fail_closed() {
    assert_eq!(rwkv_archetype(b"null"), None);
    assert_eq!(rwkv_archetype(b"{}"), None);
    for value in [
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": {}}}}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": null}}}}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": 42}}}}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": ["happy"]}}}}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": {"archetype": {"key": "happy"}}}}}),
        serde_json::json!({"name": "Mira", "extensions": "not a map"}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": "not a map"}}),
        serde_json::json!({"name": "Mira", "extensions": {"airi": {"rwkv": ["not a map"]}}}),
    ] {
        assert_eq!(
            rwkv_archetype(value.to_string().as_bytes()),
            None,
            "{value}"
        );
    }
}

#[test]
fn gen_ui_send_carries_the_typed_text() {
    let (provider, mut inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "make a widget");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "stop").is_some());
    let request = loop {
        if let Some(request) = provider.requests.lock().unwrap().pop() {
            break request;
        }
        executor.block_on(async { tokio::time::sleep(Duration::from_millis(2)).await });
        rt.frame(DT);
    };
    let input = inputs.remove(0);
    input.send(Ok(ChatChunk::finish("stop"))).unwrap();
    drop(input);
    assert!(
        request
            .messages
            .iter()
            .any(|message| message.content == "make a widget")
    );
    wait_for(&mut rt, |tree| node(tree, "send").is_some());
    let rows = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(rows[0].content, "make a widget");
}

#[test]
fn failed_provider_reply_keeps_user_row_and_acceptance_text_in_recall() {
    let (provider, mut inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "retry me");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "stop").is_some());
    let input = inputs.remove(0);
    input.send(Err(LlmError::Provider("boom".into()))).unwrap();
    drop(input);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-reply-error").is_some() && node(tree, "send").is_some()
    });
    assert_eq!(field_value(&rt.accessibility_json(), "composer"), "");
    let rows = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(rows.iter().filter(|row| row.role == "user").count(), 1);
    assert_eq!(rows[0].content, "retry me");
    assert!(rows.iter().all(|row| row.role != "assistant"));
    assert_eq!(field_value(&rt.accessibility_json(), "composer"), "");
    let _ = text_in(&rt.accessibility_json(), "boom");
}
