// SPDX-License-Identifier: MIT
//! Behavior carried over from the Flutter chat widget cases.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_core::cards::parse_card_json;
use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, PaintCommand, Runtime, TouchPhase};
use std::collections::HashMap;
use std::fmt::Write;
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

#[test]
fn history_timestamps_reject_invalid_epochs_on_user_and_assistant_replay() {
    let (directory, _executor, mut rt, _handle, session) = fixture(ChatSendMode::Enter, None);
    rt.set_viewport((1000.0, 1050.0), 1.0);
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute(
        "INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES
         ('timestamp-user',?1,'user','Initial timestamped question',1,'{}'),
         ('timestamp-assistant',?1,'assistant','',1,'{}')",
        [&session],
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, "message-timestamp-user")
            .is_some_and(|row| text_in(row, "Initial timestamped question"))
            && node(tree, "message-timestamp-assistant").is_some()
    });
    let timestamps = |rt: &Runtime<State>, id: &str| {
        let elements = rt.elements();
        let key = format!("message-{id}");
        let row = elements
            .iter()
            .find(|e| !e.exiting && !e.flying && e.key.as_ref() == Some(&key))
            .unwrap();
        elements
            .iter()
            .filter(|e| !e.exiting && !e.flying && under(e, row))
            .filter_map(|e| e.text.as_deref())
            .filter(|text| text.ends_with(" UTC"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // Valid timestamps are still hidden by default.
    assert!(timestamps(&rt, "timestamp-user").is_empty());
    assert!(timestamps(&rt, "timestamp-assistant").is_empty());
    rt.click("chat-style");
    rt.click("chat-metadata");
    rt.click("chat-style-close");
    rt.click("composer");
    type_text(&mut rt, "Keep this draft");
    for (index, (epoch, expected)) in [
        (0_i64, None),
        (-1, None),
        (8_640_000_000_000_001, None),
        (i64::MAX, None),
        (1, Some("00:00 UTC")),
        (8_640_000_000_000_000, Some("00:00 UTC")),
        (1_710_515_100_000, Some("15:05 UTC")),
    ]
    .into_iter()
    .enumerate()
    {
        let question = format!("Timestamp question {index}");
        let answer = if index % 2 == 0 {
            String::new()
        } else {
            format!("Timestamp answer {index}")
        };
        db.execute(
            "UPDATE messages SET content=?1, created_at=?2 WHERE id='timestamp-user'",
            rusqlite::params![question, epoch],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET content=?1, created_at=?2 WHERE id='timestamp-assistant'",
            rusqlite::params![answer, epoch],
        )
        .unwrap();
        rt.update(|s, _| s.refresh());
        wait_for(&mut rt, |tree| {
            node(tree, "message-timestamp-user").is_some_and(|row| text_in(row, &question))
        });
        rt.settle_all();
        rt.frame(DT);
        let elements = rt.elements();
        let mut row_tops = Vec::new();
        for id in ["timestamp-user", "timestamp-assistant"] {
            let key = format!("message-{id}");
            let row = elements
                .iter()
                .find(|e| !e.exiting && !e.flying && e.key.as_ref() == Some(&key))
                .unwrap();
            assert!(row.visible[2] > 0.0 && row.visible[3] > 0.0);
            row_tops.push(row.rect[1]);
            assert_eq!(
                timestamps(&rt, id),
                expected.into_iter().map(str::to_owned).collect::<Vec<_>>(),
                "wrong timestamp on {id} for epoch {epoch}"
            );
            let source = if id == "timestamp-user" {
                &question
            } else {
                &answer
            };
            if source.is_empty() {
                assert!(!elements.iter().any(|e| {
                    !e.exiting
                        && !e.flying
                        && under(e, row)
                        && e.key.as_deref() == Some("message-content")
                }));
            } else {
                assert!(elements.iter().any(|e| {
                    !e.exiting
                        && !e.flying
                        && under(e, row)
                        && e.text.as_deref() == Some(source.as_str())
                }));
            }
            assert!(rt.find(&format!("chat-fork-{id}")).is_some());
            let source_actions = id == "timestamp-user" || !answer.is_empty();
            assert_eq!(
                rt.find(&format!("chat-copy-{id}")).is_some(),
                source_actions
            );
            assert_eq!(rt.find(&format!("reply-{id}")).is_some(), source_actions);
            if let Some(expected) = expected {
                let label = elements
                    .iter()
                    .find(|e| {
                        !e.exiting
                            && !e.flying
                            && under(e, row)
                            && e.text.as_deref() == Some(expected)
                    })
                    .unwrap();
                let [width, height] = label.text_size.unwrap();
                assert!(
                    !label.text_cut
                        && width <= label.visible[2] + 1.0
                        && height <= label.visible[3] + 1.0,
                    "clipped timestamp on {id}"
                );
            }
        }
        assert!(
            row_tops[0] < row_tops[1],
            "timestamp filtering reordered tied rows"
        );
        assert_eq!(
            field_value(&rt.accessibility_json(), "composer"),
            "Keep this draft"
        );
    }
    rt.click("chat-style");
    rt.click("chat-metadata");
    rt.click("chat-style-close");
    assert!(timestamps(&rt, "timestamp-user").is_empty());
    assert!(timestamps(&rt, "timestamp-assistant").is_empty());
}

#[test]
fn live_reply_without_a_history_timestamp_stays_unstamped_after_refresh() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider));
    rt.set_viewport((1000.0, 1050.0), 1.0);
    rt.click("chat-style");
    rt.click("chat-metadata");
    rt.click("chat-style-close");
    rt.click("composer");
    type_text(&mut rt, "An unstamped live reply");
    rt.click("send");
    inputs[0]
        .send(Ok(ChatChunk::text("Still streaming")))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "stop").is_some() && text_in(tree, "Still streaming")
    });
    let id = executor
        .block_on(handle.turn(&session))
        .unwrap()
        .unwrap()
        .message_id;
    for refresh in [false, true] {
        if refresh {
            rt.update(|s, _| s.refresh());
            inputs[0]
                .send(Ok(ChatChunk::text(" after refresh")))
                .unwrap();
            wait_for(&mut rt, |tree| {
                text_in(tree, "Still streaming after refresh")
            });
        }
        let elements = rt.elements();
        let key = format!("message-{id}");
        let row = elements
            .iter()
            .find(|e| !e.exiting && !e.flying && e.key.as_ref() == Some(&key))
            .unwrap();
        assert!(!elements.iter().any(|e| {
            !e.exiting
                && !e.flying
                && under(e, row)
                && e.text.as_deref().is_some_and(|text| text.ends_with(" UTC"))
        }));
        assert!(rt.find(&format!("chat-copy-{id}")).is_some());
        assert!(rt.find(&format!("reply-{id}")).is_some());
    }
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "send").is_some());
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

