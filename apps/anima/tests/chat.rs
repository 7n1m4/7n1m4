// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

#[path = "support/capture.rs"]
mod capture;

use anima_app::{Screen, State, test_app_with_runtime};
use anima_core::settings::{
    CardsSettings, ChatSendMode, ChatSettings, ChatSuggestMode, SpeechSettings,
};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::{ProfilePaths, Runtime as Companion, cards::CardFlag};
use anima_store::CardMetadata;
use rune::rune_json::Value;
use rune::{Env, FileHandle, Key, KeyEvent, Mods, PaintCommand, Runtime};
use std::time::{Duration, Instant};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

type StreamInput = UnboundedSender<Result<ChatChunk, LlmError>>;

struct ControlledProvider {
    streams: Mutex<VecDeque<UnboundedReceiver<Result<ChatChunk, LlmError>>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ControlledProvider {
    fn new(count: usize) -> (Arc<Self>, Vec<StreamInput>) {
        let mut streams = VecDeque::new();
        let mut inputs = Vec::new();
        for _ in 0..count {
            let (input, stream) = unbounded_channel();
            streams.push_back(stream);
            inputs.push(input);
        }
        (
            Arc::new(Self {
                streams: Mutex::new(streams),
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
                // A real provider closes the stream after its terminal chunk.
                let live = matches!(&item, Ok(chunk) if chunk.finish_reason.is_none());
                Some((item, live.then_some(stream)))
            },
        )))
    }
}

const SIZE: (f32, f32) = (1000.0, 700.0);
const DT: f64 = 1.0 / 60.0;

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

#[track_caller]
fn wait_for(rt: &mut Runtime<State>, predicate: impl Fn(&Value) -> bool) {
    // Parallel test binaries contend for CPU; the bound guards hangs, not
    // logic, so keep it generous (known-env flake at 3s under full-binary load).
    let end = Instant::now() + Duration::from_secs(8);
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

fn replace_draft(rt: &mut Runtime<State>, value: &str) {
    rt.click("composer");
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    type_text(rt, value);
}

fn choose_add(rt: &mut Runtime<State>, key: &str) {
    rt.click("chat-add");
    rt.click(key);
}

fn editor(rt: &Runtime<State>) -> String {
    field_value(&rt.accessibility_json(), "composer")
}

fn has_state(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key).is_some_and(|n| {
        n.get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
    })
}

fn is_disabled(tree: &Value, key: &str) -> bool {
    has_state(tree, key, "disabled")
}

/// A composer is usable only once the session finished loading: while the
/// switch is in flight the field renders disabled and ignores input.
fn composer_ready(tree: &Value) -> bool {
    node(tree, "composer").is_some() && !is_disabled(tree, "composer")
}

fn fixture(
    mode: ChatSendMode,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
    String,
) {
    fixture_with_provider(mode, None)
}

fn fixture_with_provider(
    mode: ChatSendMode,
    provider: Option<Arc<dyn ChatProvider>>,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
    String,
) {
    fixture_scene("floating", mode, provider)
}

fn fixture_scene(
    scene: &str,
    mode: ChatSendMode,
    provider: Option<Arc<dyn ChatProvider>>,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
    String,
) {
    let selected = provider.is_some();
    fixture_selection(scene, mode, provider, selected)
}

fn fixture_selection(
    scene: &str,
    mode: ChatSendMode,
    provider: Option<Arc<dyn ChatProvider>>,
    selected: bool,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
    String,
) {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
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
    let (first, second) = executor.block_on(async {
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
        let second = handle
            .create_session_with_metadata(
                "Second conversation",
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
        (first.id, second.id)
    });
    let mut rt = test_app_with_runtime(scene, SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "composer").is_some() && node(tree, "chat-loading").is_none()
    });
    (directory, executor, rt, handle, first, second)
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

fn waiting_card(phrase: &str) -> String {
    serde_json::json!({
        "name": "Mira",
        "extensions": {"airi": {"acting": {"pacing": {
            "enabled": true,
            "fillers": [{"text": phrase, "category": "generic", "enabled": true}]
        }}}}
    })
    .to_string()
}

fn filler_choice(tree: &Value, phrase: &str, armed: bool) -> bool {
    node(tree, "chat-filler")
        .and_then(|choice| choice.get("role"))
        .and_then(Value::as_str)
        == Some("switch")
        && has_state(tree, "chat-filler", "checked") == armed
        && text_in(tree, phrase)
        && text_in(tree, "Next Send only")
        && text_in(
            tree,
            "Your saved speech provider may charge for one extra synthesis.",
        )
}

fn offer_filler(
    rt: &mut Runtime<State>,
    executor: &tokio::runtime::Runtime,
    handle: &anima_runtime::RuntimeHandle,
) -> String {
    let card = executor.block_on(async {
        let id = handle
            .cards()
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.name == "Mira")
            .unwrap()
            .id;
        let active = id.clone();
        handle
            .update::<CardsSettings>(move |cards| cards.active_card_id = active)
            .await
            .unwrap();
        handle
            .update::<SpeechSettings>(|speech| {
                speech.active_provider = "kokoro-local".into();
                speech.enabled = true;
                speech.output_volume = 1.;
            })
            .await
            .unwrap();
        handle
            .update_card(&id, None, waiting_card("Let me think."))
            .await
            .unwrap();
        id
    });
    rt.window_focus(true);
    rt.frame(0.);
    wait_for(rt, |tree| filler_choice(tree, "Let me think.", false));
    card
}

#[test]
fn chat_filler_keyboard_enter_twice_revokes_without_sending() {
    let (provider, _) = ControlledProvider::new(0);
    let (_dir, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    offer_filler(&mut rt, &executor, &handle);
    rt.click("composer");
    type_text(&mut rt, "Don't send this");
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods {
            shift: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("chat-filler"));
    for armed in [true, false] {
        rt.key(Key::Enter.into());
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some("chat-filler"));
        assert!(filler_choice(
            &rt.accessibility_json(),
            "Let me think.",
            armed
        ));
        assert_eq!(editor(&rt), "Don't send this");
    }
    assert!(provider.requests.lock().unwrap().is_empty());
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn chat_filler_held_send_cannot_follow_a_replaced_authorization() {
    let (provider, _) = ControlledProvider::new(0);
    let (_dir, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    let card = offer_filler(&mut rt, &executor, &handle);
    rt.click("composer");
    type_text(&mut rt, "Still a draft");
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "Let me think.", true));
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("send").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    executor
        .block_on(handle.update_card(&card, None, waiting_card("One moment.")))
        .unwrap();
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", false));
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("send"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "send").is_some());
    assert_eq!(editor(&rt), "Still a draft");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn chat_filler_held_review_cannot_grant_replacement_or_follow_focus_and_mute() {
    let (provider, _) = ControlledProvider::new(0);
    let (_dir, executor, mut rt, handle, session, other) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    let card = offer_filler(&mut rt, &executor, &handle);
    rt.click("composer");
    type_text(&mut rt, "Keep my draft");
    reveal_phone_action(&mut rt, "chat-filler");
    let (x, y) = rt.find("chat-filler").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    executor
        .block_on(handle.update_card(&card, None, waiting_card("One moment.")))
        .unwrap();
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", false));
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("chat-filler"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(filler_choice(
        &rt.accessibility_json(),
        "One moment.",
        false
    ));
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", true));
    rt.window_focus(false);
    rt.window_focus(true);
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", false));
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", true));
    rt.update(|s, _| {
        s.open_session(other.clone());
        s.open_session(session.clone());
    });
    wait_for(&mut rt, |tree| {
        filler_choice(tree, "One moment.", false)
            && field_value(tree, "composer") == "Keep my draft"
    });
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", true));
    rt.click("chat-mute");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-filler").is_none()
            && node(tree, "chat-mute").is_some_and(|mute| text_in(mute, "Unmute"))
            && !is_disabled(tree, "chat-mute")
    });
    rt.click("chat-mute");
    wait_for(&mut rt, |tree| filler_choice(tree, "One moment.", false));
    assert_eq!(editor(&rt), "Keep my draft");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn chat_filler_next_send_is_explicit_once_and_retry_preserves_the_new_draft() {
    let (provider, inputs) = ControlledProvider::new(3);
    let (_dir, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    offer_filler(&mut rt, &executor, &handle);
    for (index, draft) in ["Without a phrase", "With a phrase"]
        .into_iter()
        .enumerate()
    {
        rt.click("composer");
        type_text(&mut rt, draft);
        assert!(filler_choice(
            &rt.accessibility_json(),
            "Let me think.",
            false
        ));
        if index == 1 {
            rt.click("chat-filler");
            wait_for(&mut rt, |tree| filler_choice(tree, "Let me think.", true));
            rt.settle_all();
            rt.frame(0.);
            capture::save(&mut rt, "ANIMA_CH_CAPTURE_DIR", "chat-body", "ch1-desktop");
        }
        assert_eq!(editor(&rt), draft);
        rt.click("send");
        wait_for(&mut rt, |tree| {
            node(tree, "chat-thinking").is_some() && node(tree, "chat-filler").is_none()
        });
        inputs[index]
            .send(Err(LlmError::Provider("offline".into())))
            .unwrap();
        wait_for(&mut rt, |tree| {
            node(tree, "chat-retry-reply").is_some()
                && filler_choice(tree, "Let me think.", false)
                && field_value(tree, "composer").is_empty()
        });
    }
    rt.click("composer");
    type_text(&mut rt, "Still writing");
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "Let me think.", true));
    rt.click("chat-retry-reply");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-thinking").is_some() && provider.requests.lock().unwrap().len() == 3
    });
    rt.click("stop");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some() && filler_choice(tree, "Let me think.", false)
    });
    assert_eq!(editor(&rt), "Still writing");
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Without a phrase", "With a phrase"]
    );
}

#[test]
fn chat_filler_phone_revoke_keeps_the_editor_focused_above_the_keyboard() {
    let (provider, _) = ControlledProvider::new(0);
    let (_dir, executor, mut rt, handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, Some(provider));
    rt.set_viewport((320., 844.), 1.);
    rt.set_keyboard_inset(300.);
    let card = offer_filler(&mut rt, &executor, &handle);
    rt.click("composer");
    type_text(&mut rt, "Still writing");
    reveal_phone_action(&mut rt, "chat-filler");
    capture::save(&mut rt, "ANIMA_CH_CAPTURE_DIR", "chat-body", "ch1-phone");
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "Let me think.", true));
    rt.click("chat-filler");
    wait_for(&mut rt, |tree| filler_choice(tree, "Let me think.", false));
    let phrase = "I’m taking a moment to think about the details of your question.";
    rt.set_system_text_scale(2.);
    executor
        .block_on(handle.update_card(&card, None, waiting_card(phrase)))
        .unwrap();
    wait_for(&mut rt, |tree| filler_choice(tree, phrase, false));
    rt.update(|_, tx| tx.scroll_into_view("chat-filler-phrase"));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.);
    capture::save(
        &mut rt,
        "ANIMA_CH_CAPTURE_DIR",
        "chat-body",
        "ch1-phone-long",
    );
    let elements = rt.elements();
    let preview = phone_element(&elements, "chat-filler-phrase");
    assert!(!preview.text_cut && preview.visible[3] > 0.);
    assert!(
        preview
            .text
            .as_deref()
            .is_some_and(|text| text.contains(phrase))
    );
    assert!((preview.visible[2] - preview.rect[2]).abs() < 0.5);
    rt.update(|_, tx| tx.scroll_into_view("chat-filler-cost"));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let cost = phone_element(&elements, "chat-filler-cost");
    assert!(!cost.text_cut && cost.visible[3] > 0.);
    assert!((cost.visible[2] - cost.rect[2]).abs() < 0.5);
    reveal_phone_action(&mut rt, "chat-filler");
    capture::save(
        &mut rt,
        "ANIMA_CH_CAPTURE_DIR",
        "chat-body",
        "ch1-phone-scrolled",
    );
    let elements = rt.elements();
    let field = phone_element(&elements, "composer");
    assert!(field.focused && field.visible[2] >= 48. && field.visible[3] >= 48.);
    let send = phone_element(&elements, "send");
    assert!(send.visible[3] >= 48. && send.rect[1] + send.rect[3] <= 544.5);
    type_text(&mut rt, " here");
    assert_eq!(editor(&rt), "Still writing here");
}

#[test]
fn stopping_before_the_first_delta_creates_no_empty_assistant_and_keeps_composer_usable() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Please pause");
    rt.click("send");
    // Stop an admitted turn here, not a still-cancellable draft submission.
    wait_for(&mut rt, |tree| node(tree, "chat-thinking").is_some());
    rt.click("stop");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some() && node(tree, "send").is_some()
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| (row.role.as_str(), row.content.as_str()))
            .collect::<Vec<_>>(),
        [("user", "Please pause")]
    );
    rt.click("composer");
    type_text(&mut rt, "Next thought");
    assert_eq!(editor(&rt), "Next thought");
    drop(inputs);
}

#[test]
fn stopped_partial_survives_and_late_old_session_completion_cannot_finish_the_new_reply() {
    let (provider, inputs) = ControlledProvider::new(3);
    let (_directory, executor, mut rt, handle, first, second) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Start the first reply");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "stop").is_some());
    inputs[0].send(Ok(ChatChunk::text("Kept partial"))).unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "Kept partial"));
    rt.click("stop");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some() && node(tree, "send").is_some()
    });
    let history = executor.block_on(handle.history(&first)).unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Kept partial"]
    );

    rt.click("composer");
    type_text(&mut rt, "Continue A");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "stop").is_some());
    inputs[1]
        .send(Ok(ChatChunk::text("A still running")))
        .unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "A still running"));
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, composer_ready);
    rt.click("composer");
    type_text(&mut rt, "Start B");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "stop").is_some());
    inputs[2].send(Ok(ChatChunk::text("B partial"))).unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "B partial"));
    inputs[1].send(Ok(ChatChunk::text(" A end"))).unwrap();
    inputs[1].send(Ok(ChatChunk::finish("stop"))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        rt.frame(DT);
        let turn_done = executor
            .block_on(handle.turn(&first))
            .unwrap()
            .is_some_and(|turn| turn.outcome == Some(anima_runtime::chat::TurnOutcome::Complete));
        let tree = rt.accessibility_json();
        let stop_node = node(&tree, "stop").is_some();
        let b_partial = text_in(&tree, "B partial");
        if turn_done && stop_node && b_partial {
            break;
        }
        if Instant::now() >= deadline {
            panic!(
                "stalled: turn_done={turn_done} stop={stop_node} b_partial={b_partial} turn={:?} hist_a={:?}",
                executor
                    .block_on(handle.turn(&first))
                    .unwrap()
                    .map(|t| (t.outcome, t.text.clone())),
                executor
                    .block_on(handle.history(&first))
                    .unwrap()
                    .iter()
                    .map(|r| (r.role.as_str(), r.content.as_str()))
                    .collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!text_in(&rt.accessibility_json(), "A still running"));
    assert!(node(&rt.accessibility_json(), "send").is_none());
    rt.click("composer");
    type_text(&mut rt, "After B");
    inputs[2].send(Ok(ChatChunk::finish("stop"))).unwrap();
    drop(inputs);
    wait_for(&mut rt, |tree| {
        node(tree, "send").is_some() && !is_disabled(tree, "send") && text_in(tree, "B partial")
    });
    assert_eq!(editor(&rt), "After B");
    let a = executor.block_on(handle.history(&first)).unwrap();
    assert_eq!(
        a.iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Kept partial", "A still running A end"]
    );
    let b = executor.block_on(handle.history(&second)).unwrap();
    assert_eq!(
        b.iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["B partial"]
    );
}

#[test]
fn add_menu_is_modal_and_a_held_image_press_cannot_act_on_a_reopened_menu() {
    let (_directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "not sent");
    let (send_x, send_y) = rt.find("send").unwrap();
    rt.click("chat-add");
    wait_for(&mut rt, |tree| node(tree, "chat-add-menu").is_some());
    assert!(rt.file_dialog().is_none());
    rt.pointer_down(send_x, send_y);
    rt.pointer_up(send_x, send_y);
    wait_for(&mut rt, |tree| node(tree, "chat-add-menu").is_none());
    assert_eq!(editor(&rt), "not sent");
    assert!(rt.file_dialog().is_none());
    assert!(node(&rt.accessibility_json(), "stop").is_none());

    rt.update(|_, tx| tx.focus("chat-add", true));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-add-image", "focused"));
    let tree = rt.accessibility_json();
    for (key, name) in [("chat-add-image", "Images"), ("chat-suggest", "Suggest")] {
        let item = node(&tree, key).unwrap();
        assert_eq!(item.get("role").and_then(Value::as_str), Some("menu-item"));
        assert_eq!(item.get("name").and_then(Value::as_str), Some(name));
    }
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let [x, y, _, _] = rect("chat-add");
    let [mx, my, mw, mh] = rect("chat-add-menu");
    assert!(mw >= 200. && (mx - x).abs() <= 1.);
    assert!((my + mh + 8. - y).abs() <= 1.);
    let [_, images_y, _, images_h] = rect("chat-add-image");
    let [_, suggest_y, _, suggest_h] = rect("chat-suggest");
    assert!(images_h >= 48. && suggest_h >= 48. && images_y + images_h <= suggest_y);
    rt.key(Key::Down.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-suggest", "focused"));
    rt.key(Key::Escape.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-add", "focused"));
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-add-image", "focused"));
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("chat-add-image").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    rt.key(Key::Escape.into());
    wait_for(&mut rt, |tree| node(tree, "chat-add-menu").is_none());
    rt.update(|_, tx| tx.focus("chat-add", true));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-add-image", "focused"));
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("chat-add-image"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(rt.file_dialog().is_none());
    assert!(node(&rt.accessibility_json(), "chat-add-menu").is_some());
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog_handles(None).unwrap();
    rt.frame(DT);
    assert!(rt.file_dialog().is_none());
    assert_eq!(editor(&rt), "not sent");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_external_shortcut_change_makes_enter_suggest_once_without_sending_on_phone() {
    phone_enter_suggests_once(ChatSendMode::CtrlEnter);
    phone_enter_suggests_once(ChatSendMode::Enter);
}

fn phone_enter_suggests_once(send: ChatSendMode) {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_scene("phone", send, Some(provider.clone()));
    rt.set_viewport((320.0, 884.0), 1.0);
    rt.set_keyboard_inset(240.0);
    wait_for(&mut rt, composer_ready);
    assert!(node(&rt.accessibility_json(), "chat-send-key").is_none());
    rt.click("composer");
    type_text(&mut rt, "   ");
    executor
        .block_on(handle.update::<ChatSettings>(|settings| {
            settings.suggest_mode = ChatSuggestMode::Enter;
        }))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-add")
            .and_then(|button| button.get("description"))
            .and_then(Value::as_str)
            .is_some_and(|hint| hint.contains("Press Enter with a draft"))
    });
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert_eq!(editor(&rt), "   ");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert!(node(&rt.accessibility_json(), "chat-draft-error").is_none());
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    assert!(provider.requests.lock().unwrap().is_empty());

    type_text(&mut rt, "gentle advice");
    rt.key(Key::Enter.into());
    rt.repeat_key(Key::Enter.into());
    wait_for(&mut rt, |tree| node(tree, "chat-suggestions").is_some());
    assert_eq!(editor(&rt), "   gentle advice");
    inputs[0]
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"Ask","message":"Can we talk?"}]}"#,
        )))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    assert_eq!(editor(&rt), "   gentle advice");
    rt.click("chat-suggestion-dismiss");
    assert_eq!(editor(&rt), "   gentle advice");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].messages[0].content.contains("gentle advice"));
    drop(requests);
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn disabled_suggestion_shortcut_keeps_blank_button_and_ime_confirmation_independent_of_send() {
    let (provider, inputs) = ControlledProvider::new(2);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    assert_eq!(editor(&rt), "");
    choose_add(&mut rt, "chat-suggest");
    inputs[0]
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"Ask","message":"Can we talk?"}]}"#,
        )))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].messages[0]
            .content
            .contains("wants suggestions that feel like")
    );
    drop(requests);
    assert_eq!(editor(&rt), "");
    rt.click("chat-suggestion-dismiss");
    rt.click("composer");
    type_text(&mut rt, "draft ");
    rt.ime(rune::Ime::Preedit("かな".into(), Some((6, 6)), Vec::new()));
    rt.frame(DT);
    // A mouse press outside the field commits the preedit before button dispatch.
    rt.click("chat-add");
    rt.frame(DT);
    assert!(rt.focused_preedit().is_none());
    assert_eq!(editor(&rt), "draft かな");
    assert!(has_state(&rt.accessibility_json(), "composer", "focused"));
    assert!(node(&rt.accessibility_json(), "chat-add-menu").is_none());
    assert!(rt.file_dialog().is_none());
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 1);

    // Touch defers focus, so tapping Add must leave conversion to the IME.
    replace_draft(&mut rt, "draft ");
    rt.ime(rune::Ime::Preedit("かな".into(), Some((6, 6)), Vec::new()));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert_eq!(rt.focused_preedit(), Some(("かな", Some((6, 6)))));
    let (x, y) = rt.find("chat-add").unwrap();
    rt.touch(1, rune::TouchPhase::Started, x, y, 1.0);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 1.05);
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "chat-add-menu").is_none());
    assert!(rt.file_dialog().is_none());
    assert!(has_state(&rt.accessibility_json(), "composer", "focused"));
    assert_eq!(rt.focused_preedit(), Some(("かな", Some((6, 6)))));
    rt.ime(rune::Ime::Commit("漢字".into()));
    rt.frame(DT);
    rt.click("chat-add");
    wait_for(&mut rt, |tree| node(tree, "chat-add-menu").is_some());
    rt.key(Key::Escape.into());
    wait_for(&mut rt, |tree| has_state(tree, "composer", "focused"));
    rt.repeat_key(Key::Enter.into());
    rt.frame(DT);
    assert_eq!(editor(&rt), "draft 漢字");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 1);

    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| node(tree, "chat-thinking").is_some());
    rt.repeat_key(Key::Enter.into());
    inputs[1].send(Ok(ChatChunk::text("Welcome"))).unwrap();
    inputs[1].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Welcome") && node(tree, "send").is_some()
    });
    let rows = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["draft 漢字", "Welcome"]
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[test]
fn suggestion_loading_preserves_guidance_and_typed_over_draft() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "first guidance");
    choose_add(&mut rt, "chat-suggest");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-suggestion-loading").is_some()
    });
    assert_eq!(editor(&rt), "first guidance");
    replace_draft(&mut rt, "typed while waiting");
    inputs[0]
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"A","message":"one"}]}"#,
        )))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    assert_eq!(editor(&rt), "typed while waiting");
    assert!(node(&rt.accessibility_json(), "chat-suggestion-loading").is_none());
    rt.click("chat-suggestion-dismiss");
    assert_eq!(editor(&rt), "typed while waiting");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].messages[0].content.contains("first guidance"));
    drop(requests);
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn suggestion_completion_preserves_typed_over_draft_and_choice_never_sends_automatically() {
    let (provider, mut inputs) = ControlledProvider::new(2);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "gentle guidance");
    choose_add(&mut rt, "chat-suggest");
    wait_for(&mut rt, |tree| node(tree, "chat-suggestions").is_some());
    assert_eq!(editor(&rt), "gentle guidance");
    replace_draft(&mut rt, "my own draft");
    let input = inputs.remove(0);
    input
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"Ask about lunch","message":"Where should we eat today?"}]}"#,
        )))
        .unwrap();
    input.send(Ok(ChatChunk::finish("stop"))).unwrap();
    drop(input);
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    assert_eq!(editor(&rt), "my own draft");
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let choice = phone_element(&elements, "chat-suggestion-0");
    for value in ["Ask about lunch", "Where should we eat today?"] {
        assert!(
            elements.iter().any(|el| {
                !el.exiting
                    && el.path.starts_with(&choice.path)
                    && el.text.as_deref() == Some(value)
                    && !el.text_cut
                    && el.visible[3] > 0.
            }),
            "missing visible preview: {value}"
        );
    }
    rt.click("chat-suggestion-0");
    assert_eq!(editor(&rt), "Where should we eat today?");
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_some());
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    rt.click("chat-suggestion-dismiss");
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    assert_eq!(editor(&rt), "Where should we eat today?");

    replace_draft(&mut rt, "hint");
    choose_add(&mut rt, "chat-suggest");
    inputs[0].send(Ok(ChatChunk::text(
        r#"{"options":[{"title":"Playful","message":"tell me more"},{"title":"Bold","message":"let us go"}]}"#,
    ))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-1").is_some());
    assert_eq!(editor(&rt), "hint");
    rt.click("chat-suggestion-1");
    assert_eq!(editor(&rt), "let us go");
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_some());
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[test]
fn suggestion_retry_reuses_guidance_without_erasing_a_replacement_draft() {
    let (provider, inputs) = ControlledProvider::new(2);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "warm guidance");
    choose_add(&mut rt, "chat-suggest");
    inputs[0]
        .send(Err(LlmError::Provider("private diagnostic".into())))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-suggestion-retry").is_some()
    });
    assert_eq!(editor(&rt), "warm guidance");
    assert!(!text_in(&rt.accessibility_json(), "private diagnostic"));
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    assert!(node(&rt.accessibility_json(), "chat-suggestion-dismiss").is_some());
    replace_draft(&mut rt, "my own draft");
    rt.click("chat-suggestion-retry");
    inputs[1]
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"Talk","message":"How are you?"}]}"#,
        )))
        .unwrap();
    inputs[1].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    assert_eq!(editor(&rt), "my own draft");
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == "my own draft"
    });
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].messages[0]
            .content
            .contains("The user wants suggestions that feel like: \"warm guidance\"")
    );
    assert!(!requests[1].messages[0].content.contains("my own draft"));
    drop(requests);
    rt.click("chat-suggestion-dismiss");
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    assert_eq!(editor(&rt), "my own draft");
}