// Exercise the mounted transcript rather than asking the Markdown parser what it
// would render. A code card owns a text child, sometimes inside a language group.
#[derive(Debug, PartialEq)]
enum Block<'a> {
    Prose(&'a str),
    Code(&'a str),
}
use Block::{Code, Prose};

fn under(child: &ElementInfo, parent: &ElementInfo) -> bool {
    child
        .path
        .strip_prefix(&parent.path)
        .is_some_and(|p| p.starts_with('/'))
}

fn content(rt: &Runtime<State>, id: &str) -> Vec<ElementInfo> {
    let nodes = rt.elements();
    let key = format!("message-{id}");
    let row = nodes
        .iter()
        .find(|e| !e.exiting && e.key.as_ref() == Some(&key))
        .unwrap();
    let body = nodes
        .iter()
        .find(|e| !e.exiting && under(e, row) && e.key.as_deref() == Some("message-content"))
        .unwrap();
    let prefix = format!("{}/", body.path);
    nodes
        .into_iter()
        .filter(|e| !e.exiting && !e.flying && e.path.starts_with(&prefix))
        .collect()
}

fn blocks(nodes: &[ElementInfo]) -> Vec<Block<'_>> {
    let mut code = None;
    let mut out = Vec::new();
    for node in nodes {
        if node.role == "code" {
            code = Some(node);
        }
        if let Some(text) = node.text.as_deref().filter(|s| !s.is_empty()) {
            assert!(!node.text_cut, "transcript text was elided");
            out.push(if code.is_some_and(|parent| under(node, parent)) {
                Code(text)
            } else {
                Prose(text)
            });
        }
    }
    out
}

fn assert_visible(nodes: &[ElementInfo], expected: &[Block<'_>]) {
    assert_eq!(blocks(nodes), expected);
    for node in nodes
        .iter()
        .filter(|e| e.text.as_ref().is_some_and(|s| !s.is_empty()))
    {
        assert!(
            node.visible[2] > 0.0 && node.visible[3] > 0.0 && node.opacity > 0.0,
            "not visible: {:?}",
            node.text
        );
    }
}

// Rune's layout inserts bidi isolates around some runs (even within a single
// paragraph). Selection excludes only the toolkit's uncopied bytes; stripping
// Unicode controls from ElementInfo.text would also erase authored characters.
fn assert_prose_tail(rt: &mut Runtime<State>, id: &str, before: &[Block<'_>], expected: &str) {
    let body = content(rt, id);
    let shown = blocks(&body);
    let Some((Prose(_), prefix)) = shown.split_last() else {
        panic!("missing final prose block");
    };
    assert!(prefix == before, "the preceding transcript blocks changed");
    let tail = body
        .iter()
        .rev()
        .find(|node| node.text.as_ref().is_some_and(|s| !s.is_empty()))
        .unwrap();
    assert!(tail.visible[2] > 0.0 && tail.visible[3] > 0.0 && tail.opacity > 0.0);
    rt.update(|_, tx| tx.select_text(&tail.path, 0..tail.text.as_ref().unwrap().len()));
    rt.frame(DT);
    assert_eq!(rt.selected_text().as_deref(), Some(expected));
}

fn assert_bold(rt: &mut Runtime<State>, id: &str, expected: &str) {
    let frame = rt.frame_snapshot(0.0).snapshot;
    let nodes = rt.elements();
    let key = format!("message-{id}");
    let row = nodes
        .iter()
        .find(|e| !e.exiting && e.key.as_ref() == Some(&key))
        .unwrap();
    // ElementInfo.text_style is the base paragraph style, not the resolved spans.
    let mut bold = String::new();
    for command in &frame.commands {
        if let PaintCommand::Text(run) = command
            && let Some(index) = run.element_index
            && under(&nodes[index], row)
            && nodes[index].text.as_deref() == Some(expected)
            && run.style.weight >= 600.0
            && run.color.a > 0.0
        {
            bold.push_str(&run.display[run.bytes.clone()]);
        }
    }
    assert_eq!(bold, expected);
}

fn select_and_copy(rt: &mut Runtime<State>, key: &str, expected: &str) {
    // The composer keeps focus through Send. Give the selection the keyboard
    // just as a press in the transcript does, before the platform Copy chord.
    rt.update(|_, tx| {
        tx.blur();
        tx.select_all_text(key);
    });
    rt.frame(DT);
    assert_eq!(rt.selected_text().as_deref(), Some(expected));
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    let write = rt.take_copy_request().expect("copy selected words");
    assert_eq!(write.content().text(), expected);
    assert!(write.content().html().is_none());
}

fn chunks(source: &str, size: usize) -> Vec<&str> {
    source
        .as_bytes()
        .chunks(size)
        .map(|b| std::str::from_utf8(b).unwrap())
        .collect()
}

fn replay(
    chunks: &[&str],
    live_tail: &str,
    finish: Result<ChatChunk, LlmError>,
    inspect: impl FnOnce(&mut Runtime<State>, &str),
) {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider));
    rt.set_viewport((1000.0, 1050.0), 1.0);
    rt.click("composer");
    type_text(&mut rt, "Show me");
    rt.click("send");
    let mut raw = String::new();
    for chunk in chunks {
        inputs[0].send(Ok(ChatChunk::text(*chunk))).unwrap();
        raw.push_str(chunk);
        wait_for(&mut rt, |tree| {
            node(tree, "stop").is_some()
                && executor
                    .block_on(handle.turn(&session))
                    .unwrap()
                    .is_some_and(|turn| turn.text == raw && turn.outcome.is_none())
        });
    }
    let id = executor
        .block_on(handle.turn(&session))
        .unwrap()
        .unwrap()
        .message_id;
    let row = format!("message-{id}");
    wait_for(&mut rt, |tree| {
        node(tree, &row).is_some_and(|n| text_in(n, live_tail))
    });
    assert!(
        rt.find("generated-surface-0").is_none(),
        "live JSON is not a surface"
    );
    let failed = finish.is_err();
    inputs[0].send(finish).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "send").is_some()
            && node(tree, &row).is_some()
            && node(tree, "chat-reply-error").is_some() == failed
    });
    rt.settle_all();
    rt.frame(DT);
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(history.iter().find(|r| r.id == id).unwrap().content, raw);
    inspect(&mut rt, &id);
}

#[test]
fn assistant_emphasis_paints_bold_but_selection_copies_just_the_word() {
    replay(
        &["**bold**"],
        "bold",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(&content(rt, id), &[Prose("bold")]);
            assert_bold(rt, id, "bold");
            select_and_copy(rt, &format!("message-{id}"), "bold");
            rt.click(&format!("chat-copy-{id}"));
            assert_eq!(rt.take_copy_request().as_deref(), Some("**bold**"));
        },
    );
}