fn suggestion_speakers(
    executor: &tokio::runtime::Runtime,
    handle: &anima_runtime::RuntimeHandle,
) -> (String, String) {
    executor.block_on(async {
        let mira = handle
            .cards()
            .await
            .unwrap()
            .into_iter()
            .find(|card| card.name == "Mira")
            .unwrap();
        let june = handle
            .create_card("June", r#"{"name":"June"}"#.into())
            .await
            .unwrap();
        (mira.id, june.id)
    })
}

fn finish_suggestion(input: &StreamInput, message: &str) {
    let response = serde_json::json!({"options": [{"title": "Ask", "message": message}]});
    input
        .send(Ok(ChatChunk::text(response.to_string())))
        .unwrap();
    input.send(Ok(ChatChunk::finish("stop"))).unwrap();
}

fn selectable_suggestion(tree: &Value, message: &str) -> bool {
    node(tree, "chat-suggestion-0")
        .and_then(|choice| choice.get("description"))
        .and_then(Value::as_str)
        == Some(message)
        && !is_disabled(tree, "chat-suggestion-0")
}

fn speaking_in(tree: &Value, session: &str, name: &str) -> bool {
    composer_ready(tree)
        && node(tree, &format!("chat-history-{session}"))
            .and_then(|history| node(history, "chat-empty"))
            .is_some_and(|empty| text_in(empty, name))
}

fn use_on_stage(rt: &mut Runtime<State>, id: &str, name: &str) {
    fn activate(rt: &mut Runtime<State>, key: String) {
        rt.update(move |_, tx| {
            tx.instant();
            tx.scroll_into_view(key.clone());
            tx.focus(key, true);
        });
        rt.frame(0.);
        rt.key(Key::Enter.into());
    }
    let open = format!("card-{id}");
    rt.update(|s, _| s.navigate(Screen::Cards));
    wait_for(rt, |tree| node(tree, &open).is_some());
    activate(rt, open);
    wait_for(rt, |tree| {
        node(tree, "card-detail").is_some_and(|detail| detail["name"].as_str() == Some(name))
            && node(tree, "library-working").is_none()
    });
    activate(rt, "card-activate".into());
    wait_for(rt, |tree| {
        node(tree, "library-status").is_some_and(|status| text_in(status, name))
            && node(tree, "library-working").is_none()
    });
    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
}

#[test]
fn suggestion_speaker_switch_retires_late_choices_and_retry() {
    let (provider, inputs) = ControlledProvider::new(4);
    let (_dir, executor, mut rt, handle, scoped, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    let (mira, june) = suggestion_speakers(&executor, &handle);
    wait_for(&mut rt, |tree| speaking_in(tree, &scoped, "Mira"));
    rt.click("composer");
    type_text(&mut rt, "Coffee plans");
    choose_add(&mut rt, "chat-suggest");
    finish_suggestion(&inputs[0], "Coffee tomorrow?");
    wait_for(&mut rt, |tree| {
        selectable_suggestion(tree, "Coffee tomorrow?")
    });

    // Changing the stage does not replace a speaker bound to the conversation.
    use_on_stage(&mut rt, &june, "June");
    wait_for(&mut rt, |tree| {
        speaking_in(tree, &scoped, "Mira") && selectable_suggestion(tree, "Coffee tomorrow?")
    });
    assert_eq!(editor(&rt), "Coffee plans");
    rt.click("chat-suggestion-0");
    assert_eq!(editor(&rt), "Coffee tomorrow?");

    let session = executor
        .block_on(handle.create_session("Unscoped"))
        .unwrap()
        .id;
    rt.update(|s, _| {
        s.refresh();
        s.open_session(session.clone());
    });
    wait_for(&mut rt, |tree| speaking_in(tree, &session, "June"));
    rt.click("composer");
    type_text(&mut rt, "Old guidance");
    choose_add(&mut rt, "chat-suggest");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-suggestion-loading").is_some()
            && provider.requests.lock().unwrap().len() == 2
    });
    use_on_stage(&mut rt, &mira, "Mira");
    wait_for(&mut rt, |tree| speaking_in(tree, &session, "Mira"));
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    assert_eq!(editor(&rt), "Old guidance");
    replace_draft(&mut rt, "My new draft");
    finish_suggestion(&inputs[1], "Late answer for June?");
    wait_for(&mut rt, |_| inputs[1].is_closed());

    // Cross a later profile receipt after the terminal chunk was consumed,
    // without starting another request that could mask a stale completion.
    let lena = executor
        .block_on(handle.create_card("Lena", r#"{"name":"Lena"}"#.into()))
        .unwrap();
    let row = format!("chat-character-{}", lena.id);
    wait_for(&mut rt, |tree| {
        assert!(node(tree, "chat-suggestions").is_none());
        assert_eq!(field_value(tree, "composer"), "My new draft");
        node(tree, &row).is_some()
    });
    choose_add(&mut rt, "chat-suggest");
    inputs[2]
        .send(Err(LlmError::Provider("offline".into())))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-suggestion-retry").is_some()
    });
    replace_draft(&mut rt, "Lunch plans");
    use_on_stage(&mut rt, &lena.id, "Lena");
    wait_for(&mut rt, |tree| speaking_in(tree, &session, "Lena"));
    assert!(node(&rt.accessibility_json(), "chat-suggestions").is_none());
    assert_eq!(editor(&rt), "Lunch plans");
    choose_add(&mut rt, "chat-suggest");
    finish_suggestion(&inputs[3], "Lunch tomorrow?");
    wait_for(&mut rt, |tree| {
        selectable_suggestion(tree, "Lunch tomorrow?")
    });
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == "Lunch plans"
    });
    rt.settle_all();
    rt.frame(0.);
    capture::save(&mut rt, "ANIMA_CL_CAPTURE_DIR", "chat-body", "cl1-desktop");
    assert_eq!(editor(&rt), "Lunch plans");
    for id in [&scoped, &session] {
        assert!(executor.block_on(handle.history(id)).unwrap().is_empty());
    }
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for (request, actor) in requests.iter().zip(["Mira", "June", "Mira", "Lena"]) {
        assert!(
            request.messages[0]
                .content
                .contains(&format!("chatting with {actor}."))
        );
    }
    assert!(requests[3].messages[0].content.contains("Lunch plans"));
    assert!(!requests[3].messages[0].content.contains("My new draft"));
}

#[test]
fn suggestion_held_choice_cannot_apply_a_replacement_speaker() {
    let (provider, inputs) = ControlledProvider::new(2);
    let (_dir, executor, mut rt, handle, _, _) =
        fixture_scene("phone", ChatSendMode::CtrlEnter, Some(provider.clone()));
    rt.set_viewport((390., 844.), 1.);
    rt.set_keyboard_inset(240.);
    let (mira, june) = suggestion_speakers(&executor, &handle);
    let session = executor.block_on(async {
        handle
            .update::<ChatSettings>(|settings| settings.suggest_mode = ChatSuggestMode::Enter)
            .await
            .unwrap();
        handle
            .update::<CardsSettings>(move |cards| cards.active_card_id = mira)
            .await
            .unwrap();
        handle.create_session("Unscoped").await.unwrap().id
    });
    rt.update(|s, _| {
        s.refresh();
        s.open_session(session.clone());
    });
    wait_for(&mut rt, |tree| {
        speaking_in(tree, &session, "Mira")
            && node(tree, "chat-add")
                .and_then(|add| add.get("description"))
                .and_then(Value::as_str)
                .is_some_and(|hint| hint.contains("Press Enter with a draft"))
    });
    rt.click("composer");
    type_text(&mut rt, "My own draft");
    rt.key(Key::Enter.into());
    finish_suggestion(&inputs[0], "Morning, Mira?");
    wait_for(&mut rt, |tree| {
        selectable_suggestion(tree, "Morning, Mira?")
    });
    reveal_phone_action(&mut rt, "chat-suggestion-0");
    let (x, y) = rt.find("chat-suggestion-0").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    executor
        .block_on(handle.update::<CardsSettings>(move |cards| cards.active_card_id = june))
        .unwrap();
    wait_for(&mut rt, |tree| speaking_in(tree, &session, "June"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "chat-suggestions").is_none());
    assert!(has_state(&tree, "composer", "focused"));
    // Request a new preview without issuing a second pointer gesture.
    rt.key(Key::Enter.into());
    finish_suggestion(&inputs[1], "Morning, June?");
    wait_for(&mut rt, |tree| {
        selectable_suggestion(tree, "Morning, June?")
    });
    reveal_phone_action(&mut rt, "chat-suggestion-0");
    assert_eq!(rt.find("chat-suggestion-0"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert_eq!(editor(&rt), "My own draft");
    assert!(selectable_suggestion(
        &rt.accessibility_json(),
        "Morning, June?"
    ));
    rt.settle_all();
    rt.frame(0.);
    capture::save(&mut rt, "ANIMA_CL_CAPTURE_DIR", "chat-body", "cl1-phone");
    rt.click("chat-suggestion-0");
    assert_eq!(editor(&rt), "Morning, June?");
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == "Morning, June?"
    });
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].messages[0]
            .content
            .contains("chatting with Mira.")
    );
    assert!(
        requests[1].messages[0]
            .content
            .contains("chatting with June.")
    );
}

#[test]
fn enter_while_streaming_stops_the_reply_without_sending_the_next_draft() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Start");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("Keep this"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Keep this") && field_value(tree, "composer").is_empty()
    });
    rt.click("composer");
    type_text(&mut rt, "Next draft");
    rt.key(KeyEvent::from(Key::Enter));
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some() && node(tree, "send").is_some()
    });
    assert_eq!(editor(&rt), "Next draft");
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Start", "Keep this"]
    );
    assert_eq!(history[1].metadata["turnOutcome"], "cancelled");
}

#[test]
fn copying_source_keeps_user_markers_and_omits_assistant_markers_and_rendered_fence_repairs() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    let question = "Explain <|ACT:emotion=joy|>";
    rt.click("composer");
    type_text(&mut rt, question);
    rt.click("send");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-thinking").is_some() && text_in(tree, "emotion=joy")
    });
    let first = executor
        .block_on(handle.history(&session))
        .unwrap()
        .remove(0);
    rt.click(&format!("chat-copy-{}", first.id));
    assert_eq!(rt.take_copy_request().as_deref(), Some(question));
    let raw = "Hello<|ACT:emotion=calm|>\n```txt\n**after**";
    inputs[0].send(Ok(ChatChunk::text(raw))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "send").is_some() && text_in(tree, "after")
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(history[1].content, raw);
    let tree = rt.accessibility_json();
    let answer = node(&tree, &format!("message-{}", history[1].id)).unwrap();
    assert!(!text_in(answer, "emotion=calm"));
    assert!(
        !text_in(answer, "**after**"),
        "trailing prose is Markdown, not swallowed by the fence"
    );
    rt.click(&format!("chat-copy-{}", history[1].id));
    assert_eq!(
        rt.take_copy_request().as_deref(),
        Some("Hello\n```txt\n**after**")
    );
    rt.click(&format!("reply-{}", history[1].id));
    assert_eq!(editor(&rt), "> Hello\n> ```txt\n> **after**\n\n");
}

// Hold one real profile write so admission and selection can be ordered without
// racing a provider, sleeping, or changing the UI's production task runner.
fn park_writer(
    executor: &tokio::runtime::Runtime,
    handle: &anima_runtime::RuntimeHandle,
) -> std::sync::mpsc::Sender<()> {
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let writer = handle.clone();
    executor.spawn(async move {
        writer
            .update::<ChatSettings>(move |_| {
                entered.send(()).unwrap();
                let _ = resume.recv_timeout(Duration::from_secs(8));
            })
            .await
            .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    release
}

#[test]
fn pending_send_disables_add_and_cannot_request_suggestions() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "seed");
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == "seed"
    });
    let release = park_writer(&executor, &handle);
    rt.click("send");
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "stop").is_some());
    assert!(is_disabled(&tree, "chat-add"));
    rt.click("chat-add");
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "chat-add-menu").is_none());
    assert!(node(&tree, "chat-suggestions").is_none());
    assert_eq!(editor(&rt), "seed");
    assert!(provider.requests.lock().unwrap().is_empty());
    release.send(()).unwrap();
    inputs[0].send(Ok(ChatChunk::text("Received"))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Received") && !is_disabled(tree, "chat-add")
    });
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    let rows = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["seed", "Received"]
    );
}

#[test]
fn stopping_before_admission_preserves_the_exact_draft_and_immediate_resend() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    let draft = "  keep my draft  ";
    rt.click("composer");
    type_text(&mut rt, draft);
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == draft
    });
    let release = park_writer(&executor, &handle);
    rt.click("send");
    rt.click("stop");
    assert_eq!(editor(&rt), draft);
    release.send(()).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some()
            && node(tree, "send").is_some()
            && !is_disabled(tree, "send")
            && node(tree, "stop").is_none()
    });
    assert_eq!(editor(&rt), draft);
    assert!(provider.requests.lock().unwrap().is_empty());
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    rt.click("send");
    inputs[0]
        .send(Ok(ChatChunk::text("Retry accepted")))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Retry accepted") && node(tree, "send").is_some()
    });
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    assert_eq!(
        executor.block_on(handle.history(&session)).unwrap()[0].content,
        draft
    );
    assert!(editor(&rt).is_empty());
}

#[test]
fn stopped_stream_cannot_replace_the_following_reply() {
    let (provider, inputs) = ControlledProvider::new(2);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    rt.click("composer");
    type_text(&mut rt, "first");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("Kept partial"))).unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "Kept partial"));
    rt.click("stop");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stopped").is_some() && node(tree, "send").is_some()
    });
    rt.click("composer");
    type_text(&mut rt, "second");
    rt.click("send");
    inputs[1].send(Ok(ChatChunk::text("from B"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "from B") && node(tree, "stop").is_some()
    });
    // Cancellation retires the first transport. Neither a late delta nor its
    // terminal may enter the second reply, even after an explicit reload.
    executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), inputs[0].closed())
            .await
            .unwrap();
    });
    assert!(inputs[0].send(Ok(ChatChunk::text("late A"))).is_err());
    rt.update(|s, _| s.refresh());
    inputs[1].send(Ok(ChatChunk::text(" continued"))).unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "from B continued"));
    let tree = rt.accessibility_json();
    assert!(!text_in(&tree, "late A"));
    assert!(node(&tree, "stop").is_some() && node(&tree, "send").is_none());
    inputs[1].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "from B continued") && node(tree, "send").is_some()
    });
    assert!(inputs[0].send(Ok(ChatChunk::finish("stop"))).is_err());
    assert!(node(&rt.accessibility_json(), "stop").is_none());
    assert_eq!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Kept partial", "from B continued"]
    );
}