const SURFACE: &str = concat!(
    "<|ACTOR|>\n**Bold intro**\n```json\n",
    r#"{"version":"v0.9","createSurface":{"surfaceId":"md-card","catalogId":"https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json"}}"#,
    "\n```\n```json\n",
    r#"{"version":"v0.9","updateComponents":{"surfaceId":"md-card","components":[{"id":"root","component":"Text","text":"Marker widget"}]}}"#,
    "\n```\n"
);

#[test]
fn actor_stream_keeps_bold_intro_and_only_mounts_the_widget_on_success() {
    replay(
        &chunks(SURFACE, 37),
        "Marker widget",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            let body = content(rt, id);
            assert_visible(&body, &[Prose("Bold intro"), Prose("Marker widget")]);
            assert_eq!(
                body.iter()
                    .filter(|e| e.key.as_deref() == Some("generated-surface-0"))
                    .count(),
                1
            );
            assert_bold(rt, id, "Bold intro");
            select_and_copy(rt, "surface-prose-0", "Bold intro");
            rt.click(&format!("chat-copy-{id}"));
            assert_eq!(
                rt.take_copy_request().as_deref(),
                SURFACE.strip_prefix("<|ACTOR|>")
            );
        },
    );
    replay(
        &chunks(SURFACE, 37),
        "Marker widget",
        Err(LlmError::Provider("failed".into())),
        |rt, id| {
            assert_surface_fallback(rt, id, SURFACE);
        },
    );
}

fn assert_surface_fallback(rt: &mut Runtime<State>, id: &str, raw: &str) {
    let body = content(rt, id);
    assert!(
        !body
            .iter()
            .any(|e| e.key.as_deref() == Some("generated-surface-0")
                || matches!(e.role, "link" | "image"))
    );
    let mut json = raw.lines().filter(|line| line.starts_with('{'));
    assert_visible(
        &body,
        &[
            Prose("Bold intro"),
            Code(json.next().unwrap()),
            Code(json.next().unwrap()),
        ],
    );
    rt.click(&format!("chat-copy-{id}"));
    assert_eq!(
        rt.take_copy_request().as_deref(),
        raw.strip_prefix("<|ACTOR|>")
    );
}

#[test]
fn unsupported_generated_image_keeps_both_fenced_messages_as_readable_code() {
    let raw = SURFACE.replace(
        r#""Text","text":"Marker widget""#,
        r#""Image","url":"https://example.invalid/private""#,
    );
    replay(
        &[&raw],
        "example.invalid/private",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_surface_fallback(rt, id, &raw);
        },
    );
}

#[test]
fn incomplete_json_and_replayed_unclosed_fences_keep_the_tail_in_prose() {
    replay(
        &[
            "before\n",
            "```json\n{\"version\":\"v0.9\",",
            "\"createSurface\": nope}",
            "\nafter",
        ],
        "after",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert!(rt.find("generated-surface-0").is_none());
            assert_visible(
                &content(rt, id),
                &[
                    Prose("before"),
                    Prose("{\"version\":\"v0.9\",\"createSurface\": nope}\nafter"),
                ],
            );
        },
    );
    replay(
        &chunks("before\n```json\n{\"a\":1}\nafter", 7),
        "after",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(
                &content(rt, id),
                &[Prose("before"), Prose("{\"a\":1}\nafter")],
            );
        },
    );
}

#[test]
fn streamed_tildes_split_backticks_and_indented_closers_end_before_prose() {
    let tilde =
        "Here is the payload:\n~~~dart\nfinal answer = 42;\nprint(answer);\n~~~\nand that is all.";
    replay(
        &chunks(tilde, 41),
        "and that is all.",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(
                &content(rt, id),
                &[
                    Prose("Here is the payload:"),
                    Code("final answer = 42;\nprint(answer);"),
                    Prose("and that is all."),
                ],
            );
            select_and_copy(
                rt,
                &format!("message-{id}"),
                "Here is the payload:\n\nfinal answer = 42;\nprint(answer);\n\nand that is all.",
            );
        },
    );
    replay(
        &["before\n``", "`\npython\nprint(1)\n``", "`\ndone"],
        "done",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(
                &content(rt, id),
                &[Prose("before"), Code("python\nprint(1)"), Prose("done")],
            );
        },
    );
    replay(
        &chunks("```dart\n  let x = 1;\n ```\nafter", 5),
        "after",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(&content(rt, id), &[Code("  let x = 1;"), Prose("after")]);
        },
    );
}

#[test]
fn source_copy_and_reply_drop_act_but_never_add_a_fence() {
    for (raw, clean) in [
        ("Hello<|ACT|>, world", "Hello, world"),
        ("Hi <|ACT>there", "Hi there"),
    ] {
        replay(&[raw], clean, Ok(ChatChunk::finish("stop")), |rt, id| {
            assert_visible(&content(rt, id), &[Prose(clean)]);
            assert!(!text_in(&rt.accessibility_json(), "<|"));
            rt.click(&format!("chat-copy-{id}"));
            assert_eq!(rt.take_copy_request().as_deref(), Some(clean));
        });
    }
    let raw = "Hello<|ACT|>, world\n```python\nprint(1)\ncopied trail";
    replay(
        &[raw],
        "copied trail",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_visible(
                &content(rt, id),
                &[Prose("Hello, world"), Prose("print(1)\ncopied trail")],
            );
            rt.click(&format!("chat-copy-{id}"));
            assert_eq!(
                rt.take_copy_request().as_deref(),
                Some("Hello, world\n```python\nprint(1)\ncopied trail")
            );
            rt.click(&format!("reply-{id}"));
            assert_eq!(
                field_value(&rt.accessibility_json(), "composer"),
                "> Hello, world\n> ```python\n> print(1)\n> copied trail\n\n"
            );
        },
    );
}

fn assert_no_source_actions(rt: &Runtime<State>, id: &str) {
    let tree = rt.accessibility_json();
    let row = node(&tree, &format!("message-{id}")).unwrap();
    assert!(node(row, &format!("chat-fork-{id}")).is_some());
    assert!(node(row, &format!("chat-copy-{id}")).is_none());
    assert!(node(row, &format!("reply-{id}")).is_none());
}

#[test]
fn a_swipe_cannot_cross_a_live_markers_disappearance_or_recovery() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Show me");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("<|ACT"))).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "stop").is_some()
            && text_in(tree, "<|ACT")
            && field_value(tree, "composer").is_empty()
    });
    let id = executor
        .block_on(handle.turn(&session))
        .unwrap()
        .unwrap()
        .message_id;
    let row = format!("message-{id}");
    let copy = format!("chat-copy-{id}");
    let reply = format!("reply-{id}");
    rt.click(&copy);
    assert_eq!(rt.take_copy_request().as_deref(), Some("<|ACT"));
    rt.click("composer");
    type_text(&mut rt, "draft");
    rt.key(Key::Left.into());
    rt.frame(DT);
    let element = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap()
    };
    assert_eq!(element(&rt, "composer").edit_range, Some([4, 4]));
    rt.update(|_, tx| tx.blur());
    rt.frame(DT);
    let start_swipe = |rt: &mut Runtime<State>, time| {
        let [x, y, w, _] = element(rt, &row).rect;
        // Start on article padding, not selectable text or a button.
        let (x, y) = (x + w * 0.5, y + 8.0);
        rt.touch(1, TouchPhase::Started, x, y, time);
        rt.touch(1, TouchPhase::Moved, x - 72.0, y, time + 0.05);
        rt.frame(DT);
        (x - 72.0, y)
    };
    let source = "  usable  \r\n";
    for (time, delta, shown) in [(1.0, "|>", "…"), (2.0, source, "usable")] {
        let (x, y) = start_swipe(&mut rt, time);
        inputs[0].send(Ok(ChatChunk::text(delta))).unwrap();
        wait_for(&mut rt, |tree| {
            node(tree, &row).is_some_and(|n| text_in(n, shown))
        });
        rt.touch(1, TouchPhase::Ended, x, y, time + 0.1);
        rt.frame(DT);
        if shown == "…" {
            assert_no_source_actions(&rt, &id);
        }
        assert!(!element(&rt, "composer").focused);
        assert_eq!(field_value(&rt.accessibility_json(), "composer"), "draft");
        assert!(rt.find("chat-reply-preview").is_none());
        assert!(rt.take_copy_request().is_none());
    }
    assert!(rt.find(&reply).is_some());
    rt.click(&copy);
    assert_eq!(rt.take_copy_request().as_deref(), Some(source));
    let (x, y) = start_swipe(&mut rt, 3.0);
    rt.touch(1, TouchPhase::Ended, x, y, 3.1);
    rt.frame(DT);
    assert!(element(&rt, "composer").focused);
    assert_eq!(
        field_value(&rt.accessibility_json(), "composer"),
        "draf>   usable  \r\n> \n\nt"
    );
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "send").is_some());
}