#[test]
fn dismiss_and_stopping_fit_the_narrow_composer_above_the_keyboard() {
    let (provider, _inputs) = ControlledProvider::new(2);
    let (_directory, executor, mut rt, handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, Some(provider));
    rt.set_viewport((320.0, 884.0), 1.0);
    rt.set_keyboard_inset(240.0);
    rt.frame(DT);
    let assert_action = |ui: &mut Runtime<State>, key: &str, label: &str| {
        ui.settle_all();
        ui.frame(0.0);
        let elements = ui.elements();
        let find = |key: &str| {
            elements
                .iter()
                .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
        };
        let container = find(if key == "stop" {
            "chat-composer"
        } else {
            "chat-suggestions"
        });
        let [left, top, width, height] = container.rect;
        let [pl, pt, pr, pb] = container.inset;
        let [ex, ey, ew, eh] = find("composer").rect;
        let action = find(key);
        assert!(
            elements.iter().any(|el| {
                !el.exiting
                    && el.path.starts_with(&action.path)
                    && el.text.as_deref() == Some(label)
            }),
            "expected {label}"
        );
        let [x, y, w, h] = action.rect;
        assert!(
            action.visible[2] >= 48.0 && action.visible[3] >= 48.0,
            "{label} lost its touch target"
        );
        assert!(x >= left + pl - 0.5 && x + w <= left + width - pr + 0.5);
        assert!(y >= top + pt - 0.5 && y + h <= top + height - pb + 0.5);
        assert!(
            x >= ex + ew || y >= ey + eh || x + w <= ex || y + h <= ey,
            "{label} overlaps editor"
        );
        assert!(y + h <= 884.0 - 240.0 + 0.5, "{label} beneath the keyboard");
    };
    rt.click("composer");
    type_text(&mut rt, "Keep the original question");
    choose_add(&mut rt, "chat-suggest");
    wait_for(&mut rt, |tree| node(tree, "chat-suggestions").is_some());
    assert_action(&mut rt, "chat-suggestion-dismiss", "Dismiss suggestions");
    rt.click("chat-suggestion-dismiss");
    assert_eq!(editor(&rt), "Keep the original question");

    // Keep admission pending so both Stop labels can be measured without a race.
    let release = park_writer(&executor, &handle);
    rt.click("send");
    rt.frame(DT);
    assert_action(&mut rt, "stop", "Stop");
    rt.click("stop");
    rt.frame(DT);
    assert_action(&mut rt, "stop", "Stopping…");
    release.send(()).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-stopped").is_some());
}

#[test]
fn choosing_a_new_character_blocks_submission_until_its_own_session_is_bound() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, original, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    let target = executor
        .block_on(handle.create_card(
            "June",
            r#"{"name":"June","description":"June-specific persona"}"#.into(),
        ))
        .unwrap();
    let character = format!("chat-character-{}", target.id);
    wait_for(&mut rt, |tree| node(tree, &character).is_some());
    rt.click("composer");
    type_text(&mut rt, "Private draft for Mira");
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&original)).unwrap() == "Private draft for Mira"
    });
    let release = park_writer(&executor, &handle);
    rt.click(&character);
    rt.frame(DT);
    assert!(is_disabled(&rt.accessibility_json(), "send"));
    assert!(is_disabled(&rt.accessibility_json(), "chat-add"));
    rt.click("send");
    rt.click("composer");
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(editor(&rt), "Private draft for Mira");
    assert!(node(&rt.accessibility_json(), "stop").is_none());
    release.send(()).unwrap();
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && field_value(tree, "composer").is_empty()
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"] == target.id)
    });
    rt.click("composer");
    type_text(&mut rt, "June's question");
    rt.click("send");
    inputs[0]
        .send(Ok(ChatChunk::text("June's answer")))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "June's answer") && node(tree, "send").is_some()
    });
    assert!(
        executor
            .block_on(handle.history(&original))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        executor.block_on(handle.draft(&original)).unwrap(),
        "Private draft for Mira"
    );
    let selected = executor.block_on(handle.active_session()).unwrap().unwrap();
    assert_eq!(selected.metadata["characterId"], target.id);
    let rows = executor.block_on(handle.history(&selected.id)).unwrap();
    assert_eq!(rows[0].content, "June's question");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .system
            .as_deref()
            .unwrap()
            .contains("June-specific persona")
    );
}

#[test]
fn a_failed_character_switch_keeps_the_original_recipient_and_draft() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (directory, executor, mut rt, handle, original, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    let target = executor
        .block_on(handle.create_card("June", r#"{"name":"June"}"#.into()))
        .unwrap();
    let character = format!("chat-character-{}", target.id);
    wait_for(&mut rt, |tree| node(tree, &character).is_some());
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|connection| {
        connection.execute_batch("create trigger reject_june before insert on sessions when new.title = 'June' begin select raise(abort, 'private creation failure'); end;")?;
        Ok(())
    }).unwrap();
    rt.click("composer");
    type_text(&mut rt, "Mira's question");
    rt.click(&character);
    wait_for(&mut rt, |tree| {
        node(tree, "app-notice").is_some() && composer_ready(tree)
    });
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "First conversation"));
    assert!(!text_in(&tree, "private creation failure"));
    assert_eq!(editor(&rt), "Mira's question");
    assert!(provider.requests.lock().unwrap().is_empty());
    rt.click("dismiss-notice");
    rt.click("send");
    inputs[0]
        .send(Ok(ChatChunk::text("Mira's answer")))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Mira's answer") && node(tree, "send").is_some()
    });
    let history = executor.block_on(handle.history(&original)).unwrap();
    assert_eq!(history[0].content, "Mira's question");
    let tree = rt.accessibility_json();
    let bubble = node(&tree, &format!("message-{}", history[1].id)).unwrap();
    assert!(text_in(bubble, "Mira"));
    assert!(
        provider.requests.lock().unwrap()[0]
            .system
            .as_deref()
            .unwrap()
            .contains("A thoughtful companion")
    );
}

#[test]
fn opening_an_unscoped_session_uses_the_stage_speaker_not_the_previous_conversation() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, _, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    let (id, stage) = executor.block_on(async {
        let card = handle
            .create_card(
                "June",
                r#"{"name":"June","description":"June's own character"}"#.into(),
            )
            .await
            .unwrap();
        let selected = card.id.clone();
        handle
            .update::<CardsSettings>(move |settings| settings.active_card_id = selected)
            .await
            .unwrap();
        (handle.create_session("Unscoped").await.unwrap().id, card.id)
    });
    rt.update(|state, _| state.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, &format!("chat-character-{stage}")).is_some()
    });
    rt.update(|state, _| state.open_session(id.clone()));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && text_in(tree, "Unscoped")
    });
    rt.click("composer");
    type_text(&mut rt, "Who is here?");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("Over here"))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Over here") && node(tree, "send").is_some()
    });
    let rows = executor.block_on(handle.history(&id)).unwrap();
    let tree = rt.accessibility_json();
    let bubble = node(&tree, &format!("message-{}", rows[1].id)).unwrap();
    assert!(text_in(bubble, "June"));
    assert!(!text_in(bubble, "Mira"));
    assert!(
        provider.requests.lock().unwrap()[0]
            .system
            .as_deref()
            .unwrap()
            .contains("June's own character")
    );
}

#[test]
fn closing_during_admission_clears_only_the_sent_draft_even_when_parked() {
    for parked in [false, true] {
        let (directory, executor, mut rt, handle, first, second) = fixture(ChatSendMode::Enter);
        rt.click("composer");
        type_text(&mut rt, "Sent once");
        wait_for(&mut rt, |_| {
            executor.block_on(handle.draft(&first)).unwrap() == "Sent once"
        });
        executor.block_on(handle.flush_drafts()).unwrap();
        let release = park_writer(&executor, &handle);
        rt.click("send");
        if parked {
            rt.click("composer");
            rt.key(KeyEvent {
                key: Key::Command('a'),
                mods: Mods {
                    ctrl: true,
                    cmd: true,
                    ..Default::default()
                },
            });
            type_text(&mut rt, "Next message");
            rt.update(|state, _| state.open_session(second.clone()));
        }
        rt.request_quit(rune::QuitReason::User);
        rt.frame(DT);
        assert!(
            rt.state.runtime_handle().is_some(),
            "admission must drain before closing"
        );
        release.send(()).unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let reopened = loop {
            rt.frame(DT);
            if let Ok(profile) = Companion::open(paths.clone()) {
                break profile;
            }
            assert!(
                Instant::now() < deadline,
                "close did not release the profile"
            );
            std::thread::yield_now();
        };
        let handle = reopened.handle();
        let history = executor.block_on(handle.history(&first)).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content, "Sent once");
        assert_eq!(
            executor.block_on(handle.draft(&first)).unwrap(),
            if parked { "Next message" } else { "" }
        );
        assert!(executor.block_on(handle.draft(&second)).unwrap().is_empty());
        executor.block_on(reopened.shutdown()).unwrap();
    }
}

const DELETE_REVIEW: &str = "chat-delete-review";
const DELETE_CONFIRM: &str = "chat-delete-confirm";
const DELETE_CANCEL: &str = "chat-delete-cancel";
// An imported ID can be the same word as a confirmation action.
const DELETE_TARGET: &str = "chat-delete-open-confirm";

async fn import_chat_rows(
    handle: &anima_runtime::RuntimeHandle,
    session: &str,
    rows: &[(&str, &str)],
) {
    let mut row = handle.session(session).await.unwrap().unwrap();
    row.updated_at += 1;
    let mut source = serde_json::json!({"type":"session", "session":row}).to_string();
    for (index, (id, content)) in rows.iter().enumerate() {
        source.push('\n');
        source.push_str(
            &serde_json::json!({"type":"message", "message":{
                "id":id, "session_id":session, "role":"user", "content":content,
                "created_at":index + 1, "metadata":{}
            }})
            .to_string(),
        );
    }
    handle.import_session(source.into_bytes()).await.unwrap();
}

fn reveal_delete_review(rt: &mut Runtime<State>) {
    wait_for(rt, |tree| {
        node(tree, DELETE_CONFIRM).is_some() && !is_disabled(tree, DELETE_CONFIRM)
    });
    reveal_phone_action(rt, DELETE_REVIEW);
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "Delete this message?"));
    let elements = rt.elements();
    for key in [DELETE_CANCEL, DELETE_CONFIRM] {
        let button = phone_element(&elements, key);
        assert!(
            !button.text_cut && button.visible[2] >= 48. && button.visible[3] >= 48.,
            "{key}"
        );
        assert!(rt.find(key).is_some());
    }
}

fn open_delete_review(rt: &mut Runtime<State>, key: &'static str) {
    reveal_phone_action(rt, key);
    assert_eq!(
        node(&rt.accessibility_json(), key).unwrap()["name"].as_str(),
        Some("Delete message")
    );
    rt.click(key);
    reveal_delete_review(rt);
}

#[test]
fn message_delete_keeps_duplicate_reply_draft_and_attachment_until_its_own_confirm() {
    let (_root, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    executor.block_on(import_chat_rows(
        &handle,
        &session,
        &[("kept", "Again"), ("confirm", "Again")],
    ));
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && node(tree, "reply-kept").is_some()
            && node(tree, DELETE_TARGET).is_some()
    });
    let history = || executor.block_on(handle.history(&session)).unwrap();
    let original = history();
    assert_eq!(original[0].id, "kept");
    assert_eq!(original[1].id, "confirm");
    rt.click("composer");
    type_text(&mut rt, "My draft\n");
    reveal_phone_action(&mut rt, "reply-kept");
    rt.click("reply-kept");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("draft.png", tiny_png(BLUE))],
    );
    let draft = editor(&rt);
    assert!(draft.contains("> Again\n\n") && draft.contains("My draft"));
    let assert_draft = |rt: &mut Runtime<State>, replying| {
        assert_eq!(editor(rt), draft);
        assert_eq!(
            node(&rt.accessibility_json(), "chat-reply-preview").is_some(),
            replying
        );
        assert_preview(rt, 0, "draft.png", BLUE);
    };
    for dismiss in [None, Some(Key::Escape), Some(Key::BrowserBack)] {
        open_delete_review(&mut rt, DELETE_TARGET);
        if let Some(key) = dismiss {
            rt.key(key.into());
        } else {
            capture::save(
                &mut rt,
                "ANIMA_CP_CAPTURE_DIR",
                DELETE_REVIEW,
                "cp1-desktop",
            );
            rt.click(DELETE_CANCEL);
        }
        wait_for(&mut rt, |tree| {
            node(tree, DELETE_CONFIRM).is_none()
                && node(tree, DELETE_TARGET).is_some()
                && composer_ready(tree)
        });
        assert_eq!(history(), original);
        assert_draft(&mut rt, true);
    }

    open_delete_review(&mut rt, DELETE_TARGET);
    rt.click(DELETE_CONFIRM);
    wait_for(&mut rt, |tree| {
        node(tree, "message-confirm").is_none()
            && node(tree, "message-kept").is_some()
            && node(tree, DELETE_CONFIRM).is_none()
            && composer_ready(tree)
    });
    assert_eq!(history(), original[..1]);
    assert_draft(&mut rt, true);
    open_delete_review(&mut rt, "chat-delete-open-kept");
    rt.click(DELETE_CONFIRM);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some() && composer_ready(tree)
    });
    assert!(history().is_empty());
    assert_draft(&mut rt, false);
}

#[test]
fn message_delete_blocks_new_chat_and_recovers_from_a_failed_write() {
    let (root, executor, mut rt, handle, session, _) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    executor.block_on(import_chat_rows(
        &handle,
        &session,
        &[("confirm", "Quote me")],
    ));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, "reply-confirm").is_some()
    });
    rt.click("composer");
    type_text(&mut rt, "Still writing");
    reveal_phone_action(&mut rt, "reply-confirm");
    rt.click("reply-confirm");
    rt.frame(DT);
    let draft = editor(&rt);
    assert!(draft.contains("Still writing") && draft.contains("> Quote me"));
    let original = executor.block_on(handle.history(&session)).unwrap();
    let db = chat_db(&root);
    db.execute_batch(
        "CREATE TRIGGER deny_delete BEFORE DELETE ON messages WHEN OLD.id = 'confirm'
         BEGIN SELECT RAISE(ABORT, 'private deletion failure'); END;",
    )
    .unwrap();
    open_delete_review(&mut rt, DELETE_TARGET);
    let new_ready =
        |tree: &Value| node(tree, "chat-new").is_some() && !is_disabled(tree, "chat-new");
    assert!(new_ready(&rt.accessibility_json()));
    let before = executor.block_on(handle.sessions()).unwrap();
    let release = park_writer(&executor, &handle);
    rt.click(DELETE_CONFIRM);
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(is_disabled(&tree, "chat-new"));
    assert!(is_disabled(&tree, DELETE_TARGET));
    rt.click("chat-new");
    rt.frame(DT);
    release.send(()).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-delete-error").is_some());
    let tree = rt.accessibility_json();
    assert!(new_ready(&tree));
    let alert = node(&tree, "chat-delete-error").unwrap();
    assert!(text_in(alert, "delete") && !text_in(&tree, "private deletion failure"));
    assert!(node(&tree, "chat-delete-dismiss").is_some() && node(&tree, "chat-retry").is_none());
    assert!(node(&tree, "chat-reply-preview").is_some());
    assert_eq!(editor(&rt), draft);
    assert_eq!(
        executor.block_on(handle.history(&session)).unwrap(),
        original
    );

    db.execute_batch("DROP TRIGGER deny_delete;").unwrap();
    open_delete_review(&mut rt, DELETE_TARGET);
    assert!(node(&rt.accessibility_json(), "chat-delete-error").is_none());
    rt.click(DELETE_CONFIRM);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some() && composer_ready(tree) && new_ready(tree)
    });
    assert!(node(&rt.accessibility_json(), "chat-reply-preview").is_none());
    assert_eq!(editor(&rt), draft);
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    let sessions = executor.block_on(handle.sessions()).unwrap();
    assert_eq!(sessions.len(), before.len());
    assert!(
        sessions
            .iter()
            .all(|row| before.iter().any(|old| old.id == row.id))
    );
}

#[test]
fn message_delete_phone_rejects_held_review_and_same_id_replacement() {
    let (_root, executor, mut rt, handle, session, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((390., 844.), 1.);
    rt.set_safe_area([47., 0., 34., 0.]);
    let import =
        |body: &str| executor.block_on(import_chat_rows(&handle, &session, &[("confirm", body)]));
    let history = || executor.block_on(handle.history(&session)).unwrap();
    import("Old message");
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, DELETE_TARGET).is_some()
    });
    let original = history();
    open_delete_review(&mut rt, DELETE_TARGET);
    capture::save(&mut rt, "ANIMA_CP_CAPTURE_DIR", DELETE_REVIEW, "cp1-phone");
    assert!(rt.back_gesture(rune::BackGestureEvent::Cancelled));
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), DELETE_CONFIRM).is_some());
    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
    wait_for(&mut rt, |tree| {
        node(tree, DELETE_CONFIRM).is_none() && node(tree, DELETE_TARGET).is_some()
    });
    assert_eq!(history(), original);

    open_delete_review(&mut rt, DELETE_TARGET);
    for replace in [false, true] {
        let (x, y) = rt.find(DELETE_CONFIRM).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        if replace {
            import("New message");
            wait_for(&mut rt, |tree| {
                text_in(tree, "New message") && node(tree, DELETE_TARGET).is_some()
            });
        } else {
            rt.key(Key::Escape.into());
            rt.frame(DT);
        }
        assert!(node(&rt.accessibility_json(), DELETE_CONFIRM).is_none());
        let before = history();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, "confirm");
        assert_eq!(
            before[0].content,
            if replace {
                "New message"
            } else {
                "Old message"
            }
        );
        // Reopen by keyboard without releasing or synthesizing a second pointer press.
        rt.update(|_, tx| tx.focus(DELETE_TARGET, true));
        rt.frame(DT);
        rt.key(Key::Enter.into());
        reveal_delete_review(&mut rt);
        assert_eq!(rt.find(DELETE_CONFIRM), Some((x, y)));
        rt.pointer_up(x, y);
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(node(&tree, DELETE_CONFIRM).is_some() && !is_disabled(&tree, DELETE_CONFIRM));
        assert_eq!(history(), before);
    }
    rt.click(DELETE_CONFIRM);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some() && composer_ready(tree)
    });
    assert!(history().is_empty());
}

#[test]
fn held_message_reply_rejects_same_id_replacement() {
    let (_dir, executor, mut rt, handle, source, _) = fixture(ChatSendMode::Enter);
    hold_across_import(&mut rt, &executor, &handle, &source, "reply-anchor");
    rt.click("reply-anchor");
    rt.frame(DT);
    assert_fresh_quote(&rt);
}

#[test]
fn held_message_copy_source_rejects_same_id_replacement() {
    let (_dir, executor, mut rt, handle, source, _) = fixture(ChatSendMode::Enter);
    hold_across_import(&mut rt, &executor, &handle, &source, "chat-copy-anchor");
    rt.click("chat-copy-anchor");
    assert_eq!(rt.take_copy_request().as_deref(), Some("New message"));
    assert_eq!(editor(&rt), "Still writing");
}

#[test]
fn held_message_fork_rejects_same_id_replacement() {
    fork_after_import("chat-fork-anchor", &["New message"]);
}

#[test]
fn held_conversation_fork_rejects_same_id_replacement() {
    fork_after_import("chat-fork", &["New message", "Later message"]);
}

fn fork_after_import(key: &'static str, expected: &[&str]) {
    let (_dir, executor, mut rt, handle, source, _) = fixture(ChatSendMode::Enter);
    let before = executor.block_on(handle.sessions()).unwrap().len();
    hold_across_import(&mut rt, &executor, &handle, &source, key);
    assert_eq!(executor.block_on(handle.sessions()).unwrap().len(), before);
    assert_eq!(
        executor
            .block_on(handle.active_session())
            .unwrap()
            .unwrap()
            .id,
        source
    );

    rt.click(key);
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && node(tree, "chat-created").is_some()
            && text_in(tree, "New message")
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.id != source)
    });
    let fork = executor.block_on(handle.active_session()).unwrap().unwrap();
    assert_eq!(
        executor.block_on(handle.sessions()).unwrap().len(),
        before + 1
    );
    let rows = executor.block_on(handle.history(&fork.id)).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(editor(&rt).is_empty());
}

fn hold_across_import(
    rt: &mut Runtime<State>,
    executor: &tokio::runtime::Runtime,
    handle: &anima_runtime::RuntimeHandle,
    source: &str,
    key: &'static str,
) {
    rt.set_viewport((1000., 900.), 1.);
    let replace = |rt: &mut Runtime<State>, body: &str| {
        executor.block_on(import_chat_rows(
            handle,
            source,
            &[("anchor", body), ("tail", "Later message")],
        ));
        wait_for(rt, |tree| {
            composer_ready(tree)
                && node(tree, "message-anchor").is_some_and(|row| text_in(row, body))
                && node(tree, key).is_some()
                && !is_disabled(tree, key)
        });
    };
    replace(rt, "Old message");
    replace_draft(rt, "Still writing");
    reveal_phone_action(rt, key);
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    replace(rt, "New message");
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find(key), Some((x, y)));

    // A stale fork can finish before we inspect its pending state. Keep the
    // writer parked across release so an admitted fork must disable the action.
    let parked = key
        .starts_with("chat-fork")
        .then(|| park_writer(executor, handle));
    rt.pointer_up(x, y);
    rt.frame(DT);
    let tree = rt.accessibility_json();
    if let Some(release) = parked {
        release.send(()).unwrap();
        assert!(
            node(&tree, key).is_some() && !is_disabled(&tree, key),
            "stale {key} was admitted"
        );
    }
    assert!(rt.take_copy_request().is_none());
    assert_eq!(editor(rt), "Still writing");
    assert!(node(&tree, "chat-reply-preview").is_none());
}