#[test]
fn unfinished_emphasis_is_styled_while_live_but_fully_readable_on_failure() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session) =
        fixture(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Wait");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("**Partial"))).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "stop").is_some() && text_in(tree, "Partial")
    });
    let turn = executor.block_on(handle.turn(&session)).unwrap().unwrap();
    let id = &turn.message_id;
    rt.settle_all();
    rt.frame(DT);
    assert_visible(&content(&rt, id), &[Prose("Partial")]);
    assert_bold(&mut rt, id, "Partial");
    rt.click(&format!("chat-copy-{id}"));
    assert_eq!(rt.take_copy_request().as_deref(), Some("**Partial"));
    inputs[0]
        .send(Err(LlmError::Provider("interrupted".into())))
        .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-reply-error").is_some());
    rt.settle_all();
    rt.frame(DT);
    assert_prose_tail(&mut rt, id, &[], "**Partial");
}

// Import through the same revisioned profile operation as Data Management. The
// user row is not passed through composer trimming or assistant marker cleanup.
fn user_history(raw: &str) -> Runtime<State> {
    let size = (1000.0, 900.0);
    let mut rt = anima_app::test_app("floating", size)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut session = executor.block_on(handle.active_session()).unwrap().unwrap();
    session.updated_at = i64::MAX - 1;
    let jsonl = format!(
        "{}\n{}\n",
        serde_json::json!({"type":"session", "session":session}),
        serde_json::json!({"type":"message", "message":{
            "id":"imported", "session_id":session.id, "role":"user", "content":raw,
            "created_at":session.created_at, "metadata":{}
        }})
    );
    executor
        .block_on(handle.import_session(jsonl.into_bytes()))
        .unwrap();
    wait_for(&mut rt, |tree| node(tree, "message-imported").is_some());
    rt.update(|_, tx| tx.scroll_into_view("chat-fork-imported"));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(DT);
    rt
}

fn copy_imported(rt: &mut Runtime<State>, raw: &str) {
    rt.click("chat-copy-imported");
    assert!(
        rt.take_copy_request().as_deref() == Some(raw),
        "Copy source altered the imported message"
    );
}

#[test]
fn history_keeps_invalid_info_and_each_repaired_tail_outside_code() {
    for (raw, expected) in [
        (
            "see this\n```python\nprint(1)\nand thats it",
            vec![Prose("see this"), Prose("print(1)\nand thats it")],
        ),
        (
            "``` foo`bar\nnot a fence\n````\ntrailing secret prose",
            vec![
                Prose("``` foo`bar\nnot a fence"),
                Prose("trailing secret prose"),
            ],
        ),
        (
            "before\r\n```python\r\nprint(1)\r\nafter crlf",
            vec![Prose("before"), Prose("print(1)\nafter crlf")],
        ),
        (
            "before\r\n```python\r\nprint(1)\r\nafter",
            vec![Prose("before"), Prose("print(1)\nafter")],
        ),
        (
            "A\n```one\nb\n```two\nfinal tail visible",
            vec![Prose("A"), Prose("b"), Prose("final tail visible")],
        ),
        (
            "```dart\n  let x = 1;\n ```\nafter",
            vec![Code("  let x = 1;"), Prose("after")],
        ),
    ] {
        let mut rt = user_history(raw);
        assert_visible(&content(&rt, "imported"), &expected);
        copy_imported(&mut rt, raw);
    }
}

#[test]
fn quoted_history_preserves_the_body_and_only_a_long_enough_fence_closes_code() {
    for (raw, expected) in [
        (
            "> ```js\n> code\n> after quoted prose",
            vec![Prose("code\nafter quoted prose")],
        ),
        ("> ```js\n> code\n> after", vec![Prose("code\nafter")]),
        (
            "> ````js\n> ```\n> code\n> ````\n> after",
            vec![Code("```\ncode"), Prose("after")],
        ),
    ] {
        let rt = user_history(raw);
        let body = content(&rt, "imported");
        assert_visible(&body, &expected);
        let quote = body.iter().find(|node| node.role == "blockquote").unwrap();
        assert!(
            body.iter()
                .filter(|e| e.text.is_some())
                .all(|e| under(e, quote))
        );
    }
}

#[test]
fn blank_history_and_marker_only_replies_keep_fork_but_have_no_source_actions() {
    for raw in ["", " \t\r\n\u{a0}", " \t\u{feff}\u{a0}\r\n"] {
        assert_no_source_actions(&user_history(raw), "imported");
    }
    replay(
        &["<|ACT|>"],
        "…",
        Ok(ChatChunk::finish("stop")),
        |rt, id| {
            assert_no_source_actions(rt, id);
            assert!(text_in(
                node(&rt.accessibility_json(), &format!("message-{id}")).unwrap(),
                "…"
            ));
        },
    );
    let raw = "  <|ACT|>  ";
    let mut rt = user_history(raw);
    copy_imported(&mut rt, raw);
    rt.click("reply-imported");
    assert_eq!(
        field_value(&rt.accessibility_json(), "composer"),
        ">   <|ACT|>  \n\n"
    );
}