fn assert_fresh_quote(rt: &Runtime<State>) {
    let draft = editor(rt);
    assert!(draft.contains("Still writing") && draft.contains("> New message\n\n"));
    assert!(!draft.contains("Old message"));
    let tree = rt.accessibility_json();
    assert!(text_in(
        node(&tree, "chat-reply-preview").unwrap(),
        "New message"
    ));
}

#[test]
fn held_swipe_reply_rejects_same_id_replacement() {
    let (_dir, executor, mut rt, handle, source, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((390., 844.), 1.);
    rt.set_safe_area([47., 0., 34., 0.]);
    let replace = |rt: &mut Runtime<State>, body: &str| {
        executor.block_on(import_chat_rows(&handle, &source, &[("anchor", body)]));
        wait_for(rt, |tree| {
            composer_ready(tree)
                && node(tree, "message-anchor").is_some_and(|row| text_in(row, body))
        });
    };
    replace(&mut rt, "Old message");
    replace_draft(&mut rt, "Still writing");
    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(!phone_element(&rt.elements(), "composer").focused);
    let swipe_origin = |rt: &mut Runtime<State>| {
        rt.settle_all();
        rt.frame(0.);
        let [x, y, w, h] = phone_element(&rt.elements(), "message-anchor").visible;
        assert!(w > 160. && h > 0.);
        (x + w - 8., y + h * 0.5)
    };
    let (x, y) = swipe_origin(&mut rt);
    rt.touch(1, rune::TouchPhase::Started, x, y, 1.);
    rt.touch(1, rune::TouchPhase::Moved, x - 80., y, 1.05);
    rt.frame(DT);
    replace(&mut rt, "New message");
    assert_eq!(swipe_origin(&mut rt), (x, y));
    rt.touch(1, rune::TouchPhase::Ended, x - 80., y, 1.1);
    rt.frame(DT);
    assert_eq!(editor(&rt), "Still writing");
    assert!(rt.find("chat-reply-preview").is_none());
    assert!(!phone_element(&rt.elements(), "composer").focused);

    rt.touch(2, rune::TouchPhase::Started, x, y, 2.);
    rt.touch(2, rune::TouchPhase::Moved, x - 80., y, 2.05);
    rt.touch(2, rune::TouchPhase::Ended, x - 80., y, 2.1);
    rt.frame(DT);
    assert_fresh_quote(&rt);
    assert!(phone_element(&rt.elements(), "composer").focused);
}

#[test]
fn imported_replacement_discards_old_rows_and_retry_but_not_the_draft() {
    let (_directory, executor, mut rt, handle, id, _) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "Original content");
    rt.click("send");
    wait_for(&mut rt, |tree| {
        text_in(tree, "Original content") && node(tree, "chat-retry-reply").is_some()
    });
    rt.click("composer");
    type_text(&mut rt, "Still editing");
    let mut row = executor.block_on(handle.session(&id)).unwrap().unwrap();
    row.updated_at = i64::MAX - 1;
    let first = format!(
        "{}\n{}\n",
        serde_json::json!({"type":"session", "session":row}),
        serde_json::json!({"type":"message", "message":{
            "id":"imported-message", "session_id":id, "role":"user", "content":"Replacement text",
            "created_at":1, "metadata":{}
        }})
    );
    executor
        .block_on(handle.import_session(first.into_bytes()))
        .unwrap();
    wait_for(&mut rt, |tree| text_in(tree, "Replacement text"));
    let tree = rt.accessibility_json();
    assert!(!text_in(&tree, "Original content"));
    assert!(node(&tree, "chat-retry-reply").is_none());
    assert_eq!(editor(&rt), "Still editing");
    row.updated_at = i64::MAX;
    let empty = serde_json::to_vec(&serde_json::json!({"type":"session", "session":row})).unwrap();
    executor.block_on(handle.import_session(empty)).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some() && composer_ready(tree)
    });
    assert!(!text_in(&rt.accessibility_json(), "Replacement text"));
    assert_eq!(editor(&rt), "Still editing");
}

#[test]
fn retry_reuses_failed_image_without_duplicate_user_or_consuming_the_next_draft() {
    let (provider, inputs) = ControlledProvider::new(4);
    let (_directory, executor, mut rt, handle, id, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    executor.block_on(handle.select_provider("", "")).unwrap();
    choose_add(&mut rt, "chat-add-image");
    rt.resolve_file_dialog_handles(Some(vec![rune::FileHandle::from_bytes(
        "original.png",
        vec![1, 2, 3, 4],
    )]))
    .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-image-0").is_some());
    rt.click("send");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-provider-setup").is_some() && !is_disabled(tree, "chat-retry-reply")
    });
    assert!(provider.requests.lock().unwrap().is_empty());
    executor
        .block_on(handle.select_provider("openai-compatible", "controlled"))
        .unwrap();
    rt.click("composer");
    type_text(&mut rt, "Unrelated next question");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("next.png", tiny_png(BLUE))],
    );
    rt.click("chat-retry-reply");
    inputs[0]
        .send(Ok(ChatChunk::text("Initial description")))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    inputs[1]
        .send(Ok(ChatChunk::text("Interrupted answer")))
        .unwrap();
    inputs[1]
        .send(Err(LlmError::Provider("private".into())))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "chat-reply-error").is_some() && !is_disabled(tree, "chat-retry-reply")
    });
    assert_eq!(editor(&rt), "Unrelated next question");
    rt.click("chat-retry-reply");
    inputs[2]
        .send(Ok(ChatChunk::text("Fresh description")))
        .unwrap();
    inputs[2].send(Ok(ChatChunk::finish("stop"))).unwrap();
    inputs[3]
        .send(Ok(ChatChunk::text("Recovered answer")))
        .unwrap();
    inputs[3].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Recovered answer") && node(tree, "send").is_some()
    });
    let history = executor.block_on(handle.history(&id)).unwrap();
    assert_eq!(history.iter().filter(|row| row.role == "user").count(), 1);
    assert_eq!(history[0].metadata["attachments"][0]["data"], "AQIDBA==");
    assert_eq!(history[1].metadata["turnOutcome"], "failed");
    assert_eq!(history[2].content, "Recovered answer");
    assert_eq!(editor(&rt), "Unrelated next question");
    assert_preview(&mut rt, 0, "next.png", BLUE);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for index in [0, 2] {
        let image = requests[index]
            .messages
            .iter()
            .flat_map(|row| &row.images)
            .next()
            .unwrap();
        assert_eq!(image.data_b64, "AQIDBA==");
    }
    assert!(
        requests[3]
            .system
            .as_deref()
            .unwrap()
            .contains("Fresh description")
    );
    assert!(
        requests[3]
            .messages
            .iter()
            .all(|row| row.content != "Interrupted answer")
    );
}

#[test]
fn changing_the_stage_character_keeps_the_open_conversations_speaker() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    let stage = executor
        .block_on(handle.create_card("June", r#"{"name":"June"}"#.into()))
        .unwrap();
    executor
        .block_on(
            handle.update::<CardsSettings>(move |settings| settings.active_card_id = stage.id),
        )
        .unwrap();
    // The rail row appears only once the post-selection profile snapshot was applied.
    let later = executor
        .block_on(handle.create_card("Ari", r#"{"name":"Ari"}"#.into()))
        .unwrap();
    rt.update(|state, _| state.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, &format!("chat-character-{}", later.id)).is_some()
    });
    rt.click("composer");
    type_text(&mut rt, "Anyone there?");
    rt.click("send");
    inputs[0].send(Ok(ChatChunk::text("Here"))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, "send").is_some() && text_in(tree, "Here")
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    let tree = rt.accessibility_json();
    let answer = node(&tree, &format!("message-{}", history[1].id)).unwrap();
    assert!(text_in(answer, "Mira"));
    assert!(!text_in(answer, "June"));
}

#[test]
fn chat_forks_open_the_selected_prefix_or_whole_conversation_and_keep_the_source_draft() {
    let (_directory, executor, mut rt, handle, source, _) = fixture(ChatSendMode::Enter);
    for message in ["First thought", "Second thought"] {
        rt.click("composer");
        type_text(&mut rt, message);
        rt.click("send");
        wait_for(&mut rt, |tree| {
            node(tree, "chat-provider-setup").is_some()
                && text_in(tree, message)
                && field_value(tree, "composer").is_empty()
        });
    }
    let original = executor.block_on(handle.history(&source)).unwrap();
    assert_eq!(original.len(), 2);
    rt.click("composer");
    type_text(&mut rt, "Unsent source draft");
    for (key, count) in [
        (format!("chat-fork-{}", original[0].id), 1),
        ("chat-fork".to_owned(), 2),
    ] {
        rt.click(&key);
        wait_for(&mut rt, |tree| {
            node(tree, "chat-created").is_some()
                && composer_ready(tree)
                && text_in(tree, "First thought")
                && executor
                    .block_on(handle.active_session())
                    .unwrap()
                    .is_some_and(|row| row.id != source)
        });
        let fork = executor.block_on(handle.active_session()).unwrap().unwrap();
        let tree = rt.accessibility_json();
        assert!(node(&tree, &format!("chat-history-{}", fork.id)).is_some());
        assert!(text_in(node(&tree, "chat-title").unwrap(), &fork.title));
        assert!(text_in(
            node(&tree, "chat-created").unwrap(),
            "Fork opened. The original conversation is unchanged."
        ));
        let copied = executor.block_on(handle.history(&fork.id)).unwrap();
        assert_eq!(copied.len(), count);
        for (message, original) in copied.iter().zip(&original) {
            assert_ne!(message.id, original.id);
            assert_eq!(message.content, original.content);
        }
        assert_eq!(
            text_in(&rt.accessibility_json(), "Second thought"),
            count == 2
        );
        assert!(editor(&rt).is_empty());
        rt.update(|state, _| state.open_session(source.clone()));
        wait_for(&mut rt, |tree| {
            composer_ready(tree)
                && field_value(tree, "composer") == "Unsent source draft"
                && executor
                    .block_on(handle.active_session())
                    .unwrap()
                    .is_some_and(|row| row.id == source)
        });
    }
    assert_eq!(
        executor.block_on(handle.history(&source)).unwrap(),
        original
    );
}

fn chat_db(root: &tempfile::TempDir) -> rusqlite::Connection {
    let paths = ProfilePaths::preview(root.path()).unwrap();
    rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap()
}

fn opened(tree: &Value, id: &str, title: &str) -> bool {
    node(tree, &format!("chat-history-{id}")).is_some()
        && node(tree, "chat-title").is_some_and(|heading| text_in(heading, title))
        && composer_ready(tree)
}

fn flags_ready(tree: &Value, liked: bool, bookmarked: bool) -> bool {
    [("chat-like", liked), ("chat-bookmark", bookmarked)]
        .into_iter()
        .all(|(key, checked)| {
            node(tree, key)
                .and_then(|n| n.get("role"))
                .and_then(Value::as_str)
                == Some("switch")
                && !is_disabled(tree, key)
                && has_state(tree, key, "checked") == checked
        })
}

fn assert_selected_feedback(rt: &mut Runtime<State>, key: &'static str) {
    reveal_phone_action(rt, key);
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing centre for {key}"));
    let paint = |rt: &mut Runtime<State>, pressed: bool| {
        // Global capture alone doesn't tell us which control is painted as pressed.
        for frame in 1..=60 {
            rt.frame(DT);
            let elements = rt.elements();
            let button = phone_element(&elements, key);
            let ready = if pressed {
                button.press > 0.99
            } else {
                button.hover > 0.99 && button.press < 0.01
            };
            if ready {
                break;
            }
            assert!(
                frame < 60,
                "{key} pressed={pressed} at ({x}, {y}): hover={} press={} visible={:?} hit={:?}",
                button.hover,
                button.press,
                button.visible,
                rt.element_at(x, y),
            );
        }
        assert_eq!(rt.pressing(), pressed);
        assert!(has_state(&rt.accessibility_json(), key, "checked"));
        rt.capture_subtree_pixels(key)
            .unwrap()
            .with_rgba(|w, h, pixels| {
                let luminance = |p: &[u8]| rune::Color::srgb_u8(p[0], p[1], p[2]).luminance();
                // Sample the side padding, not the rounded corners. Only glyphs
                // paint inside the inset; ignore antialiased edges of the text.
                let stride = w as usize * 4;
                let offset = h as usize / 2 * stride + 8 * 4;
                let pad = &pixels[offset..offset + 4];
                assert_eq!(pad[3], 255, "{key} pressed={pressed}: {pad:?}");
                let bg = luminance(pad);
                let ink = pixels[8 * stride..pixels.len() - 8 * stride]
                    .chunks_exact(stride)
                    .flat_map(|row| row[16 * 4..stride - 16 * 4].as_chunks::<4>().0.iter())
                    .filter(|&p| {
                        let fg = luminance(p);
                        p[3] == 255 && (bg.max(fg) + 0.05) / (bg.min(fg) + 0.05) >= 4.5
                    })
                    .take(16)
                    .count();
                assert_eq!(ink, 16, "{key} pressed={pressed}: unreadable over {pad:?}");
                bg
            })
            .unwrap()
    };
    rt.pointer_move(x, y);
    let hovered = paint(rt, false);
    rt.pointer_down(x, y);
    let pressed = paint(rt, true);
    assert_ne!(hovered, pressed, "{key}: no visible press feedback");
    // Release outside without toggling; retain the hovered state for evidence.
    rt.pointer_up(0., 0.);
    rt.pointer_move(x, y);
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.);
    assert!(has_state(&rt.accessibility_json(), key, "checked"));
}

fn hold_like(rt: &mut Runtime<State>) -> (f32, f32) {
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("chat-like").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    (x, y)
}

fn release_like(rt: &mut Runtime<State>, (x, y): (f32, f32)) {
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("chat-like"), Some((x, y)));
    assert!(!is_disabled(&rt.accessibility_json(), "chat-like"));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(flags_ready(&rt.accessibility_json(), false, false));
}

#[test]
fn held_like_cannot_follow_a_replaced_chat_speaker_and_flags_do_not_follow_the_draft() {
    let (_dir, executor, mut rt, handle, first, _) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    let mira = executor
        .block_on(handle.cards())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Mira")
        .unwrap();
    let june = executor
        .block_on(handle.create_card("June", r#"{"name":"June"}"#.into()))
        .unwrap();
    let picker = format!("chat-character-{}", june.id);
    wait_for(&mut rt, |tree| {
        node(tree, &picker).is_some() && flags_ready(tree, false, false)
    });
    rt.click("composer");
    type_text(&mut rt, "Only for Mira");
    rt.click(&picker);
    wait_for(&mut rt, |tree| {
        flags_ready(tree, false, false)
            && node(tree, "chat-session-column").is_some_and(|column| text_in(column, "June"))
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"] == june.id)
    });
    let other = executor.block_on(handle.active_session()).unwrap().unwrap();
    rt.update(|s, _| s.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        opened(tree, &first, "First conversation") && flags_ready(tree, false, false)
    });
    let held = hold_like(&mut rt);
    rt.update(|s, _| s.open_session(other.id.clone()));
    wait_for(&mut rt, |tree| {
        opened(tree, &other.id, &other.title) && flags_ready(tree, false, false)
    });
    release_like(&mut rt, held);
    assert_eq!(
        executor.block_on(handle.card_metadata(&mira.id)).unwrap(),
        CardMetadata::default()
    );
    assert_eq!(
        executor.block_on(handle.card_metadata(&june.id)).unwrap(),
        CardMetadata::default()
    );

    // An external edit changes the action under the pointer, without a session
    // change. Even an edit back to the original pair must retire the press.
    let held = hold_like(&mut rt);
    for liked in [true, false] {
        executor
            .block_on(handle.set_card_flag(&june.id, CardFlag::Liked(liked)))
            .unwrap();
        wait_for(&mut rt, |tree| flags_ready(tree, liked, false));
    }
    release_like(&mut rt, held);
    executor
        .block_on(handle.set_card_flag(&june.id, CardFlag::Bookmarked(true)))
        .unwrap();
    wait_for(&mut rt, |tree| flags_ready(tree, false, true));
    rt.click("chat-like");
    wait_for(&mut rt, |tree| flags_ready(tree, true, true));
    assert_eq!(
        executor.block_on(handle.card_metadata(&june.id)).unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: true,
        }
    );
    assert_selected_feedback(&mut rt, "chat-like");
    capture::save(
        &mut rt,
        "ANIMA_CF_CAPTURE_DIR",
        "chat-session-column",
        "cf1-chat-conversations",
    );
    rt.update(|s, _| s.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        opened(tree, &first, "First conversation")
            && flags_ready(tree, false, false)
            && field_value(tree, "composer") == "Only for Mira"
    });
    assert!(executor.block_on(handle.delete_card(&mira.id)).unwrap());
    wait_for(&mut rt, |tree| {
        node(tree, &format!("chat-character-{}", mira.id)).is_none()
            && node(tree, "chat-like").is_none()
            && node(tree, "chat-bookmark").is_none()
    });
    assert_eq!(editor(&rt), "Only for Mira");
}

#[test]
fn chat_flags_recover_from_read_and_write_failures_without_showing_an_uncommitted_like() {
    let (dir, executor, mut rt, handle, _, _) = fixture(ChatSendMode::Enter);
    let db = chat_db(&dir);
    let mira = executor
        .block_on(handle.cards())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Mira")
        .unwrap();
    rt.click("chat-style");
    wait_for(&mut rt, |tree| flags_ready(tree, false, false));
    db.execute_batch("ALTER TABLE card_metadata RENAME TO unavailable_flags;")
        .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| node(tree, "chat-flags-retry").is_some());
    assert!(is_disabled(&rt.accessibility_json(), "chat-like"));
    db.execute_batch(
        "ALTER TABLE unavailable_flags RENAME TO card_metadata;
        CREATE TRIGGER deny_like BEFORE INSERT ON card_metadata WHEN NEW.liked = 1
        BEGIN SELECT RAISE(ABORT, 'private store failure'); END;",
    )
    .unwrap();
    reveal_phone_action(&mut rt, "chat-flags-retry");
    rt.click("chat-flags-retry");
    wait_for(&mut rt, |tree| flags_ready(tree, false, false));
    reveal_phone_action(&mut rt, "chat-like");
    rt.click("chat-like");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-flags-save-error").is_some() && flags_ready(tree, false, false)
    });
    assert!(!text_in(&rt.accessibility_json(), "private store failure"));
    assert_eq!(
        executor.block_on(handle.card_metadata(&mira.id)).unwrap(),
        CardMetadata::default()
    );
    db.execute_batch("DROP TRIGGER deny_like;").unwrap();
    rt.click("chat-like");
    wait_for(&mut rt, |tree| {
        flags_ready(tree, true, false) && node(tree, "chat-flags-save-error").is_none()
    });
    assert!(
        executor
            .block_on(handle.card_metadata(&mira.id))
            .unwrap()
            .liked
    );
}

#[test]
fn held_like_does_not_cross_a_reopened_view_or_double_scale_contacts() {
    for (scene, open, close) in [
        ("floating", "chat-style", "chat-style-close"),
        ("phone", "mobile-contacts-open", "mobile-overlay-close"),
    ] {
        let (_dir, executor, mut rt, handle, _, _) =
            fixture_scene(scene, ChatSendMode::Enter, None);
        let mira = executor
            .block_on(handle.cards())
            .unwrap()
            .into_iter()
            .find(|c| c.name == "Mira")
            .unwrap();
        if scene == "phone" {
            rt.set_viewport((320., 844.), 1.);
            rt.set_safe_area([0., 16., 0., 16.]);
            rt.set_system_text_scale(2.);
            rt.frame(DT);
        }
        rt.click("composer");
        type_text(&mut rt, "Unsent thought");
        rt.click(open);
        wait_for(&mut rt, |tree| flags_ready(tree, false, false));
        let held = hold_like(&mut rt);
        for key in [close, open] {
            rt.update(|_, tx| tx.focus(key, true));
            rt.frame(DT);
            rt.key(Key::Enter.into());
            rt.frame(DT);
            if key == close {
                assert!(node(&rt.accessibility_json(), "chat-like").is_none());
            }
        }
        wait_for(&mut rt, |tree| flags_ready(tree, false, false));
        release_like(&mut rt, held);
        reveal_phone_action(&mut rt, "chat-bookmark");
        rt.click("chat-bookmark");
        wait_for(&mut rt, |tree| flags_ready(tree, false, true));
        assert_eq!(
            executor.block_on(handle.card_metadata(&mira.id)).unwrap(),
            CardMetadata {
                liked: false,
                bookmarked: true,
            }
        );
        for key in ["chat-like", "chat-bookmark"] {
            reveal_phone_action(&mut rt, key);
            let elements = rt.elements();
            let button = phone_element(&elements, key);
            let label = elements
                .iter()
                .find(|el| {
                    !el.exiting
                        && !el.flying
                        && el.path.starts_with(&button.path)
                        && el.text.is_some()
                })
                .unwrap();
            let [width, height] = label.text_size.unwrap();
            assert!(
                !label.text_cut
                    && width <= label.visible[2] + 1.
                    && height <= label.visible[3] + 1.,
                "{scene} {key}: {width} × {height} text in {:?}",
                label.visible,
            );
            if scene == "phone" {
                assert!((label.text_style.as_ref().unwrap().size - 28.).abs() < 0.5);
            }
        }
        assert_selected_feedback(&mut rt, "chat-bookmark");
        if scene == "phone" {
            let elements = rt.elements();
            let panel = phone_element(&elements, "mobile-contacts");
            let close = phone_element(&elements, "mobile-overlay-close");
            let heading = elements
                .iter()
                .find(|el| {
                    !el.exiting
                        && !el.flying
                        && el.path.starts_with(&panel.path)
                        && el.role == "heading"
                        && el.text.as_deref() == Some("Contacts")
                })
                .expect("Contacts heading");
            // The layout box can end before Close while the glyphs run under it.
            let [width, height] = heading.text_size.unwrap();
            let [x, y, _, _] = heading.rect;
            let [_, _, w, h] = heading.visible;
            let [cx, cy, _, _] = close.rect;
            let [_, _, cw, ch] = close.visible;
            let style = heading.text_style.as_ref().unwrap();
            assert!((style.size - 40.).abs() < 0.5);
            assert!(
                height <= style.line_height + 1.,
                "Contacts wrapped: {height} high at line height {}",
                style.line_height,
            );
            for (visible, raw) in close.visible.into_iter().zip(close.rect) {
                assert!(
                    (visible - raw).abs() < 0.5,
                    "Close clipped: {:?} in {:?}",
                    close.rect,
                    close.visible,
                );
            }
            assert!(
                !heading.text_cut && width <= w + 1. && height <= h + 1.,
                "Contacts: {width} × {height} text in {:?}",
                heading.visible,
            );
            assert!(
                cw >= 48. && ch >= 48. && (x + width <= cx || y + height <= cy),
                "Contacts {:?} conflicts with Close {:?}",
                heading.visible,
                close.visible,
            );
            capture::save(
                &mut rt,
                "ANIMA_CF_CAPTURE_DIR",
                "mobile-contacts",
                "cf1-chat-contacts-2x",
            );
        } else {
            capture::save(
                &mut rt,
                "ANIMA_CF_CAPTURE_DIR",
                "chat-style-menu",
                "cf1-chat-view",
            );
        }
        rt.click(close);
        wait_for(&mut rt, |tree| {
            field_value(tree, "composer") == "Unsent thought"
        });
    }
}

#[test]
fn classic_picker_opens_both_records_and_keeps_a_complete_page_exhausted() {
    let (directory, executor, mut rt, handle, first, second) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    let db = chat_db(&directory);
    db.execute("INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES
        ('old',?1,'user','Old message for first',1,'{}'), ('other',?2,'user','Different second message',1,'{}')",
        [&first, &second]).unwrap();
    let card = executor
        .block_on(handle.cards())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Mira")
        .unwrap();
    let character = format!("chat-character-{}", card.id);
    let tree = rt.accessibility_json();
    assert!(text_in(node(&tree, &character).unwrap(), "Mira"));
    for (id, title, expected, absent) in [
        (
            &second,
            "Second conversation",
            "Different second message",
            "Old message for first",
        ),
        (
            &first,
            "First conversation",
            "Old message for first",
            "Different second message",
        ),
    ] {
        let picker = format!("chat-session-{id}");
        assert!(text_in(
            node(&rt.accessibility_json(), &picker).unwrap(),
            title
        ));
        rt.click(&picker);
        wait_for(&mut rt, |tree| {
            opened(tree, id, title)
                && text_in(tree, expected)
                && executor
                    .block_on(handle.active_session())
                    .unwrap()
                    .is_some_and(|row| row.id == *id)
        });
        let tree = rt.accessibility_json();
        assert!(!text_in(&tree, absent));
        assert!(node(&tree, "chat-older").is_none());
    }
    // The character is a real picker entry, not a label pointing at a generic route.
    let other = executor
        .block_on(handle.create_card("June", r#"{"name":"June"}"#.into()))
        .unwrap();
    let june = format!("chat-character-{}", other.id);
    wait_for(&mut rt, |tree| node(tree, &june).is_some());
    rt.click(&june);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some()
            && composer_ready(tree)
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"] == other.id)
    });
    rt.click(&character);
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && (text_in(tree, "Old message for first") || text_in(tree, "Different second message"))
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"] == card.id)
    });
}

#[test]
fn tied_character_page_boundary_remains_selectable_after_a_failed_context_refresh() {
    let (directory, executor, mut rt, handle, _, _) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    let db = chat_db(&directory);
    // Mira is newer, followed by 199 tied cards through (100,9). The next
    // tied row is only reachable if pagination also honors the rowid.
    db.execute_batch(
        r#"
        WITH RECURSIVE n(i) AS (VALUES(8) UNION ALL SELECT i+1 FROM n WHERE i<207),
        names(i,name) AS (SELECT i, CASE WHEN i=8 THEN 'Card Two Beyond' ELSE 'Card '||i END FROM n)
        INSERT INTO cards(rowid,id,name,document,created_at,updated_at)
        SELECT i,'cursor-'||i,name,json_object('name',name),100,100 FROM names;
    "#,
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, "chat-character-cursor-207").is_some()
    });
    let beyond = "chat-character-cursor-8";
    let boundary = |tree: &Value| {
        node(tree, beyond).is_some_and(|row| text_in(row, "Card Two Beyond"))
            && node(tree, "chat-character-cursor-9").is_some_and(|row| text_in(row, "Card 9"))
    };
    rt.update(|_, tx| tx.scroll_to_bottom("chat-characters"));
    wait_for(&mut rt, boundary);
    // A failed profile read cannot erase the last usable picker. Repair the
    // store without a refresh, then select the exact retained entry.
    let previous: String = db
        .query_row(
            "SELECT value FROM settings WHERE key='settings/chat'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "UPDATE settings SET value='[]' WHERE key='settings/chat'",
        [],
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, "app-notice").is_some_and(|e| text_in(e, "Could not refresh the profile"))
    });
    // The notice changes the virtual rail's viewport. Scroll again while the
    // read is still broken; both retained records must still be reachable.
    rt.update(|_, tx| tx.scroll_to_bottom("chat-characters"));
    wait_for(&mut rt, boundary);
    db.execute(
        "UPDATE settings SET value=?1 WHERE key='settings/chat'",
        [&previous],
    )
    .unwrap();
    rt.click("dismiss-notice");
    rt.update(|_, tx| tx.scroll_to_bottom("chat-characters"));
    wait_for(&mut rt, boundary);
    rt.click(beyond);
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && node(tree, "chat-title").is_some_and(|h| text_in(h, "Card Two Beyond"))
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"] == "cursor-8")
    });
}

#[test]
fn earlier_messages_cross_the_tied_boundary_once_then_exhaust() {
    let (directory, _executor, mut rt, _handle, first, _) = fixture(ChatSendMode::Enter);
    let db = chat_db(&directory);
    db.execute("WITH RECURSIVE n(i) AS (VALUES(6) UNION ALL SELECT i+1 FROM n WHERE i<56)
        INSERT INTO messages(rowid,id,session_id,role,content,created_at,metadata)
        SELECT i,'tied-'||i,?1,'user',CASE WHEN i=6 THEN 'Older message' ELSE 'Tied row '||i END,20,'{}' FROM n", [&first]).unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| node(tree, "chat-older").is_some());
    rt.update(|_, tx| tx.scroll_into_view("chat-older"));
    wait_for(&mut rt, |tree| text_in(tree, "Tied row 7"));
    assert!(!text_in(&rt.accessibility_json(), "Older message"));
    rt.click("chat-older");
    wait_for(&mut rt, |tree| node(tree, "chat-older").is_none());
    rt.update(|_, tx| tx.scroll_into_view("message-tied-6"));
    wait_for(&mut rt, |tree| {
        text_in(tree, "Older message") && text_in(tree, "Tied row 7")
    });
    let elements = rt.elements();
    let y = |key: &str| {
        elements
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .unwrap()
            .rect[1]
    };
    assert!(y("message-tied-6") < y("message-tied-7"));
    assert!(node(&rt.accessibility_json(), "chat-older-error").is_none());
}

#[test]
fn rejected_activation_keeps_the_selected_transcript_and_reports_only_a_safe_notice() {
    let (directory, executor, mut rt, handle, first, second) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    wait_for(&mut rt, |_| {
        executor
            .block_on(handle.active_session())
            .unwrap()
            .is_some_and(|row| row.id == first)
    });
    let db = chat_db(&directory);
    db.execute("INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES ('kept',?1,'user','Selected transcript',1,'{}')", [&second]).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_selected BEFORE INSERT ON settings WHEN new.key='settings/chat'
        BEGIN SELECT RAISE(ABORT,'private activation failure'); END;
        CREATE TRIGGER reject_update BEFORE UPDATE ON settings WHEN new.key='settings/chat'
        BEGIN SELECT RAISE(ABORT,'private activation failure'); END;",
    )
    .unwrap();
    rt.click(&format!("chat-session-{second}"));
    wait_for(&mut rt, |tree| {
        opened(tree, &second, "Second conversation")
            && text_in(tree, "Selected transcript")
            && node(tree, "session-activation-error")
                .is_some_and(|n| text_in(n, "Could not remember this conversation for next time."))
    });
    assert!(!text_in(
        &rt.accessibility_json(),
        "private activation failure"
    ));
    assert_eq!(
        executor
            .block_on(handle.active_session())
            .unwrap()
            .unwrap()
            .id,
        first
    );
    db.execute_batch("DROP TRIGGER reject_selected; DROP TRIGGER reject_update;")
        .unwrap();
    rt.click("retry-activation");
    wait_for(&mut rt, |tree| {
        opened(tree, &second, "Second conversation")
            && node(tree, "session-activation-error").is_none()
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.id == second)
    });
}

#[test]
fn rejected_fork_retains_the_source_transcript_selection_and_draft() {
    let (directory, executor, mut rt, handle, first, _) = fixture(ChatSendMode::Enter);
    let db = chat_db(&directory);
    db.execute("INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES ('source',?1,'user','Keep this thought',1,'{}')", [&first]).unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        text_in(tree, "Keep this thought") && node(tree, "chat-fork").is_some()
    });
    rt.click("composer");
    type_text(&mut rt, "Still writing");
    let before = executor.block_on(handle.sessions()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_copy BEFORE INSERT ON messages
        BEGIN SELECT RAISE(ABORT,'private fork failure'); END;",
    )
    .unwrap();
    rt.click("chat-fork");
    wait_for(&mut rt, |tree| {
        text_in(
            tree,
            "Could not fork this conversation. The original is unchanged.",
        )
    });
    let tree = rt.accessibility_json();
    assert!(opened(&tree, &first, "First conversation") && text_in(&tree, "Keep this thought"));
    assert!(!text_in(&tree, "private fork failure") && node(&tree, "chat-created").is_none());
    assert_eq!(editor(&rt), "Still writing");
    assert_eq!(
        executor
            .block_on(handle.active_session())
            .unwrap()
            .unwrap()
            .id,
        first
    );
    assert_eq!(executor.block_on(handle.sessions()).unwrap(), before);
}

#[test]
fn reload_updates_context_and_recovers_history_without_losing_the_visible_draft() {
    let (directory, _executor, mut rt, _handle, first, _) = fixture(ChatSendMode::Enter);
    let db = chat_db(&directory);
    db.execute("INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES ('kept',?1,'user','Old message',1,'{}')", [&first]).unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        opened(tree, &first, "First conversation") && text_in(tree, "Old message")
    });
    rt.click("composer");
    type_text(&mut rt, "Keep my selection");
    db.execute(
        "UPDATE sessions SET title='Fresh conversation' WHERE id=?1",
        [&first],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET content='Updated text' WHERE id='kept'",
        [],
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        opened(tree, &first, "Fresh conversation") && text_in(tree, "Updated text")
    });
    assert!(!text_in(&rt.accessibility_json(), "Old message"));
    db.execute(
        "UPDATE messages SET metadata='private broken metadata' WHERE id='kept'",
        [],
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| {
        node(tree, "chat-history-error")
            .is_some_and(|e| text_in(e, "Chat history unavailable for this session."))
    });
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "Updated text") && !text_in(&tree, "private broken metadata"));
    assert_eq!(editor(&rt), "Keep my selection");
    db.execute(
        "UPDATE messages SET metadata='{}', content='Recovered text' WHERE id='kept'",
        [],
    )
    .unwrap();
    rt.click("chat-history-retry");
    wait_for(&mut rt, |tree| {
        text_in(tree, "Recovered text") && node(tree, "chat-history-error").is_none()
    });
    assert!(!text_in(&rt.accessibility_json(), "Updated text"));
    assert_eq!(editor(&rt), "Keep my selection");
}

#[test]
fn preference_events_update_only_the_matching_picker_shortcut_and_provider() {
    let (provider, _inputs) = ControlledProvider::new(1);
    let (directory, executor, mut rt, handle, first, _) =
        fixture_selection("legacy", ChatSendMode::Enter, Some(provider), false);
    let db = chat_db(&directory);
    let card = executor.block_on(handle.cards()).unwrap().remove(0);
    let entry = format!("chat-character-{}", card.id);
    let shortcut = |tree: &Value, fragment: &str| {
        node(tree, "chat-add")
            .and_then(|n| n.get("description"))
            .and_then(Value::as_str)
            .is_some_and(|value| value.contains(fragment))
    };
    wait_for(&mut rt, |tree| {
        opened(tree, &first, "First conversation")
            && node(tree, "chat-provider-nudge").is_some()
            && shortcut(tree, "without sending")
    });
    rt.click("composer");
    type_text(&mut rt, "I am still writing");
    // Change the stored label silently. The unrelated preference event must
    // leave it alone until a Cards change actually invalidates the picker.
    db.execute(
        "UPDATE cards SET name='Mira revised' WHERE id=?1",
        [&card.id],
    )
    .unwrap();
    executor
        .block_on(handle.update::<anima_core::settings::ThemeSettings>(|t| t.dark = !t.dark))
        .unwrap();
    executor
        .block_on(handle.update::<ChatSettings>(|c| c.suggest_mode = ChatSuggestMode::Enter))
        .unwrap();
    wait_for(&mut rt, |tree| shortcut(tree, "Press Enter with a draft"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "chat-provider-nudge").is_some());
    assert!(!text_in(node(&tree, &entry).unwrap(), "Mira revised"));
    assert_eq!(editor(&rt), "I am still writing");
    executor
        .block_on(handle.update::<CardsSettings>(move |c| c.active_card_id = card.id))
        .unwrap();
    wait_for(&mut rt, |tree| {
        node(tree, &entry).is_some_and(|n| text_in(n, "Mira revised"))
    });
    executor
        .block_on(handle.select_provider("openai-compatible", "controlled"))
        .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-provider-nudge").is_none());
    let tree = rt.accessibility_json();
    assert!(opened(&tree, &first, "First conversation"));
    assert!(text_in(node(&tree, &entry).unwrap(), "Mira revised"));
    assert!(shortcut(&tree, "Press Enter with a draft"));
    assert_eq!(editor(&rt), "I am still writing");
    rt.click("composer");
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| node(tree, "chat-suggestions").is_some());
    assert!(
        executor
            .block_on(handle.history(&first))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn streaming_refresh_updates_the_heading_without_replaying_durable_messages() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (directory, executor, mut rt, handle, first, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Original request");
    rt.click("send");
    inputs[0]
        .send(Ok(ChatChunk::text("Streaming now")))
        .unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Original request") && text_in(tree, "Streaming now")
    });
    let db = chat_db(&directory);
    db.execute("UPDATE messages SET metadata='unreadable during stream' WHERE role='user' AND session_id=?1", [&first]).unwrap();
    db.execute(
        "UPDATE sessions SET title='Renamed mid reply' WHERE id=?1",
        [&first],
    )
    .unwrap();
    rt.update(|s, _| s.refresh());
    wait_for(&mut rt, |tree| opened(tree, &first, "Renamed mid reply"));
    inputs[0]
        .send(Ok(ChatChunk::text(" and still live")))
        .unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Streaming now and still live")
    });
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "Original request") && node(&tree, "stop").is_some());
    assert!(node(&tree, "chat-history-error").is_none() && node(&tree, "chat-error").is_none());
    db.execute("UPDATE messages SET metadata='{}', content='Durable request' WHERE role='user' AND session_id=?1", [&first]).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "Durable request")
            && text_in(tree, "Streaming now and still live")
            && node(tree, "send").is_some()
    });
    assert_eq!(
        executor.block_on(handle.history(&first)).unwrap()[1].content,
        "Streaming now and still live"
    );
}

#[test]
fn desktop_resumes_the_parked_draft_only_for_the_stage_character_without_creating_a_chat() {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = Companion::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let (stage, saved, active) = executor.block_on(async {
        handle.skip_onboarding().await.unwrap();
        let stage = handle
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        let other = handle
            .create_card("June", r#"{"name":"June"}"#.into())
            .await
            .unwrap();
        let speaker = stage.id.clone();
        handle
            .update::<CardsSettings>(move |s| s.active_card_id = speaker)
            .await
            .unwrap();
        let saved = handle
            .create_session_with_metadata(
                "Mira's chat",
                serde_json::json!({"characterId": stage.id}),
            )
            .await
            .unwrap();
        let active = handle
            .create_session_with_metadata(
                "June's chat",
                serde_json::json!({"characterId": other.id}),
            )
            .await
            .unwrap();
        handle.activate_session(Some(&active.id)).await.unwrap();
        handle
            .set_draft("", "Unsent before choosing a conversation".into())
            .await
            .unwrap();
        handle
            .set_draft(&saved.id, "Saved with Mira".into())
            .await
            .unwrap();
        handle
            .set_draft(&active.id, "Saved with June".into())
            .await
            .unwrap();
        handle.flush_drafts().await.unwrap();
        (stage.id, saved.id, active.id)
    });
    let mut rt = test_app_with_runtime("legacy", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    wait_for(&mut rt, |tree| opened(tree, &active, "June's chat"));
    assert_eq!(editor(&rt), "Saved with June");
    assert!(rt.find("chat-resume-draft").is_none());
    rt.click(&format!("chat-character-{stage}"));
    wait_for(&mut rt, |tree| {
        opened(tree, &saved, "Mira's chat") && node(tree, "chat-resume-draft").is_some()
    });
    assert_eq!(editor(&rt), "Saved with Mira");
    let before = executor.block_on(handle.sessions()).unwrap().len();
    rt.click("chat-resume-draft");
    wait_for(&mut rt, |tree| {
        composer_ready(tree)
            && field_value(tree, "composer") == "Unsent before choosing a conversation"
    });
    assert!(rt.find("chat-resume-draft").is_none());
    assert_eq!(executor.block_on(handle.sessions()).unwrap().len(), before);
    rt.click(&format!("chat-session-{saved}"));
    wait_for(&mut rt, |tree| opened(tree, &saved, "Mira's chat"));
    assert_eq!(editor(&rt), "Saved with Mira");
}

#[test]
fn new_conversation_does_not_reopen_an_existing_chat_for_the_same_character() {
    let (_directory, executor, mut rt, handle, source, _) =
        fixture_scene("legacy", ChatSendMode::Enter, None);
    let previous = executor.block_on(handle.sessions()).unwrap();
    rt.click("composer");
    type_text(&mut rt, "Draft in old conversation");
    rt.click("chat-new");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-created").is_some()
            && composer_ready(tree)
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| !previous.iter().any(|old| old.id == row.id))
    });
    let current = executor.block_on(handle.active_session()).unwrap().unwrap();
    let prior = previous.iter().find(|row| row.id == source).unwrap();
    assert_eq!(
        current.metadata["characterId"],
        prior.metadata["characterId"]
    );
    assert_eq!(
        executor.block_on(handle.sessions()).unwrap().len(),
        previous.len() + 1
    );
    assert!(editor(&rt).is_empty());
    assert!(
        executor
            .block_on(handle.history(&current.id))
            .unwrap()
            .is_empty()
    );
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&source)).unwrap() == "Draft in old conversation"
    });
}