#[test]
fn reply_quotes_literal_user_markers_crlf_and_the_final_empty_line() {
    let raw = "> ```rs\r\n> hi <|ACTOR|>\r\nplain\r\n";
    let mut rt = user_history(raw);
    let body = content(&rt, "imported");
    assert_visible(&body, &[Prose("hi <|ACTOR|>\nplain")]);
    copy_imported(&mut rt, raw);
    rt.click("reply-imported");
    assert_eq!(
        field_value(&rt.accessibility_json(), "composer"),
        "> > ```rs\r\n> > hi <|ACTOR|>\r\n> plain\r\n> \n\n"
    );
}

#[test]
fn untrusted_markup_is_selectable_without_launching_or_acting_on_a_swipe() {
    let raw = concat!(
        "[Select this sentence](https://example.invalid/page)\n\n",
        "![Orion illustration](https://example.invalid/orion.png)\n\n",
        "Replace <name> with [local](file:///private).\n\n- [ ] Read only"
    );
    let mut rt = user_history(raw);
    let frame = rt.frame_snapshot(0.0).snapshot;
    let nodes = rt.elements();
    let row = nodes
        .iter()
        .find(|e| e.key.as_deref() == Some("message-imported"))
        .unwrap();
    for command in frame.commands {
        match command {
            PaintCommand::Text(run) if run.element_index.is_some_and(|i| under(&nodes[i], row)) => {
                assert!(run.link_url.is_none());
            }
            PaintCommand::Image {
                element_index: Some(i),
                ..
            } if under(&nodes[i], row) => {
                panic!("Markdown images should be alt text only");
            }
            _ => {}
        }
    }
    let body = content(&rt, "imported");
    assert!(!body.iter().any(|e| matches!(e.role, "link" | "button")));
    assert!(body.iter().any(|e| e.role == "checkbox" && !e.focusable));
    assert!(
        body.iter()
            .any(|e| e.text.as_deref() == Some("Orion illustration") && e.visible[3] > 0.0)
    );
    assert!(
        body.iter()
            .any(|e| e.text.as_deref() == Some("Replace <name> with local."))
    );
    let label = body
        .iter()
        .find(|e| e.text.as_deref() == Some("Select this sentence"))
        .unwrap();
    let [x, y, _, h] = label.rect;
    let y = y + h / 2.0;
    rt.pointer_move(x + 110.0, y);
    rt.pointer_down(x + 110.0, y);
    rt.pointer_move(x + 1.0, y);
    rt.frame(DT);
    rt.pointer_up(x + 1.0, y);
    rt.frame(DT);
    assert!(rt.selected_text().is_some_and(|s| s.contains("this")));
    assert!(rt.find("chat-reply-preview").is_none());
    assert!(field_value(&rt.accessibility_json(), "composer").is_empty());
    rt.pointer_move(x + 8.0, y);
    rt.pointer_down(x + 8.0, y);
    rt.pointer_up(x + 8.0, y);
    rt.frame(DT);
    assert!(rt.take_url_requests().is_empty());
    copy_imported(&mut rt, raw);
}

#[test]
fn interleaved_quoted_fences_preserve_every_body_at_its_depth() {
    let mut raw = String::new();
    let mut expected = String::new();
    for i in 0..100 {
        let quote = "> ".repeat(i % 5 + 1);
        let marker = if i % 2 == 0 { "```" } else { "~~~" };
        writeln!(raw, "{quote}{marker}lang{i}\n{quote} body {i}").unwrap();
        writeln!(
            expected,
            "{quote}{marker}lang{i}\n{quote}{marker}\n{quote} body {i}"
        )
        .unwrap();
    }
    let raw = raw.trim_end();
    let start = Instant::now();
    let preview = anima_runtime::display::balance_chat_code_fences(raw);
    eprintln!(
        "chat_interleaved_fence_balance_us={}",
        start.elapsed().as_micros()
    );
    assert_eq!(preview, expected.trim_end());
    let rt = user_history(raw);
    let body = content(&rt, "imported");
    let mut words = body
        .iter()
        .filter(|e| e.text.as_deref().is_some_and(|s| !s.is_empty()));
    for i in 0..100 {
        let word = words.next().unwrap();
        assert_eq!(word.text.as_ref().unwrap().trim(), format!("body {i}"));
        assert_eq!(
            body.iter()
                .filter(|p| p.role == "blockquote" && under(word, p))
                .count(),
            i % 5 + 1
        );
    }
    assert!(words.next().is_none());
}