#[test]
fn provider_failure_is_actionable_without_displaying_upstream_diagnostics_or_resending_user_text() {
    let (provider, mut inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "A question to keep");
    rt.click("send");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-thinking").is_some()
            && node(tree, "stop").is_some()
            && node(tree, "send").is_none()
    });
    let input = inputs.remove(0);
    input
        .send(Err(LlmError::Provider(
            "private-provider-diagnostic-secret".into(),
        )))
        .unwrap();
    drop(input);
    wait_for(&mut rt, |tree| node(tree, "chat-reply-error").is_some());
    let tree = rt.accessibility_json();
    assert!(!text_in(&tree, "private-provider-diagnostic-secret"));
    assert!(node(&tree, "chat-retry-reply").is_some());
    assert!(node(&tree, "send").is_some());
    assert!(node(&tree, "stop").is_none());
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|message| message.role == "user")
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>(),
        ["A question to keep"]
    );
    assert!(history.iter().all(|message| message.role != "assistant"));
}

#[test]
fn more_than_sixty_four_deltas_and_repeated_refreshes_show_one_complete_tail_without_markers() {
    let (provider, mut inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider));
    rt.click("composer");
    type_text(&mut rt, "Hello there");
    rt.click("send");
    let input = inputs.remove(0);
    for _ in 0..80 {
        input.send(Ok(ChatChunk::text("a"))).unwrap();
    }
    input.send(Ok(ChatChunk::text("<|ACTOR:emotion:"))).unwrap();
    input.send(Ok(ChatChunk::text("happy|>TAIL"))).unwrap();
    input.send(Ok(ChatChunk::finish("stop"))).unwrap();
    drop(input);
    wait_for(&mut rt, |tree| {
        node(tree, "send").is_some() && text_in(tree, "TAIL")
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    let assistant = history.iter().find(|row| row.role == "assistant").unwrap();
    assert_eq!(
        history.iter().filter(|row| row.role == "assistant").count(),
        1
    );
    let expected = format!("{}TAIL", "a".repeat(80));
    assert!(text_in(&rt.accessibility_json(), &expected));
    assert!(!text_in(&rt.accessibility_json(), "ACTOR:emotion"));
    for _ in 0..3 {
        rt.update(|state, _| state.refresh());
        rt.frame(DT);
    }
    assert!(
        node(
            &rt.accessibility_json(),
            &format!("message-{}", assistant.id)
        )
        .is_some()
    );
    assert_eq!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .iter()
            .filter(|row| row.role == "assistant")
            .count(),
        1
    );
}

#[test]
fn modified_enter_preserves_multiline_draft_then_plain_enter_persists_once_and_offers_setup() {
    let (_directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "one");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Default::default()
        },
    });
    type_text(&mut rt, "two");
    assert_eq!(editor(&rt), "one\ntwo");
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&session)).unwrap() == "one\ntwo"
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert!(editor(&rt).contains("one\ntwo"));
    rt.key(KeyEvent::from(Key::Enter));
    wait_for(&mut rt, |tree| node(tree, "chat-provider-setup").is_some());
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|message| (message.role.as_str(), message.content.as_str()))
            .collect::<Vec<_>>(),
        [("user", "one\ntwo\n")]
    );
    assert_eq!(editor(&rt), "");
    wait_for(&mut rt, |_| {
        executor
            .block_on(handle.draft(&session))
            .unwrap()
            .is_empty()
    });
    executor.block_on(handle.flush_drafts()).unwrap();
    assert!(node(&rt.accessibility_json(), "stop").is_none());
    assert!(
        node(&rt.accessibility_json(), "composer")
            .unwrap()
            .get("states")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .any(|value| value.as_str() == Some("focused"))
    );
    rt.key(KeyEvent::from(Key::Up));
    rt.frame(DT);
    assert_eq!(editor(&rt), "one\ntwo\n");
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(DT);
    assert_eq!(editor(&rt), "");
}

fn send_key_ready(tree: &Value, label: &str) -> bool {
    node(tree, "chat-send-key")
        .and_then(|button| button.get("description"))
        .and_then(Value::as_str)
        == Some(label)
        && !is_disabled(tree, "chat-send-key")
}

#[test]
fn send_key_keyboard_escape_keeps_the_draft_then_ctrl_enter_alone_sends_hello_once() {
    let (directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    wait_for(&mut rt, |tree| {
        send_key_ready(tree, "Enter")
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.id == session)
    });
    let db = chat_db(&directory);
    db.execute_batch(
        "CREATE TABLE shortcut_writes (n INTEGER);
         CREATE TRIGGER shortcut_insert AFTER INSERT ON settings WHEN new.key='settings/chat'
         BEGIN INSERT INTO shortcut_writes VALUES(1); END;
         CREATE TRIGGER shortcut_update AFTER UPDATE ON settings WHEN new.key='settings/chat'
         BEGIN INSERT INTO shortcut_writes VALUES(1); END;",
    )
    .unwrap();
    let writes = || {
        db.query_row("SELECT count(*) FROM shortcut_writes", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let mut expected = executor.block_on(handle.chat_preferences()).unwrap();
    rt.click("composer");
    type_text(&mut rt, "hello");
    rt.click("chat-send-key");
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-enter", "checked")
    });
    rt.click("chat-send-key-enter");
    wait_for(&mut rt, |tree| has_state(tree, "composer", "focused"));
    rt.update(|_, tx| tx.focus("chat-send-key", true));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-enter", "focused")
    });
    let tree = rt.accessibility_json();
    for (key, label, state) in [
        ("chat-send-key-enter", "Enter", "checked"),
        ("chat-send-key-ctrl", "Ctrl + Enter", "unchecked"),
        ("chat-send-key-double", "Double Enter", "unchecked"),
    ] {
        let item = node(&tree, key).unwrap();
        assert_eq!(
            item.get("role").and_then(Value::as_str),
            Some("menu-item-radio")
        );
        assert_eq!(item.get("name").and_then(Value::as_str), Some(label));
        assert!(has_state(&tree, key, state));
    }
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let [x, y, w, _] = rect("chat-send-key");
    let [mx, my, mw, mh] = rect("chat-send-key-menu");
    assert!(mw >= 180. && (mx + mw - x - w).abs() <= 1.);
    assert!((my + mh + 8. - y).abs() <= 1.);
    rt.key(Key::Down.into());
    rt.frame(DT);
    rt.key(Key::Escape.into());
    wait_for(&mut rt, |tree| has_state(tree, "chat-send-key", "focused"));
    assert!(node(&rt.accessibility_json(), "chat-send-key-menu").is_none());
    assert_eq!(editor(&rt), "hello");
    assert_eq!(writes(), 0);

    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-enter", "focused")
    });
    rt.key(Key::Down.into());
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-ctrl", "focused")
    });
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| send_key_ready(tree, "Ctrl + Enter"));
    expected.send_mode = ChatSendMode::CtrlEnter;
    assert_eq!(
        executor.block_on(handle.chat_preferences()).unwrap(),
        expected
    );
    assert_eq!(writes(), 1);
    assert_eq!(editor(&rt), "hello");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    rt.click("composer");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer").is_empty() && node(tree, "chat-provider-setup").is_some()
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        (history[0].role.as_str(), history[0].content.as_str()),
        ("user", "hello")
    );
    rt.set_viewport((900., 1200.), 1.);
    rt.update(|s, _| s.navigate(Screen::Settings));
    rt.frame(DT);
    rt.update(|_, tx| tx.scroll_into_view("settings-route-chat-preferences"));
    rt.frame(DT);
    rt.click("settings-route-chat-preferences");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-stream-idle-timeout-ms").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(has_state(&tree, "chat-send-ctrl-enter", "selected"));
    assert!(has_state(&tree, "chat-suggest-disabled", "selected"));
    assert_eq!(
        field_value(&tree, "chat-stream-idle-timeout-ms"),
        expected.stream_idle_timeout_ms.to_string()
    );
}

#[test]
fn send_key_held_choice_cannot_overwrite_a_new_shortcut() {
    let (_directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    wait_for(&mut rt, |tree| send_key_ready(tree, "Enter"));
    rt.click("composer");
    type_text(&mut rt, "held draft");
    rt.click("chat-send-key");
    wait_for(&mut rt, |tree| node(tree, "chat-send-key-ctrl").is_some());
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("chat-send-key-ctrl").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    executor
        .block_on(handle.update::<ChatSettings>(|p| p.send_mode = ChatSendMode::DoubleEnter))
        .unwrap();
    wait_for(&mut rt, |tree| {
        send_key_ready(tree, "Double Enter") && node(tree, "chat-send-key-menu").is_none()
    });
    rt.update(|_, tx| tx.focus("chat-send-key", true));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-double", "checked")
    });
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("chat-send-key-ctrl"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    rt.settle_all();
    rt.frame(DT);
    assert!(has_state(
        &rt.accessibility_json(),
        "chat-send-key-double",
        "checked"
    ));
    assert_eq!(
        executor
            .block_on(handle.chat_preferences())
            .unwrap()
            .send_mode,
        ChatSendMode::DoubleEnter
    );
    rt.click("chat-send-key-ctrl");
    wait_for(&mut rt, |tree| send_key_ready(tree, "Ctrl + Enter"));
    assert_eq!(editor(&rt), "held draft");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        executor
            .block_on(handle.chat_preferences())
            .unwrap()
            .send_mode,
        ChatSendMode::CtrlEnter
    );
}

#[test]
fn send_key_reflows_on_desktop_and_suggestions_still_win_a_matching_binding() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_with_provider(ChatSendMode::CtrlEnter, Some(provider.clone()));
    executor
        .block_on(handle.update::<ChatSettings>(|prefs| {
            prefs.suggest_mode = ChatSuggestMode::DoubleEnter;
            prefs.stream_idle_timeout_ms = 42_000;
        }))
        .unwrap();
    rt.set_viewport((510., 850.), 1.);
    wait_for(&mut rt, |tree| {
        send_key_ready(tree, "Ctrl + Enter")
            && node(tree, "chat-add")
                .and_then(|n| n.get("description"))
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("Press Enter twice"))
    });
    let tree = rt.accessibility_json();
    assert!(is_disabled(&tree, "send"));
    assert!(node(&tree, "chat-send-key-hint").is_none());
    rt.click("chat-send-key");
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-ctrl", "checked")
    });
    rt.click("chat-send-key-double");
    wait_for(&mut rt, |tree| send_key_ready(tree, "Double Enter"));
    let tree = rt.accessibility_json();
    let hint = node(&tree, "chat-send-key-hint").unwrap();
    assert_eq!(hint.get("role").and_then(Value::as_str), Some("status"));
    assert!(text_in(hint, "Suggestions take priority"));
    assert!(text_in(hint, "Use the Send button"));
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    for key in ["chat-add", "chat-mic", "chat-send-key", "send"] {
        let button = elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap();
        let [x, y, w, h] = button.visible;
        assert!(x >= 0. && y >= 0. && w >= 48. && h >= 48., "{key} clipped");
        assert!(x + w <= 510.5 && y + h <= 850.5, "{key} outside desktop");
    }
    let prefs = executor.block_on(handle.chat_preferences()).unwrap();
    assert_eq!(prefs.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(prefs.stream_idle_timeout_ms, 42_000);
    rt.click("composer");
    type_text(&mut rt, "seed");
    rt.key(Key::Enter.into());
    rt.key(Key::Enter.into());
    wait_for(&mut rt, |tree| node(tree, "chat-suggestions").is_some());
    assert_eq!(editor(&rt), "seed\n");
    inputs[0]
        .send(Ok(ChatChunk::text(
            r#"{"options":[{"title":"Ask","message":"Can we talk?"}]}"#,
        )))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    assert_eq!(editor(&rt), "seed\n");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].messages[0].content.contains("seed"));
    drop(requests);
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn send_key_conflict_preserves_both_the_saved_choice_and_the_rejected_draft() {
    let (directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    wait_for(&mut rt, |tree| send_key_ready(tree, "Enter"));
    rt.click("composer");
    type_text(&mut rt, "untouched");
    rt.click("chat-send-key");
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-key-enter", "checked")
    });
    chat_db(&directory).execute(
        "UPDATE settings SET value=json_set(value, '$.sendMode', 'double-enter') WHERE key='settings/chat'",
        [],
    ).unwrap();
    rt.click("chat-send-key-ctrl");
    wait_for(&mut rt, |tree| node(tree, "chat-send-key-error").is_some());
    assert!(is_disabled(&rt.accessibility_json(), "chat-send-key"));
    assert_eq!(editor(&rt), "untouched");
    assert_eq!(
        executor
            .block_on(handle.chat_preferences())
            .unwrap()
            .send_mode,
        ChatSendMode::DoubleEnter
    );
    rt.click("chat-send-key-review");
    wait_for(&mut rt, |tree| node(tree, "chat-stale").is_some());
    assert!(has_state(
        &rt.accessibility_json(),
        "chat-send-ctrl-enter",
        "selected"
    ));
    rt.update(|_, tx| tx.scroll_into_view("chat-reload"));
    rt.frame(DT);
    rt.click("chat-reload");
    wait_for(&mut rt, |tree| {
        has_state(tree, "chat-send-double-enter", "selected")
    });
    rt.click("settings-back");
    wait_for(&mut rt, |tree| send_key_ready(tree, "Double Enter"));
    assert_eq!(editor(&rt), "untouched");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn send_key_write_failure_stays_recoverable_on_quit() {
    let (directory, executor, mut rt, handle, _, _) = fixture(ChatSendMode::Enter);
    wait_for(&mut rt, |tree| send_key_ready(tree, "Enter"));
    let db = chat_db(&directory);
    db.execute_batch(
        "CREATE TRIGGER reject_insert BEFORE INSERT ON settings WHEN new.key='settings/chat'
         BEGIN SELECT RAISE(ABORT,'private write failure'); END;
         CREATE TRIGGER reject_update BEFORE UPDATE ON settings WHEN new.key='settings/chat'
         BEGIN SELECT RAISE(ABORT,'private write failure'); END;",
    )
    .unwrap();
    rt.click("composer");
    type_text(&mut rt, "still composing");
    rt.click("chat-send-key");
    wait_for(&mut rt, |tree| node(tree, "chat-send-key-double").is_some());
    rt.click("chat-send-key-double");
    wait_for(&mut rt, |tree| node(tree, "chat-send-key-error").is_some());
    let tree = rt.accessibility_json();
    assert!(!text_in(&tree, "private write failure"));
    assert!(is_disabled(&tree, "chat-send-key"));
    assert_eq!(editor(&rt), "still composing");
    assert_eq!(
        executor
            .block_on(handle.chat_preferences())
            .unwrap()
            .send_mode,
        ChatSendMode::Enter
    );
    db.execute_batch("DROP TRIGGER reject_insert; DROP TRIGGER reject_update;")
        .unwrap();
    rt.request_quit(rune::QuitReason::User);
    wait_for(&mut rt, |tree| node(tree, "chat-save-error").is_some());
    assert!(has_state(
        &rt.accessibility_json(),
        "chat-send-double-enter",
        "selected"
    ));
    rt.update(|_, tx| tx.scroll_into_view("chat-save"));
    rt.frame(DT);
    rt.click("chat-save");
    wait_for(&mut rt, |tree| node(tree, "chat-saved").is_some());
    assert_eq!(
        executor
            .block_on(handle.chat_preferences())
            .unwrap()
            .send_mode,
        ChatSendMode::DoubleEnter
    );
}

#[test]
fn ctrl_enter_keeps_plain_enter_local_and_sends_original_text() {
    let (_directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::CtrlEnter);
    rt.click("composer");
    type_text(&mut rt, "first line");
    rt.key(KeyEvent::from(Key::Enter));
    type_text(&mut rt, "second line");
    assert_eq!(editor(&rt), "first line\nsecond line");
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    wait_for(&mut rt, |tree| node(tree, "chat-provider-setup").is_some());
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "first line\nsecond line");
    assert_eq!(
        executor
            .block_on(handle.settings::<ChatSettings>())
            .unwrap()
            .send_mode,
        ChatSendMode::CtrlEnter
    );
}

#[test]
fn switching_sessions_during_a_pending_save_preserves_both_drafts() {
    let (_directory, executor, mut rt, handle, first, second) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "alpha draft");
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer").is_empty() && composer_ready(tree)
    });
    rt.click("composer");
    type_text(&mut rt, "beta draft");
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer") == "alpha draft" && composer_ready(tree)
    });
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer") == "beta draft" && composer_ready(tree)
    });
    wait_for(&mut rt, |_| {
        executor.block_on(handle.draft(&first)).unwrap() == "alpha draft"
            && executor.block_on(handle.draft(&second)).unwrap() == "beta draft"
    });
    executor.block_on(handle.flush_drafts()).unwrap();
    assert_eq!(
        executor.block_on(handle.draft(&first)).unwrap(),
        "alpha draft"
    );
    assert_eq!(
        executor.block_on(handle.draft(&second)).unwrap(),
        "beta draft"
    );
}

struct DescribeProvider {
    requests: Mutex<Vec<ChatRequest>>,
    outcome: Result<&'static str, &'static str>,
}

#[async_trait::async_trait]
impl ChatProvider for DescribeProvider {
    fn id(&self) -> &str {
        "describe"
    }
    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(Vec::new())
    }
    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.requests.lock().unwrap().push(request);
        match self.outcome {
            Ok(text) => Ok(Box::pin(futures_util::stream::iter([
                Ok(ChatChunk::text(text)),
                Ok(ChatChunk::finish("stop")),
            ]))),
            Err(message) => Err(LlmError::Provider(message.into())),
        }
    }
}

#[test]
fn describe_image_shows_caption_without_touching_the_draft_or_history() {
    let provider = Arc::new(DescribeProvider {
        requests: Mutex::new(Vec::new()),
        outcome: Ok("a red square on white"),
    });
    let (_directory, executor, mut rt, handle, id, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    executor
        .block_on(
            handle.update::<anima_core::settings::VisionSettings>(|vision| {
                vision.active_provider = "openai-compatible".into();
                vision.active_model = "controlled".into();
            }),
        )
        .unwrap();
    rt.click("composer");
    type_text(&mut rt, "keep my draft");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("swatch.png", tiny_png(RED))],
    );
    rt.click("chat-image-describe-0");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-image-description").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "a red square on white"));
    assert_eq!(editor(&rt), "keep my draft");
    assert!(node(&tree, "chat-image-0").is_some());
    assert!(executor.block_on(handle.history(&id)).unwrap().is_empty());
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].messages[0].images.len(), 1);
    assert_eq!(requests[0].model, "controlled");
}

#[test]
fn describe_image_failure_shows_safe_text_and_keeps_the_selected_image() {
    let provider = Arc::new(DescribeProvider {
        requests: Mutex::new(Vec::new()),
        outcome: Err("sk-live-secret rejected the request"),
    });
    let (_directory, executor, mut rt, handle, id, _) =
        fixture_with_provider(ChatSendMode::Enter, Some(provider.clone()));
    executor
        .block_on(
            handle.update::<anima_core::settings::VisionSettings>(|vision| {
                vision.active_provider = "openai-compatible".into();
                vision.active_model = "controlled".into();
            }),
        )
        .unwrap();
    rt.click("composer");
    type_text(&mut rt, "keep my draft");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("swatch.png", tiny_png(RED))],
    );
    rt.click("chat-image-describe-0");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-image-describe-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(text_in(&tree, "Could not describe this image. Try again."));
    assert!(!text_in(&tree, "sk-live-secret"));
    assert_eq!(editor(&rt), "keep my draft");
    assert!(node(&tree, "chat-image-0").is_some());
    assert!(node(&tree, "chat-image-description").is_none());
    assert!(executor.block_on(handle.history(&id)).unwrap().is_empty());
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn tiny_png(color: [u8; 4]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn pick_chat_images(rt: &mut Runtime<State>, files: Vec<FileHandle>) {
    choose_add(rt, "chat-add-image");
    rt.resolve_file_dialog_handles(Some(files)).unwrap();
    wait_for(rt, |tree| {
        node(tree, "chat-image-0").is_some() && node(tree, "chat-image-loading").is_none()
    });
}

#[track_caller]
fn assert_preview(rt: &mut Runtime<State>, slot: usize, name: &str, color: [u8; 4]) {
    let key = format!("chat-image-preview-{slot}");
    let frame = rt.frame_snapshot(0.).snapshot;
    let elements = rt.elements();
    let (index, preview) = elements
        .iter()
        .enumerate()
        .find(|(_, el)| !el.exiting && el.key.as_ref() == Some(&key))
        .unwrap_or_else(|| panic!("missing preview for {name} in slot {slot}"));
    assert_eq!(preview.role, "img");
    assert_eq!(preview.accessible_name.as_deref(), Some(name));
    assert!(preview.visible[2] > 0. && preview.visible[3] > 0.);
    assert!(
        frame.commands.iter().any(|command| matches!(command,
            PaintCommand::Image { element_index: Some(i), rgba8, .. }
                if *i == index && rgba8.starts_with(&color)
        )),
        "{name} did not paint its picked pixels"
    );
}

// Standard base64 of solid 2×2 RGBA PNGs: two filter-0 scanlines of RED or BLUE,
// zlib-compressed into IDAT. JSONL needs the stored bytes, not picker thumbnails.
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+WdZbrcAAAAASUVORK5CYII=";
const BLUE_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEElEQVR4nGNgYPj/H4KhDAA/0gf5tBJPzQAAAABJRU5ErkJggg==";
const PHOTO: &str = "chat-image-open-0-photo";
const VIEWER: &str = "chat-image-preview";

async fn import_saved_images(
    handle: &anima_runtime::RuntimeHandle,
    session: &str,
    caption: &str,
    images: &[&str],
    tail: &str,
) {
    let mut row = handle.session(session).await.unwrap().unwrap();
    row.updated_at += 1;
    let files: Vec<_> = images
        .iter()
        .map(|data| serde_json::json!({"fileName":"twin.png", "mimeType":"image/png", "data":data}))
        .collect();
    let mut source = format!(
        "{}\n{}",
        serde_json::json!({"type":"session", "session":row}),
        serde_json::json!({"type":"message", "message":{
            "id":"photo", "session_id":session, "role":"user", "content":caption,
            "created_at":1, "metadata":{"attachments":files}
        }})
    );
    if !tail.is_empty() {
        source.push('\n');
        source.push_str(
            &serde_json::json!({"type":"message", "message":{
                "id":"tail", "session_id":session, "role":"assistant", "content":tail,
                "created_at":2, "metadata":{}
            }})
            .to_string(),
        );
    }
    handle.import_session(source.into_bytes()).await.unwrap();
}

#[track_caller]
fn open_saved_image(
    rt: &mut Runtime<State>,
    key: &'static str,
    ordinal: &str,
    color: Option<[u8; 4]>,
) -> f32 {
    reveal_phone_action(rt, key);
    let top = {
        let elements = rt.elements();
        let opener = phone_element(&elements, key);
        assert_eq!(opener.role, "button");
        assert_eq!(
            opener.accessible_name.as_deref(),
            Some(format!("View image: twin.png, {ordinal}").as_str())
        );
        opener.rect[1]
    };
    rt.click(key);
    wait_for(rt, |tree| {
        node(tree, "chat-image-content").is_some() || node(tree, "chat-image-unavailable").is_some()
    });
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let modal = phone_element(&elements, VIEWER);
    assert_eq!(modal.role, "dialog");
    assert_eq!(modal.accessible_name.as_deref(), Some("Image preview"));
    let close = phone_element(&elements, "chat-image-close");
    assert!(close.visible[2] >= 48. && close.visible[3] >= 48. && !close.text_cut);
    assert!(rt.find("chat-image-close").is_some());
    if let Some(expected) = color {
        let image = phone_element(&elements, "chat-image-content");
        assert_eq!(image.role, "img");
        assert_eq!(image.accessible_name.as_deref(), Some("twin.png"));
        assert!(image.visible[2] > 0. && image.visible[3] > 0.);
        for (visible, raw) in image.visible.into_iter().zip(image.rect) {
            assert!((visible - raw).abs() < 0.5, "clipped preview");
        }
        rt.capture_subtree_pixels("chat-image-content")
            .unwrap()
            .with_rgba(|w, h, pixels| {
                let center = ((h / 2 * w + w / 2) * 4) as usize;
                assert_eq!(&pixels[center..center + 4], &expected, "{key}");
            })
            .unwrap();
    } else {
        let tree = rt.accessibility_json();
        assert!(text_in(
            node(&tree, "chat-image-unavailable").unwrap(),
            "This image is unavailable."
        ));
        assert!(node(&tree, "chat-image-content").is_none() && !text_in(&tree, "private-asset"));
    }
    top
}

#[test]
fn saved_image_preview_desktop_preserves_reader_and_selects_duplicate_names() {
    let (_root, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    executor.block_on(import_saved_images(
        &handle,
        &session,
        "Photographs",
        &[RED_PNG, "airi-asset://private-asset", BLUE_PNG],
        &"A later paragraph.\n\n".repeat(24),
    ));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, "message-tail").is_some()
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    rt.click("composer");
    type_text(&mut rt, "An unsent thought");
    rt.settle_all();
    rt.frame(0.);
    let [x, y, w, h] = phone_element(&rt.elements(), &format!("chat-history-{session}")).rect;
    rt.wheel(x + w * 0.5, y + h * 0.5, 4096.);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-latest").is_some() && node(tree, "message-photo").is_some()
    });
    for (key, ordinal, color, dismiss) in [
        (PHOTO, "1 of 3", Some(RED), None),
        (
            "chat-image-open-2-photo",
            "3 of 3",
            Some(BLUE),
            Some(Key::Escape),
        ),
        (
            "chat-image-open-1-photo",
            "2 of 3",
            None,
            Some(Key::BrowserBack),
        ),
    ] {
        let before = open_saved_image(&mut rt, key, ordinal, color);
        let keyboard = dismiss.is_some();
        if let Some(dismiss) = dismiss {
            rt.key(dismiss.into());
        } else {
            capture::save(&mut rt, "ANIMA_CQ_CAPTURE_DIR", VIEWER, "cq1-desktop");
            rt.click("chat-image-close");
        }
        wait_for(&mut rt, |tree| {
            node(tree, VIEWER).is_none() && node(tree, "chat-latest").is_some()
        });
        rt.settle_all();
        rt.frame(0.);
        let elements = rt.elements();
        let opener = phone_element(&elements, key);
        assert!(
            (opener.rect[1] - before).abs() < 1.,
            "reader moved after dismissal"
        );
        if keyboard {
            assert!(opener.focused, "keyboard focus did not return to {key}");
        }
        assert_eq!(editor(&rt), "An unsent thought");
    }
    assert_eq!(
        executor.block_on(handle.history(&session)).unwrap(),
        history
    );
}

#[test]
fn saved_image_preview_phone_back_and_replacement_retire_prior_pixels() {
    let (_root, executor, mut rt, handle, session, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((390., 844.), 1.);
    rt.set_safe_area([47., 0., 34., 0.]);
    let replace = |rt: &mut Runtime<State>, caption: &str, png: &str| {
        executor.block_on(import_saved_images(&handle, &session, caption, &[png], ""));
        wait_for(rt, |tree| {
            node(tree, VIEWER).is_none() && text_in(tree, caption) && composer_ready(tree)
        });
    };
    replace(&mut rt, "Visit A", RED_PNG);
    rt.click("composer");
    type_text(&mut rt, "Still here");
    open_saved_image(&mut rt, PHOTO, "1 of 1", Some(RED));
    assert!(rt.back_gesture(rune::BackGestureEvent::Cancelled));
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "chat-image-content").is_some());
    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
    wait_for(&mut rt, |tree| {
        node(tree, VIEWER).is_none() && node(tree, PHOTO).is_some()
    });
    assert_eq!(editor(&rt), "Still here");

    open_saved_image(&mut rt, PHOTO, "1 of 1", Some(RED));
    replace(&mut rt, "Visit B", BLUE_PNG);
    open_saved_image(&mut rt, PHOTO, "1 of 1", Some(BLUE));
    capture::save(&mut rt, "ANIMA_CQ_CAPTURE_DIR", VIEWER, "cq1-phone");
    rt.click("chat-image-close");
    wait_for(&mut rt, |tree| {
        node(tree, VIEWER).is_none() && node(tree, PHOTO).is_some()
    });
    reveal_phone_action(&mut rt, PHOTO);
    let (x, y) = rt.find(PHOTO).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    replace(&mut rt, "Visit C", RED_PNG);
    reveal_phone_action(&mut rt, PHOTO);
    assert_eq!(rt.find(PHOTO), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), VIEWER).is_none());
    assert_eq!(editor(&rt), "Still here");
    open_saved_image(&mut rt, PHOTO, "1 of 1", Some(RED));
}

fn ten_line_phone_draft(rt: &mut Runtime<State>) -> String {
    type_text(rt, "keep this");
    for _ in 0..9 {
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Default::default()
            },
        });
    }
    type_text(rt, "draft");
    let draft = editor(rt);
    assert_eq!(draft, format!("keep this{}draft", "\n".repeat(9)));
    draft
}

#[track_caller]
fn reveal_phone_action(rt: &mut Runtime<State>, key: &'static str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    let elements = rt.elements();
    let button = elements
        .iter()
        .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
        .unwrap();
    assert!(
        button.visible[2] >= 48.0 && button.visible[3] >= 48.0,
        "{key} cannot be revealed: {:?}",
        button.visible
    );
    for (visible, raw) in button.visible.into_iter().zip(button.rect) {
        assert!((visible - raw).abs() < 0.5, "{key} clipped after scrolling");
    }
}

#[track_caller]
fn phone_element<'a>(elements: &'a [rune::ElementInfo], key: &str) -> &'a rune::ElementInfo {
    elements
        .iter()
        .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

#[test]
fn phone_empty_history_fits_above_images_and_image_only_swipes_never_quote_or_focus() {
    let (_directory, executor, mut rt, handle, session, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((390.0, 844.0), 1.0);
    rt.set_safe_area([47.0, 0.0, 34.0, 0.0]);
    rt.set_keyboard_inset(300.0);
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, "chat-provider-nudge").is_some()
    });
    rt.click("composer");
    pick_chat_images(
        &mut rt,
        vec![
            FileHandle::from_bytes("first.png", tiny_png(RED)),
            FileHandle::from_bytes("kept.png", tiny_png(BLUE)),
        ],
    );
    for slot in [1, 0] {
        if slot == 0 {
            rt.click("chat-image-remove-0");
        }
        rt.settle_all();
        rt.frame(0.0);
        assert_preview(&mut rt, slot, "kept.png", BLUE);
        let elements = rt.elements();
        let empty = phone_element(&elements, "chat-empty");
        for label in ["Mira", "Say what's on your mind"] {
            let line = elements
                .iter()
                .find(|el| {
                    el.path.starts_with(&empty.path)
                        && el
                            .text
                            .as_deref()
                            .is_some_and(|text| text.starts_with(label))
                })
                .unwrap();
            assert!(line.rect[3] > 0.0 && !line.text_cut);
            assert!(
                (line.visible[3] - line.rect[3]).abs() < 0.5,
                "clipped {label}"
            );
        }
        assert!(phone_element(&elements, "chat-provider-nudge-open-settings").visible[3] >= 48.0);
        let editor = phone_element(&elements, "composer");
        assert!(editor.focused && editor.border_color.is_none());
        assert!(
            phone_element(&elements, "chat-input")
                .border_color
                .is_some()
        );
    }

    rt.set_keyboard_inset(0.0);
    rt.frame(DT);
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "chat-provider-setup").is_some());
    let image = executor
        .block_on(handle.history(&session))
        .unwrap()
        .remove(0);
    assert_eq!(image.content, "");
    let image_key = format!("message-{}", image.id);
    wait_for(&mut rt, |tree| {
        node(tree, &image_key).is_some() && node(tree, "chat-attachments").is_none()
    });
    let tree = rt.accessibility_json();
    let row = node(&tree, &image_key).unwrap();
    let elements = rt.elements();
    let attachment = phone_element(&elements, &format!("message-{}-image-0", image.id));
    assert_eq!(attachment.text.as_deref(), Some("kept.png"));
    assert!(attachment.visible[2] > 0.0 && attachment.visible[3] > 0.0);
    assert!(node(row, &format!("chat-copy-{}", image.id)).is_none());
    assert!(node(row, &format!("reply-{}", image.id)).is_none());
    assert!(node(row, &format!("chat-fork-{}", image.id)).is_some());
    assert!(node(row, &format!("chat-delete-open-{}", image.id)).is_some());

    let swipe = |rt: &mut Runtime<State>, id: &str, dx: f32| {
        rt.settle_all();
        rt.frame(0.0);
        let elements = rt.elements();
        let [x, y, w, h] = phone_element(&elements, &format!("message-{id}")).visible;
        assert!(w > 160.0 && h > 0.0);
        // Start in the bubble's side padding, outside selectable text and buttons.
        let (x, y) = (if dx < 0.0 { x + w - 8.0 } else { x + 8.0 }, y + h * 0.5);
        rt.touch(1, rune::TouchPhase::Started, x, y, 1.0);
        rt.touch(1, rune::TouchPhase::Moved, x + dx, y, 1.05);
        rt.touch(1, rune::TouchPhase::Ended, x + dx, y, 1.1);
        rt.frame(DT);
    };
    rt.click("composer");
    type_text(&mut rt, "Keep this draft");
    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(!phone_element(&rt.elements(), "composer").focused);
    swipe(&mut rt, &image.id, -80.0);
    assert_eq!(editor(&rt), "Keep this draft");
    assert!(rt.find("chat-reply-preview").is_none());
    assert!(!phone_element(&rt.elements(), "composer").focused);
    swipe(&mut rt, &image.id, 80.0);
    assert!(rt.find("mobile-contacts").is_some());
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    assert!(rt.find("mobile-contacts").is_none());
    assert_eq!(editor(&rt), "Keep this draft");

    rt.click("send");
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer").is_empty()
            && text_in(tree, "Keep this draft")
            && node(tree, "chat-provider-setup").is_some()
    });
    let text = executor
        .block_on(handle.history(&session))
        .unwrap()
        .pop()
        .unwrap();
    swipe(&mut rt, &text.id, -80.0);
    assert_eq!(editor(&rt), "> Keep this draft\n\n");
    assert!(rt.find("chat-reply-preview").is_some());
    assert!(phone_element(&rt.elements(), "composer").focused);
}

#[test]
fn phone_follows_first_reply_but_respects_a_reader_until_latest_is_pressed() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, _executor, mut rt, _handle, session, _) =
        fixture_scene("phone", ChatSendMode::Enter, Some(provider));
    rt.set_viewport((390.0, 844.0), 1.0);
    wait_for(&mut rt, |tree| {
        node(tree, "chat-empty").is_some() && composer_ready(tree)
    });
    rt.click("composer");
    type_text(&mut rt, "Read from here");
    rt.click("send");
    let reply = format!("{}First tail", "A paragraph.\n\n".repeat(24));
    inputs[0].send(Ok(ChatChunk::text(reply))).unwrap();
    wait_for(&mut rt, |tree| {
        text_in(tree, "First tail") && node(tree, "chat-fork").is_some()
    });
    let visible = |rt: &Runtime<State>, label: &str| {
        rt.elements()
            .iter()
            .any(|el| !el.exiting && el.text.as_deref() == Some(label) && el.visible[3] > 0.0)
    };
    rt.settle_all();
    rt.frame(0.0);
    assert!(visible(&rt, "First tail"));
    assert!(!visible(&rt, "Read from here"));
    assert!(rt.find("chat-latest").is_none());
    let [x, y, w, h] = phone_element(&rt.elements(), &format!("chat-history-{session}")).rect;
    rt.wheel(x + w * 0.5, y + h * 0.5, 4096.0);
    wait_for(&mut rt, |tree| node(tree, "chat-latest").is_some());
    rt.settle_all();
    rt.frame(0.0);
    assert!(visible(&rt, "Read from here"));

    rt.set_keyboard_inset(160.0);
    rt.frame(DT);
    inputs[0].send(Ok(ChatChunk::text("\n\nNew tail"))).unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "send").is_some());
    rt.settle_all();
    rt.frame(0.0);
    assert!(visible(&rt, "Read from here"));
    assert!(!visible(&rt, "New tail"));
    rt.click("chat-latest");
    rt.settle_all();
    rt.frame(0.0);
    assert!(visible(&rt, "New tail"));
    assert!(rt.find("chat-latest").is_none());
}

#[test]
fn phone_composer_fits_soft_wrapped_text_at_double_scale_and_scrolls_to_the_caret() {
    let (_directory, _executor, mut rt, _handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((320., 740.), 1.);
    rt.set_system_text_scale(2.);
    rt.frame(0.);
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, "chat-provider-nudge").is_some()
    });
    rt.click("composer");
    let draft = "What can we see tonight?";
    type_text(&mut rt, draft);
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let field = phone_element(&elements, "composer");
    assert_eq!(field.text.as_deref(), Some(draft));
    let [width, height] = field.text_size.unwrap();
    let line = field.text_style.as_ref().unwrap().line_height;
    assert!(
        height > line,
        "expected wrapping: text height {height}, line {line}"
    );
    // The viewport may trim padding at either end as it follows the caret.
    // Check the actual text bounds, not the entire padded scroll document.
    let [x, y, w, h] = field.rect;
    let [left, top, right, bottom] = field.inset;
    let [vx, vy, vw, vh] = field.visible;
    let (tx, ty) = (x + left, y + top);
    assert!(
        tx >= vx - 0.5 && tx + width <= (vx + vw).min(x + w - right) + 0.5,
        "word clipped: text x={tx} width={width}, visible x={vx} width={vw}, inner width={}",
        w - left - right
    );
    assert!(
        ty >= vy - 0.5 && ty + height <= (vy + vh).min(y + h - bottom) + 0.5,
        "lines clipped: text y={ty} height={height}, visible y={vy} height={vh}, inner height={}",
        h - top - bottom
    );

    rt.set_keyboard_inset(300.);
    type_text(&mut rt, &" another question".repeat(8));
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let field = phone_element(&elements, "composer");
    let [_, y, _, h] = field.visible;
    let [_, cy, _, ch] = field.caret.expect("focused draft caret");
    let height = field.text_size.unwrap()[1];
    assert!(
        height > h,
        "expected scrolling: text height {height}, visible height {h}"
    );
    assert!(
        cy >= y - 0.5 && cy + ch <= y + h + 0.5,
        "caret y={cy} height={ch}, visible y={y} height={h}"
    );
    assert!(y + h <= 440.5, "editor y={y} height={h}, keyboard y=440");
    let send = phone_element(&elements, "send");
    assert!(
        send.visible[3] >= 48. && send.rect[1] + send.rect[3] <= 440.5,
        "send rect={:?}, visible={:?}, keyboard y=440",
        send.rect,
        send.visible
    );
}

#[test]
fn phone_image_strip_keeps_the_composer_above_the_keyboard() {
    let check = |rt: &mut Runtime<State>, extra: &[&str]| {
        rt.settle_all();
        rt.frame(0.0);
        let elements = rt.elements();
        let [left, top, width, height] = phone_element(&elements, "chat-composer").rect;
        let [_, strip_top, _, strip_height] = phone_element(&elements, "chat-attachments").rect;
        assert!(top + height <= 544.5, "composer extends under the keyboard");
        for key in ["chat-add", "chat-editor-viewport", "chat-mic", "send"]
            .into_iter()
            .chain(extra.iter().copied())
        {
            let target = phone_element(&elements, key);
            let [x, y, w, h] = target.rect;
            assert!(
                target.visible[2] >= 48.0 && target.visible[3] >= 48.0,
                "{key} lost its touch target: {:?}",
                target.visible
            );
            for (visible, raw) in target.visible.into_iter().zip(target.rect) {
                assert!((visible - raw).abs() < 0.5, "{key} clipped");
            }
            assert!(x >= left - 0.5 && x + w <= left + width + 0.5);
            assert!(y >= top - 0.5 && y + h <= top + height + 0.5);
            if !extra.contains(&key) {
                assert!(y >= strip_top + strip_height, "{key} overlaps the images");
            }
        }
        let field = phone_element(&elements, "composer");
        assert!(field.focused && field.visible[2] >= 48. && field.visible[3] >= 48.);
        let [_, y, _, h] = field.visible;
        let [_, cy, _, ch] = field.caret.expect("focused draft caret");
        assert!(cy >= y - 0.5 && cy + ch <= y + h + 0.5);
    };

    let (_directory, _executor, mut rt, _handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, None);
    rt.set_viewport((390.0, 844.0), 1.0);
    rt.set_safe_area([47.0, 0.0, 34.0, 0.0]);
    rt.set_keyboard_inset(300.0);
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && node(tree, "chat-provider-nudge").is_some()
    });
    rt.click("composer");
    let twin = || FileHandle::from_bytes("duo.png", tiny_png(RED));
    pick_chat_images(&mut rt, vec![twin(), twin()]);
    check(&mut rt, &["chat-image-remove-0", "chat-image-remove-1"]);
    let elements = rt.elements();
    assert!(phone_element(&elements, "chat-provider-nudge-open-settings").visible[3] >= 48.0);
    let labels = [0, 1].map(|slot| {
        assert_preview(&mut rt, slot, "duo.png", RED);
        let button = phone_element(&elements, &format!("chat-image-remove-{slot}"));
        let label = button.accessible_name.as_deref().unwrap();
        assert!(label.contains("Remove") && label.contains("duo.png"));
        label
    });
    assert_ne!(labels[0], labels[1]);

    let draft = ten_line_phone_draft(&mut rt);
    check(&mut rt, &["chat-image-remove-0", "chat-image-remove-1"]);
    let elements = rt.elements();
    let settings = phone_element(&elements, "chat-provider-nudge-open-settings");
    assert!(settings.visible[2] >= 48.0 && settings.visible[3] >= 48.0);
    assert_eq!(
        settings.visible, settings.rect,
        "nudge clipped by the multiline draft"
    );

    rt.set_viewport((320.0, 844.0), 1.0);
    rt.set_safe_area([47.0, 9.0, 34.0, 7.0]);
    rt.frame(DT);
    pick_chat_images(
        &mut rt,
        vec![
            FileHandle::from_bytes("bad.png", vec![1, 2, 3]),
            FileHandle::from_bytes("last.png", tiny_png(BLUE)),
        ],
    );
    assert_eq!(editor(&rt), draft);
    reveal_phone_action(&mut rt, "chat-provider-nudge-open-settings");
    assert!(phone_element(&rt.elements(), "chat-image-remove-3").visible[2] < 48.0);
    rt.update(|_, tx| tx.scroll_into_view("chat-image-3"));
    rt.frame(DT);
    check(&mut rt, &["chat-image-remove-3"]);
    assert_preview(&mut rt, 3, "last.png", BLUE);
    rt.click("chat-image-remove-3");
    rt.frame(DT);
    check(&mut rt, &["chat-image-remove-2"]);
    assert!(rt.find("chat-image-3").is_none());
    assert!(text_in(
        node(&rt.accessibility_json(), "chat-image-2").unwrap(),
        "bad.png"
    ));
    assert_eq!(editor(&rt), draft);
}