const CUT: &str = "… (truncated)";

fn assert_truncated(rt: &mut Runtime<State>, raw: &str, prefix: &str) {
    assert_prose_tail(rt, "imported", &[Prose(prefix)], CUT);
    copy_imported(rt, raw);
}

#[test]
fn history_preserves_all_two_thousand_lines_and_marks_only_the_extra_tail() {
    let lines = (1..2000)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    for ending in ["", "\n"] {
        let raw = format!("```dart\n{lines}{ending}");
        let mut rt = user_history(&raw);
        assert!(
            blocks(&content(&rt, "imported")) == [Prose(&lines)],
            "an in-budget line was lost or marked truncated"
        );
        copy_imported(&mut rt, &raw);
    }
    let raw = format!(
        "```dart\r\n{}\r\ntail sentinel",
        lines.replace('\n', "\r\n")
    );
    assert_truncated(&mut user_history(&raw), &raw, &lines);
}

#[test]
fn after_the_repair_limit_the_last_code_body_and_tail_are_still_readable() {
    let mut raw = String::new();
    for i in 0..257 {
        writeln!(raw, "```lang{i}\nbody {i}").unwrap();
    }
    raw.push_str("tail after 257");
    let mut rt = user_history(&raw);
    let body = content(&rt, "imported");
    let mut shown = blocks(&body).into_iter();
    for i in 0..256 {
        assert_eq!(shown.next(), Some(Prose(&format!("body {i}"))));
    }
    assert_eq!(shown.next(), Some(Code("body 256\ntail after 257")));
    assert!(shown.next().is_none());
    assert!(
        body.iter()
            .any(|e| e.text.as_deref() == Some("body 256\ntail after 257") && e.visible[3] > 0.0)
    );
    copy_imported(&mut rt, &raw);
}

#[test]
fn narrow_transcript_keeps_the_header_and_message_action_labels_in_view() {
    let size = (390.0, 844.0);
    let mut rt = anima_app::test_app("chat-markdown", size)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    wait_for(&mut rt, |tree| {
        node(tree, "message-preview-markdown").is_some()
    });
    rt.settle_all();
    rt.frame(DT);
    let elements = rt.elements();
    let find = |key: &str| {
        elements
            .iter()
            .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
    };
    let header = find("chat-header");
    let title = elements
        .iter()
        .find(|e| under(e, header) && e.role == "heading")
        .unwrap();
    assert_eq!(title.text.as_deref(), Some("Observatory"));
    assert!(!title.text_cut && title.visible[2] > 0.0);
    for (parent, keys) in [
        (
            "chat-header",
            &["chat-fold", "chat-mute", "chat-style", "chat-providers"][..],
        ),
        (
            "message-preview-markdown",
            &[
                "reply-preview-markdown",
                "chat-copy-preview-markdown",
                "chat-fork-preview-markdown",
            ][..],
        ),
    ] {
        let panel = find(parent);
        let [x, _, width, _] = panel.rect;
        for key in keys {
            let button = find(key);
            let [bx, _, bw, bh] = button.rect;
            assert!(
                bx >= x - 0.5 && bx + bw <= x + width + 0.5,
                "{key} overflows {parent}"
            );
            assert!(
                bw >= 48.0
                    && bh >= 48.0
                    && button.visible[2] >= bw - 0.5
                    && button.visible[3] >= bh - 0.5,
                "clipped target {key}"
            );
            let label = elements
                .iter()
                .find(|e| under(e, button) && e.text.is_some() && e.text == button.label)
                .unwrap();
            assert!(
                !label.text_cut
                    && label.visible[2] >= label.rect[2] - 0.5
                    && label.visible[3] >= label.rect[3] - 0.5,
                "clipped label {key}"
            );
        }
    }
    rt.click("chat-copy-preview-markdown");
    assert!(
        rt.take_copy_request()
            .is_some_and(|text| text.starts_with("**Night sky**"))
    );
    rt.click("chat-providers");
    assert_eq!(rt.state.screen, anima_app::Screen::Providers);
}

#[test]
fn oversized_fenced_and_scalar_boundary_previews_cut_only_whole_characters() {
    const CAP: usize = 256 * 1024;
    let padding = "x".repeat(257 * 1024);
    let raw = format!("```dart\r\n{padding}\r\ntail sentinel");
    assert_truncated(
        &mut user_history(&raw),
        &raw,
        &padding[..CAP - "```dart\n".len()],
    );
    let prefix = &padding[..CAP - 1];
    let raw = format!("{prefix}\u{1f600}tail sentinel");
    assert_truncated(&mut user_history(&raw), &raw, prefix);
}