#[test]
fn phone_suggestion_wraps_long_text_and_scrolls_to_the_last_word_above_the_keyboard() {
    let (provider, inputs) = ControlledProvider::new(1);
    let (_directory, _executor, mut rt, _handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, Some(provider));
    rt.set_viewport((320., 844.), 1.);
    rt.set_keyboard_inset(300.);
    rt.set_system_text_scale(1.5);
    rt.frame(0.);
    wait_for(&mut rt, composer_ready);
    rt.click("composer");
    type_text(&mut rt, "my original draft");
    choose_add(&mut rt, "chat-suggest");
    let message = format!("{} meet at noon?", "WhatAboutLunch".repeat(60));
    inputs[0]
        .send(Ok(ChatChunk::text(format!(
            r#"{{"options":[{{"title":"Ask about lunch","message":"{message}"}}]}}"#
        ))))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-suggestion-0").is_some());
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let title = elements
        .iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some("Ask about lunch"))
        .unwrap();
    assert!(title.visible[3] > 0. && !title.text_cut);
    let choice = phone_element(&elements, "chat-suggestion-0");
    assert!(
        choice.rect[3] > choice.visible[3],
        "reply should require scrolling"
    );
    reveal_phone_action(&mut rt, "chat-suggestion-dismiss");
    let elements = rt.elements();
    let preview = elements
        .iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some(message.as_str()))
        .unwrap();
    let [x, y, w, h] = preview.rect;
    let [vx, vy, vw, vh] = preview.visible;
    assert!(!preview.text_cut && vh > 0.);
    assert!((vx - x).abs() < 0.5 && (vw - w).abs() < 0.5);
    assert!((vy + vh - y - h).abs() < 0.5, "last line must be visible");
    let dismiss = phone_element(&elements, "chat-suggestion-dismiss");
    assert!(y + h <= dismiss.rect[1]);
    assert!(elements.iter().any(|el| {
        !el.exiting
            && el.path.starts_with(&dismiss.path)
            && el.text.as_deref() == Some("Dismiss suggestions")
            && !el.text_cut
            && el.visible[2] >= el.rect[2] - 0.5
    }));
    assert!(phone_element(&elements, "send").visible[3] >= 48.);
    rt.click("chat-suggestion-dismiss");
    assert_eq!(editor(&rt), "my original draft");
}

#[test]
fn phone_suggestion_dismiss_is_reachable_with_images_and_a_multiline_draft() {
    let (provider, _inputs) = ControlledProvider::new(1);
    let (_directory, _executor, mut rt, _handle, _, _) =
        fixture_scene("phone", ChatSendMode::Enter, Some(provider));
    rt.set_viewport((320.0, 844.0), 1.0);
    rt.set_safe_area([47.0, 9.0, 34.0, 7.0]);
    rt.set_keyboard_inset(300.0);
    wait_for(&mut rt, composer_ready);
    rt.click("composer");
    pick_chat_images(
        &mut rt,
        (0..4)
            .map(|_| FileHandle::from_bytes("duo.png", tiny_png(RED)))
            .collect(),
    );
    let draft = ten_line_phone_draft(&mut rt);
    choose_add(&mut rt, "chat-suggest");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-suggestion-loading").is_some()
    });
    reveal_phone_action(&mut rt, "chat-suggestion-dismiss");
    rt.click("chat-suggestion-dismiss");
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "chat-suggestions").is_none());
    assert!(has_state(&tree, "composer", "focused"));
    assert_eq!(editor(&rt), draft);
    assert_preview(&mut rt, 0, "duo.png", RED);
}

#[test]
fn duplicate_image_removal_keeps_the_surviving_preview_and_sends_only_that_image() {
    let (_directory, executor, mut rt, handle, session, reference) = fixture(ChatSendMode::Enter);
    let bytes = tiny_png(RED);
    let image = || FileHandle::from_bytes("twin.png", bytes.clone());
    pick_chat_images(&mut rt, vec![image(), image()]);
    assert_preview(&mut rt, 0, "twin.png", RED);
    assert_preview(&mut rt, 1, "twin.png", RED);
    rt.click("chat-image-remove-0");
    assert_preview(&mut rt, 0, "twin.png", RED);
    assert!(rt.find("chat-image-1").is_none());
    assert_eq!(editor(&rt), "");
    assert!(!is_disabled(&rt.accessibility_json(), "send"));
    rt.click("send");
    wait_for(&mut rt, |tree| {
        node(tree, "chat-provider-setup").is_some() && node(tree, "chat-attachments").is_none()
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].role, "user");
    assert_eq!(history[0].content, "");
    let files = history[0].metadata["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["fileName"], "twin.png");
    assert_eq!(files[0]["mimeType"], "image/png");
    // Compare the stored bytes with the original PNG sent directly through the typed API,
    // bypassing the picker, thumbnail decoder and selection in an independent conversation.
    let expected = executor.block_on(async {
        handle
            .send(anima_types::ChatSendRequest {
                session_id: reference.clone(),
                content: String::new(),
                attachments: vec![anima_types::AttachmentDescriptor {
                    mime_type: "image/png".into(),
                    file_name: Some("twin.png".into()),
                    data: bytes.into(),
                    url: None,
                }],
                gen_ui: false,
                persona: None,
                tools_enabled: false,
                trigger_only: false,
                scene_hint: None,
            })
            .await
            .unwrap();
        handle.history(&reference).await.unwrap()
    });
    assert_eq!(
        history[0].metadata["attachments"],
        expected[0].metadata["attachments"]
    );
}

#[test]
fn an_undecodable_image_does_not_take_the_next_preview_or_change_the_selection() {
    let (_directory, _executor, mut rt, _handle, _, _) = fixture(ChatSendMode::Enter);
    pick_chat_images(
        &mut rt,
        vec![
            FileHandle::from_bytes("unreadable.png", vec![1, 2, 3]),
            FileHandle::from_bytes("real.png", tiny_png(BLUE)),
        ],
    );
    assert!(text_in(
        node(&rt.accessibility_json(), "chat-image-0").unwrap(),
        "unreadable.png"
    ));
    assert!(rt.find("chat-image-preview-0").is_none());
    assert_preview(&mut rt, 1, "real.png", BLUE);
    rt.click("composer");
    type_text(&mut rt, "keep me");
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    let selection = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("composer"))
            .unwrap()
            .edit_range
    };
    let selected = selection(&rt);
    assert!(matches!(selected, Some([0, 7] | [7, 0])));
    rt.click("chat-image-remove-0");
    assert_preview(&mut rt, 0, "real.png", BLUE);
    assert!(rt.find("chat-image-1").is_none());
    assert_eq!(editor(&rt), "keep me");
    assert_eq!(selection(&rt), selected);
}

fn hold_first_remove(rt: &mut Runtime<State>) -> (f32, f32) {
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("chat-image-remove-0").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    (x, y)
}

fn release_over_replacement(rt: &mut Runtime<State>, (x, y): (f32, f32)) {
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(rt.find("chat-image-remove-0"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
}

#[test]
fn held_remove_cannot_also_delete_the_image_shifted_into_the_first_slot() {
    let (_directory, executor, mut rt, handle, session, _) = fixture(ChatSendMode::Enter);
    pick_chat_images(
        &mut rt,
        vec![
            FileHandle::from_bytes("a.png", tiny_png(RED)),
            FileHandle::from_bytes("b.png", tiny_png(BLUE)),
        ],
    );
    assert_preview(&mut rt, 0, "a.png", RED);
    assert_preview(&mut rt, 1, "b.png", BLUE);
    let held = hold_first_remove(&mut rt);
    rt.update(|_, tx| tx.focus("chat-image-remove-0", true));
    rt.frame(DT);
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert!(rt.find("chat-image-1").is_none());
    assert_preview(&mut rt, 0, "b.png", BLUE);
    release_over_replacement(&mut rt, held);
    assert_preview(&mut rt, 0, "b.png", BLUE);
    assert!(!is_disabled(&rt.accessibility_json(), "send"));
    rt.click("chat-image-remove-0");
    rt.frame(DT);
    assert!(rt.find("chat-attachments").is_none());
    assert_eq!(editor(&rt), "");
    assert!(is_disabled(&rt.accessibility_json(), "send"));
    assert!(
        executor
            .block_on(handle.history(&session))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn held_remove_cannot_delete_the_same_slot_in_another_conversation() {
    let (_directory, _executor, mut rt, _handle, first, second) = fixture(ChatSendMode::Enter);
    replace_draft(&mut rt, "first draft");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("same.png", tiny_png(RED))],
    );
    rt.update(|s, _| s.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && field_value(tree, "composer").is_empty()
    });
    replace_draft(&mut rt, "second draft");
    pick_chat_images(
        &mut rt,
        vec![FileHandle::from_bytes("same.png", tiny_png(BLUE))],
    );
    assert_preview(&mut rt, 0, "same.png", BLUE);
    let held = hold_first_remove(&mut rt);
    rt.update(|s, _| s.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && field_value(tree, "composer") == "first draft"
    });
    assert_preview(&mut rt, 0, "same.png", RED);
    release_over_replacement(&mut rt, held);
    assert_preview(&mut rt, 0, "same.png", RED);
    rt.click("chat-image-remove-0");
    rt.frame(DT);
    assert!(rt.find("chat-attachments").is_none());
    assert_eq!(editor(&rt), "first draft");
    rt.update(|s, _| s.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        composer_ready(tree) && field_value(tree, "composer") == "second draft"
    });
    assert_preview(&mut rt, 0, "same.png", BLUE);
}

#[test]
fn picker_cancel_and_invalid_image_preserve_draft_then_attachment_stays_with_its_session() {
    let (_directory, executor, mut rt, handle, first, second) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "keep the selection");
    choose_add(&mut rt, "chat-add-image");
    rt.frame(DT);
    assert!(is_disabled(&rt.accessibility_json(), "send"));
    rt.click("composer");
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "stop").is_none());
    assert!(
        executor
            .block_on(handle.history(&first))
            .unwrap()
            .is_empty()
    );
    rt.resolve_file_dialog_handles(None).unwrap();
    rt.frame(DT);
    assert_eq!(editor(&rt), "keep the selection");
    assert!(!is_disabled(&rt.accessibility_json(), "send"));
    assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
    choose_add(&mut rt, "chat-add-image");
    rt.resolve_file_dialog_handles(Some(vec![rune::FileHandle::from_bytes(
        "too-large.png",
        vec![4; anima_types::CHAT_ATTACHMENT_MAX_BYTES + 1],
    )]))
    .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-draft-error").is_some());
    assert_eq!(editor(&rt), "keep the selection");
    assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
    choose_add(&mut rt, "chat-add-image");
    rt.resolve_file_dialog_handles(Some(vec![rune::FileHandle::from_bytes(
        "original.png",
        vec![1, 2, 3, 4],
    )]))
    .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-image-0").is_some());
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "composer").is_some() && node(tree, "chat-image-0").is_none()
    });
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "chat-image-0").is_some() && !is_disabled(tree, "send")
    });
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "chat-provider-setup").is_some());
    let history = executor.block_on(handle.history(&first)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "keep the selection");
    assert_eq!(
        history[0].metadata["attachments"][0]["fileName"],
        "original.png"
    );
    assert!(
        executor
            .block_on(handle.history(&second))
            .unwrap()
            .is_empty()
    );
    assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
}

#[test]
fn malformed_shortcuts_do_not_hide_history_or_draft_or_guess_an_enter_binding() {
    let (directory, executor, mut rt, handle, first, session) = fixture(ChatSendMode::Enter);
    // Use the unopened conversation already in the shell snapshot. Opening a
    // just-created session by ID can race an older profile read omitting it.
    // Activation also writes settings/chat; let it finish before damaging that row.
    wait_for(&mut rt, |_| {
        executor
            .block_on(handle.active_session())
            .unwrap()
            .is_some_and(|row| row.id == first)
    });
    let message = executor.block_on(async {
        handle
            .send(anima_types::ChatSendRequest {
                session_id: session.clone(),
                content: "remember this".into(),
                attachments: Vec::new(),
                gen_ui: false,
                persona: None,
                tools_enabled: false,
                trigger_only: false,
                scene_hint: None,
            })
            .await
            .unwrap();
        handle
            .set_draft(&session, "private draft".into())
            .await
            .unwrap();
        handle.history(&session).await.unwrap().remove(0)
    });
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let rows = anima_store::SettingsRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    );
    let mut settings = rows
        .get::<serde_json::Value>("settings/chat")
        .unwrap()
        .unwrap();
    settings["sendMode"] = serde_json::json!("invalid");
    rows.set("settings/chat", &settings).unwrap();
    rt.update(|state, _| state.open_session(session.clone()));
    let bubble = format!("message-{}", message.id);
    wait_for(&mut rt, |tree| node(tree, &bubble).is_some());
    // The selected session's activation can invalidate shortcuts after the
    // history read returns. Only exercise Enter once that read has settled.
    wait_for(&mut rt, |tree| {
        node(tree, "chat-shortcuts-unavailable").is_some()
            && composer_ready(tree)
            && node(tree, "send").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(text_in(node(&tree, &bubble).unwrap(), "remember this"));
    assert_eq!(editor(&rt), "private draft");
    assert!(is_disabled(&tree, "chat-send-key"));
    rt.click("chat-send-key");
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "chat-send-key-menu").is_none());
    assert!(!is_disabled(&tree, "send"));
    rt.click("composer");
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert_eq!(editor(&rt), "private draft");
    assert!(node(&rt.accessibility_json(), "stop").is_none());
    assert_eq!(
        executor.block_on(handle.history(&session)).unwrap().len(),
        1
    );
    rt.click("send");
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer").is_empty() && node(tree, "send").is_some()
    });
    let history = executor.block_on(handle.history(&session)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["remember this", "private draft"]
    );
}

#[test]
fn settings_refresh_preserves_new_draft_edits() {
    let (_directory, executor, mut rt, handle, _, second) = fixture(ChatSendMode::Enter);
    executor
        .block_on(handle.set_draft(&second, "old saved text".into()))
        .unwrap();
    rt.update(|state, tx| {
        state.open_session(second.clone());
        tx.focus("composer", true);
    });
    wait_for(&mut rt, |tree| {
        field_value(tree, "composer") == "old saved text"
    });
    rt.click("composer");
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    type_text(&mut rt, "new draft");
    rt.update(|state, _| state.refresh());
    wait_for(&mut rt, |tree| field_value(tree, "composer") == "new draft");
    assert_eq!(editor(&rt), "new draft");
}

// The test executable doubles as a disposable stdio MCP peer.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn chat_tools_peer() {
    use std::io::{BufRead, Write};
    const PREFIX: &str = "ANIMA_CHAT_TOOLS_PEER";
    if std::env::var_os(PREFIX).is_none() {
        return;
    }
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let mut reply = match request["method"].as_str().unwrap_or_default() {
            "initialize" => serde_json::json!({"result": {
                "protocolVersion": "2024-11-05", "capabilities": {"tools": {}},
                "serverInfo": {"name": "chat-peer", "version": "1"}
            }}),
            "tools/list" => serde_json::json!({"result": {"tools": [
                {"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}
            ]}}),
            _ => serde_json::json!({"error": {"code": -32601, "message": "unsupported"}}),
        };
        reply["id"] = id.clone();
        reply["jsonrpc"] = serde_json::json!("2.0");
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn chat_tool_permission_is_per_turn_and_cleared_by_revoke_or_switch() {
    use anima_runtime::integrations::{IntegrationKind, McpEdit, SecretUpdate};

    if std::env::var_os("ANIMA_CHAT_TOOLS_PEER").is_some() {
        chat_tools_peer();
        return;
    }
    let (_directory, executor, mut rt, handle, first, second) = fixture(ChatSendMode::Enter);
    executor
        .block_on(
            handle.save_mcp(McpEdit {
                name: "peer".into(),
                enabled: true,
                command: SecretUpdate::Set(
                    std::env::current_exe().unwrap().to_str().unwrap().into(),
                ),
                args: Some(vec![
                    "--exact".into(),
                    "chat_tool_permission_is_per_turn_and_cleared_by_revoke_or_switch".into(),
                    "--quiet".into(),
                    "--nocapture".into(),
                ]),
                env: Some(
                    [("ANIMA_CHAT_TOOLS_PEER".to_string(), "1".to_string())]
                        .into_iter()
                        .collect(),
                ),
                ..McpEdit::default()
            }),
        )
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "peer")
        .unwrap();
    executor
        .block_on(handle.mcp_start("peer", consent))
        .unwrap();

    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "chat-tools-toggle").is_some()
            && !has_state(&tree, "chat-tools-toggle", "checked"),
        "tools start off"
    );
    rt.click("chat-tools-toggle");
    wait_for(&mut rt, |tree| node(tree, "chat-tool-peer::echo").is_some());
    rt.click("chat-tool-peer::echo");
    rt.frame(DT);
    assert!(has_state(
        &rt.accessibility_json(),
        "chat-tool-peer::echo",
        "checked"
    ));

    // Switching conversations drops the grant.
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "chat-tools-toggle").is_some()
            && !has_state(tree, "chat-tools-toggle", "checked")
    });

    // Opting in again and sending consumes the grant: the next turn is off.
    rt.click("chat-tools-toggle");
    wait_for(&mut rt, |tree| node(tree, "chat-tool-peer::echo").is_some());
    rt.click("chat-tool-peer::echo");
    rt.frame(DT);
    rt.click("composer");
    type_text(&mut rt, "use the tool");
    rt.click("send");
    wait_for(&mut rt, |tree| {
        !has_state(tree, "chat-tools-toggle", "checked")
            && node(tree, "chat-tool-peer::echo").is_none()
    });
    assert!(node(&rt.accessibility_json(), "chat-tools-toggle").is_some());
    executor.block_on(handle.mcp_stop("peer")).unwrap();
    let _ = first;
}

#[test]
fn completed_no_provider_turn_recovers_from_runtime_history_when_reopened() {
    let (_directory, executor, mut rt, handle, first, second) = fixture(ChatSendMode::Enter);
    rt.click("composer");
    type_text(&mut rt, "Please keep this question");
    rt.click("send");
    wait_for(&mut rt, |tree| node(tree, "chat-provider-setup").is_some());
    let row = executor.block_on(handle.history(&first)).unwrap().remove(0);
    rt.update(|state, _| state.open_session(second.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, &format!("message-{}", row.id)).is_none() && node(tree, "composer").is_some()
    });
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, &format!("message-{}", row.id)).is_some()
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "chat-provider-setup").is_some());
    assert!(node(&tree, "stop").is_none());
    assert_eq!(executor.block_on(handle.history(&first)).unwrap().len(), 1);
}
