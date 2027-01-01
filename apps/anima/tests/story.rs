// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

#[path = "support/capture.rs"]
mod capture;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::event_log::{AiriSystemEvent, EventCategory};
use anima_core::memory::JournalKind;
use anima_core::settings::{CardsSettings, DatingSimSettings, ThemeSettings};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::memory::MemoryScope;
use anima_runtime::story::StoryState;
use anima_runtime::{ProfilePaths, Runtime as Companion, RuntimeHandle};
use anima_store::{CardMetadata, Database, DatingSimStateRepo, StoredSummary};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Runtime};
use serde_json::json;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const SIZE: (f32, f32) = (980.0, 2800.0);
const DT: f64 = 1.0 / 60.0;
type Input = UnboundedSender<Result<ChatChunk, LlmError>>;

struct ControlledProvider {
    requests: Mutex<Vec<ChatRequest>>,
    streams: Mutex<VecDeque<UnboundedReceiver<Result<ChatChunk, LlmError>>>>,
}

impl ControlledProvider {
    fn new(count: usize) -> (Arc<Self>, Vec<Input>) {
        let mut streams = VecDeque::new();
        let mut inputs = Vec::new();
        for _ in 0..count {
            let (input, stream) = unbounded_channel();
            inputs.push(input);
            streams.push_back(stream);
        }
        (
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                streams: Mutex::new(streams),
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
            .ok_or_else(|| LlmError::Provider("Unexpected extra narrative request".into()))?;
        Ok(Box::pin(futures_util::stream::unfold(
            Some(stream),
            |stream| async {
                let mut stream = stream?;
                let item = stream.recv().await?;
                // A real provider closes the stream after its terminal chunk.
                let live = matches!(&item, Ok(chunk) if chunk.finish_reason.is_none());
                Some((item, live.then_some(stream)))
            },
        )))
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    executor: tokio::runtime::Runtime,
    runtime: Option<Companion>,
    handle: RuntimeHandle,
    paths: ProfilePaths,
    first: String,
    second: String,
}

impl Fixture {
    fn new(provider: Option<Arc<dyn ChatProvider>>, cards: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let runtime = executor.block_on(async {
            if let Some(provider) = provider {
                Companion::open_with_providers(
                    paths.clone(),
                    HashMap::from([("openai-compatible".into(), provider)]),
                )
                .unwrap()
            } else {
                Companion::open(paths.clone()).unwrap()
            }
        });
        let handle = runtime.handle();
        let (first, second) = if cards {
            executor.block_on(async {
                let first = handle
                    .create_card(
                        "Hana",
                        json!({"spec":"chara_card_v3","data":{"name":"Hana"}}).to_string(),
                    )
                    .await
                    .unwrap();
                let second = handle
                    .create_card(
                        "Ren",
                        json!({"spec":"chara_card_v3","data":{"name":"Ren"}}).to_string(),
                    )
                    .await
                    .unwrap();
                let selected = first.id.clone();
                handle
                    .update::<CardsSettings>(move |s| s.active_card_id = selected)
                    .await
                    .unwrap();
                (first.id, second.id)
            })
        } else {
            (String::new(), String::new())
        };
        Self {
            _directory: directory,
            executor,
            runtime: Some(runtime),
            handle,
            paths,
            first,
            second,
        }
    }

    fn seed(
        &self,
        character: &str,
        transcript: &[&str],
        subtitle: &str,
        choices: &[&str],
    ) -> StoryState {
        self.executor.block_on(async {
            let mut state = self.handle.story_state(character).await.unwrap();
            let revision = state.revision;
            state.universe_id = Some("univ-tokyo".into());
            state.mood = Some(30.0);
            state.intimacy = Some(42.5);
            state.tension = 50.0;
            state.transcript = transcript.iter().map(|s| (*s).into()).collect();
            state.subtitle = subtitle.into();
            state.choices = choices.iter().map(|s| (*s).into()).collect();
            self.handle.save_story(state, revision).await.unwrap()
        })
    }

    fn stored(&self, character: &str) -> StoryState {
        self.executor
            .block_on(self.handle.story_state(character))
            .unwrap()
    }

    fn app(&mut self) -> Runtime<State> {
        self.open("story", SIZE)
    }

    fn open(&mut self, screen: &str, size: (f32, f32)) -> Runtime<State> {
        if screen == "stage" {
            self.executor
                .block_on(self.handle.skip_onboarding())
                .unwrap();
        }
        let _entered = self.executor.enter();
        let mut ui = test_app_with_runtime(screen, size, self.runtime.take().unwrap())
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        ui.frame(0.0);
        ui
    }

    fn select_provider(&self) {
        self.executor
            .block_on(
                self.handle
                    .select_provider("openai-compatible", "narrative-model"),
            )
            .unwrap();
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

/// A field's value lives on the inner text-input node, not the outer wrapper.
fn value_of(tree: &Value, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(tree, key).and_then(walk).unwrap_or_default()
}

fn count_named(tree: &Value, name: &str) -> usize {
    usize::from(tree.get("name").and_then(Value::as_str) == Some(name))
        + tree
            .get("children")
            .and_then(Value::as_array)
            .map_or(0, |children| {
                children.iter().map(|child| count_named(child, name)).sum()
            })
}

fn named(tree: &Value, name: &str) -> bool {
    count_named(tree, name) > 0
}

fn wait_for(ui: &mut Runtime<State>, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if predicate(&tree) {
            return tree;
        }
        assert!(
            Instant::now() < deadline,
            "story did not reach the expected visible state: {tree:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn fill(ui: &mut Runtime<State>, key: &str, old: &str, new: &str) {
    ui.click(key);
    ui.key(KeyEvent::from(Key::End));
    for _ in old.chars() {
        ui.key(KeyEvent::from(Key::Backspace));
    }
    for c in new.chars() {
        ui.key(KeyEvent::from(Key::Text(c.to_string())));
    }
    ui.frame(DT);
}

fn enter_story(ui: &mut Runtime<State>) {
    assert_eq!(ui.state.screen, Screen::Stage);
    ui.click("stage-more");
    ui.click("stage-settings");
    assert_eq!(ui.state.screen, Screen::Settings);
    ui.update(|_, tx| tx.scroll_into_view("settings-route-area-story"));
    ui.frame(DT);
    ui.click("settings-route-area-story");
    assert_eq!(ui.state.screen, Screen::Story);
}

fn return_to_stage(ui: &mut Runtime<State>) {
    ui.click("back");
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("settings-route-area-story").is_some());
    assert!(ui.find("story-tab-scene").is_none());
    ui.click("settings-back");
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(ui.find("stage-more").is_some());
}

fn queue_press(ui: &mut Runtime<State>, label: &str) {
    let [x, y, w, h] = ui.find_by_role("button", label).unwrap().rect;
    let (x, y) = (x + w / 2., y + h / 2.);
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
}

fn narrative_context(request: &ChatRequest) -> &str {
    request
        .messages
        .iter()
        .find_map(|message| {
            message
                .content
                .strip_prefix("Here is the conversation history so far:\n")?
                .strip_suffix(
                    "\n\nGenerate 4 options for what the User could say next and the subtitle.",
                )
        })
        .expect("the provider must receive the narrative context")
}

fn finish(input: &Input, subtitle: &str, choices: &[&str]) {
    input
        .send(Ok(ChatChunk::text(
            json!({"subtitle":subtitle,"topics":choices}).to_string(),
        )))
        .unwrap();
    input.send(Ok(ChatChunk::finish("stop"))).unwrap();
}

#[test]
fn default_story_is_honestly_empty_and_an_empty_profile_offers_character_selection() {
    let mut ui = test_app("story", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    ui.frame(0.0);
    let tree = wait_for(&mut ui, |tree| node(tree, "story-empty").is_some());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(node(&tree, "story-begin").is_some());
    let mut fixture = Fixture::new(None, false);
    let mut ui = fixture.app();
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-select-character").is_some()
    });
    assert!(named(&tree, "Select a character card to begin."));
    assert!(named(
        &tree,
        "No active character is selected for the story yet."
    ));
    assert!(node(&tree, "story-loading").is_none());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(node(&tree, "story-begin").is_none());
}

#[test]
fn stage_story_shows_loading_then_the_active_scene_and_returns_without_generation() {
    let (provider, _inputs) = ControlledProvider::new(0);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(
        &fixture.first,
        &["Opening line"],
        "Opening line",
        &["Approach", "Wait"],
    );
    fixture.seed(
        &fixture.second,
        &["Another character’s line"],
        "",
        &["A different action"],
    );
    let mut ui = fixture.open("stage", SIZE);
    enter_story(&mut ui);
    // The entry press paints before the next frame can apply the async profile read.
    let loading = ui.accessibility_json();
    assert!(node(&loading, "story-loading").is_some());
    assert!(named(&loading, "Loading your saved story…"));
    assert!(!named(&loading, "Opening line"));
    assert!(node(&loading, "story-empty").is_none());
    assert!(node(&loading, "story-choice-0").is_none());
    let tree = wait_for(&mut ui, |tree| named(tree, "Approach"));
    assert_eq!(count_named(&tree, "Opening line"), 1);
    assert!(named(&tree, "Wait"));
    assert!(!named(&tree, "Another character’s line"));
    assert!(node(&tree, "story-loading").is_none());
    return_to_stage(&mut ui);
    assert_eq!(fixture.stored(&fixture.first), before);
    assert!(provider.requests.lock().unwrap().is_empty());
}

#[test]
fn stage_story_distinguishes_empty_progress_from_a_failed_read_and_refreshes_after_repair() {
    let (provider, _inputs) = ControlledProvider::new(0);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let mut ui = fixture.open("stage", SIZE);
    enter_story(&mut ui);
    let empty = wait_for(&mut ui, |tree| node(tree, "story-premise").is_some());
    assert!(named(&empty, "No story transcript yet."));
    assert!(named(
        &empty,
        "Write a premise below to begin a scene with your saved provider."
    ));
    for key in ["story-choice-0", "story-loading", "story-load-error"] {
        assert!(node(&empty, key).is_none());
    }
    return_to_stage(&mut ui);

    let saved = fixture.seed(&fixture.first, &["Recovered opening"], "", &["Continue"]);
    let db = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(
            r#"ALTER TABLE dating_sim_state RENAME TO saved_progress;
            CREATE VIEW dating_sim_state AS SELECT key, value FROM "token=abc123";"#,
        )?;
        Ok(())
    })
    .unwrap();
    enter_story(&mut ui);
    let failed = wait_for(&mut ui, |tree| node(tree, "story-load-error").is_some());
    assert!(named(&failed, "No story transcript yet."));
    for key in [
        "story-loading",
        "story-premise",
        "story-begin",
        "story-choice-0",
        "story-generation-error",
    ] {
        assert!(node(&failed, key).is_none());
    }
    let visible = format!("{failed:?}");
    for private in [
        "token=abc123",
        "no such table",
        "dating_sim_state",
        "Recovered opening",
    ] {
        assert!(!visible.contains(private));
    }
    db.with_connection(|conn| {
        conn.execute_batch(
            "DROP VIEW dating_sim_state; ALTER TABLE saved_progress RENAME TO dating_sim_state;",
        )?;
        Ok(())
    })
    .unwrap();
    ui.click("story-refresh");
    let restored = wait_for(&mut ui, |tree| named(tree, "Recovered opening"));
    assert!(named(&restored, "Continue"));
    assert!(node(&restored, "story-load-error").is_none());
    assert_eq!(fixture.stored(&fixture.first), saved);
    assert!(provider.requests.lock().unwrap().is_empty());
}

#[test]
fn failed_character_discovery_offers_explicit_cards_without_requiring_active_card_settings() {
    let mut fixture = Fixture::new(None, true);
    let rooftop = "Evening breeze crosses the rooftop.";
    fixture.seed(&fixture.first, &[rooftop], "", &["Offer her a warm drink"]);
    fixture.seed(
        &fixture.second,
        &["Explicit greeting."],
        "Explicit greeting.",
        &["Reply"],
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, rooftop));
    // Damage only the stage selector after the shell has loaded the real library.
    let db = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    anima_store::SettingsRepo::new(db)
        .set("settings/cards", &json!({"activeCardId":42}))
        .unwrap();
    ui.click("story-refresh");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-character-error").is_some()
    });
    assert!(named(&tree, "Select a character card to begin."));
    assert!(node(&tree, "story-choose-character").is_some());
    assert!(node(&tree, "story-load-error").is_none());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(!named(&tree, rooftop));

    ui.click(&format!("story-character-{}", fixture.second));
    let explicit = wait_for(&mut ui, |tree| named(tree, "Reply"));
    assert_eq!(count_named(&explicit, "Explicit greeting."), 1);
    assert!(node(&explicit, "story-character-error").is_none());
    ui.click(&format!("story-character-{}", fixture.first));
    let hana = wait_for(&mut ui, |tree| named(tree, rooftop));
    assert!(!named(&hana, "Explicit greeting."));
    assert!(named(&hana, "Offer her a warm drink"));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.settings::<CardsSettings>())
            .is_err()
    );
}

#[test]
fn hana_drink_choice_preserves_the_rooftop_with_and_without_a_saved_subtitle() {
    let rooftop = "Evening breeze crosses the rooftop.";
    let skyline = "Hana looks toward the skyline.";
    let drink = "Offer her a warm drink";
    let balcony = "Sunlight catches the edge of the balcony.";
    let next = ["Smile warmly", "Ask about the view"];
    for subtitle in [None, Some(skyline)] {
        let (provider, inputs) = ControlledProvider::new(1);
        let mut fixture = Fixture::new(Some(provider.clone()), true);
        fixture.select_provider();
        let mut raw = json!({"characterId": fixture.first, "universeId":"univ-tokyo",
            "mood":0.65, "intimacy":0.4, "transcript":[rooftop],
            "choices":[drink, "Ask about her day"]});
        if let Some(line) = subtitle {
            raw["subtitle"] = json!(line);
        }
        DatingSimStateRepo::new(Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap())
            .set(&fixture.first, &raw.to_string())
            .unwrap();
        let mut ui = fixture.open("story", (390., 844.));
        let tree = wait_for(&mut ui, |tree| named(tree, drink));
        assert_eq!(count_named(&tree, rooftop), 1);
        assert_eq!(count_named(&tree, skyline), usize::from(subtitle.is_some()));
        assert!(named(&tree, "Ask about her day"));
        assert!(node(&tree, "story-generation-error").is_none());
        assert!(provider.requests.lock().unwrap().is_empty());
        let mut history = vec![rooftop];
        history.extend(subtitle);
        history.push(drink);
        ui.click_by_role("button", drink);
        wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
        {
            let requests = provider.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(narrative_context(&requests[0]), history.join("\n"));
            // The prompt presents one decimal; this must not round the stored metrics.
            assert!(
                requests[0]
                    .messages
                    .iter()
                    .any(|m| m.content.contains("Current mood: 0.7\n")
                        && m.content.contains("Current intimacy: 0.4\n"))
            );
        }
        finish(&inputs[0], balcony, &next);
        let scene = wait_for(&mut ui, |tree| named(tree, next[1]));
        assert_eq!(count_named(&scene, balcony), 1);
        assert!(named(&scene, next[0]));
        assert!(ui.find_by_role("button", drink).is_err());
        assert!(!named(&scene, "Ask about her day"));
        history.push(balcony);
        let saved = fixture.stored(&fixture.first);
        assert_eq!(saved.character_id, fixture.first);
        assert_eq!(saved.universe_id.as_deref(), Some("univ-tokyo"));
        assert_eq!((saved.mood, saved.intimacy), (Some(0.65), Some(0.4)));
        assert_eq!(saved.transcript, history);
        assert_eq!(saved.subtitle, balcony);
        assert_eq!(saved.choices, next);
        assert_eq!(saved.revision, 1);
    }
}

#[test]
fn go_keeps_only_a_valid_universe_in_the_committed_character_document() {
    for (raw_id, expected) in [
        (Some(json!("uni-9")), Some("uni-9")),
        (None, None),
        (Some(json!("")), None),
        (Some(json!(42)), None),
    ] {
        let (provider, inputs) = ControlledProvider::new(1);
        let mut fixture = Fixture::new(Some(provider.clone()), true);
        fixture.select_provider();
        let repo = DatingSimStateRepo::new(
            Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap(),
        );
        let mut raw = json!({"characterId":fixture.first, "transcript":["Open"], "choices":["Go"]});
        if let Some(id) = raw_id {
            raw["universeId"] = id;
        }
        if expected.is_some() {
            raw["subtitle"] = json!("Open");
        }
        repo.set(&fixture.first, &raw.to_string()).unwrap();
        assert_eq!(
            fixture.stored(&fixture.first).universe_id.as_deref(),
            expected
        );
        let mut ui = fixture.app();
        wait_for(&mut ui, |tree| named(tree, "Go"));
        ui.click("story-choice-0");
        wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
        assert_eq!(
            narrative_context(&provider.requests.lock().unwrap()[0]),
            "Open\nGo"
        );
        finish(&inputs[0], "Arrived", &["Look around"]);
        wait_for(&mut ui, |tree| named(tree, "Look around"));
        let saved: serde_json::Value =
            serde_json::from_str(&repo.get(&fixture.first).unwrap().unwrap()).unwrap();
        assert_eq!(saved["characterId"], fixture.first);
        assert_eq!(
            saved.get("universeId"),
            expected.map(serde_json::Value::from).as_ref()
        );
        assert_eq!(saved["transcript"], json!(["Open", "Go", "Arrived"]));
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }
}

#[test]
fn a_wrapped_phone_choice_submits_the_whole_action_with_only_the_recent_utf8_history() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let choice = "Take the longer path to the bridge and listen for the sound of the river.";
    let mut saved = fixture.stored(&fixture.first);
    let revision = saved.revision;
    saved.transcript = (0..50)
        .map(|i| format!("turn-{i}-{}", "夜".repeat(70)))
        .collect();
    saved.choices.push(choice.into());
    fixture
        .executor
        .block_on(fixture.handle.save_story(saved, revision))
        .unwrap();
    let mut ui = fixture.open("story", (320., 720.));
    wait_for(&mut ui, |tree| node(tree, "story-loading").is_none());
    ui.update(|_, tx| tx.scroll_into_view("story-choice-0"));
    ui.frame(DT);
    ui.focus_by_role("button", choice);
    let [x, _, width, height] = ui.find_by_role("button", choice).unwrap().rect;
    assert!(
        x >= 0. && x + width <= 320. && height > 48.,
        "the full choice must wrap on a phone"
    );
    ui.key(KeyEvent::from(Key::Enter));
    ui.frame(DT);
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    let [_, y, _, height] = ui.find_by_role("button", "Cancel").unwrap().rect;
    assert!(
        y >= 0. && y + height <= 720.,
        "a pending choice must be cancellable without scrolling back"
    );
    {
        let requests = provider.requests.lock().unwrap();
        let context = narrative_context(&requests[0]);
        assert!(context.len() <= 8192);
        assert!(!context.contains("turn-0-"));
        assert!(context.contains("turn-49-"));
        assert!(context.ends_with(choice));
    }
    finish(&inputs[0], "The bridge", &["Cross"]);
    wait_for(&mut ui, |tree| named(tree, "Cross"));
    let after = fixture.stored(&fixture.first);
    assert!(after.transcript[0].starts_with("turn-0-"));
    assert_eq!(after.transcript[50..], [choice, "The bridge"]);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[test]
fn two_offered_choices_pressed_before_one_frame_generate_and_commit_only_the_first_turn() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(&fixture.first, &["Open"], "", &["Go", "Wait"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Go") && named(tree, "Wait"));
    // click() frames between presses. Queue both against the original offered buttons.
    queue_press(&mut ui, "Go");
    queue_press(&mut ui, "Wait");
    ui.frame(DT);
    let pending = wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    assert!(node(&pending, "story-generating").is_some());
    assert!(node(&pending, "story-choice-0").is_none());
    assert!(node(&pending, "story-choice-1").is_none());
    assert_eq!(
        narrative_context(&provider.requests.lock().unwrap()[0]),
        "Open\nGo"
    );
    assert_eq!(fixture.stored(&fixture.first), before);
    finish(&inputs[0], "We leave", &["Walk on"]);
    let scene = wait_for(&mut ui, |tree| named(tree, "Walk on"));
    assert!(!named(&scene, "Wait"));
    let after = fixture.stored(&fixture.first);
    assert_eq!(after.transcript, ["Open", "Go", "We leave"]);
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[test]
fn loading_saved_dialogue_keeps_distinct_subtitles_and_deduplicates_matching_subtitles_without_generation()
 {
    for (transcript, subtitle, visible) in [
        (vec!["Opening line"], "Opening line", vec!["Opening line"]),
        (
            vec!["Line one"],
            "Distinct subtitle",
            vec!["Line one", "Distinct subtitle"],
        ),
        (vec!["Only line"], "", vec!["Only line"]),
    ] {
        let (provider, _inputs) = ControlledProvider::new(0);
        let mut fixture = Fixture::new(Some(provider.clone()), true);
        fixture.select_provider();
        let before = fixture.seed(&fixture.first, &transcript, subtitle, &["Approach", "Wait"]);
        let mut ui = fixture.app();
        let tree = wait_for(&mut ui, |tree| node(tree, "story-choice-1").is_some());
        for text in visible {
            assert_eq!(count_named(&tree, text), 1);
        }
        assert_eq!(
            node(&tree, "story-subtitle").is_some(),
            !subtitle.is_empty() && !transcript.contains(&subtitle)
        );
        assert!(
            node(&tree, "story-line-1").is_none(),
            "no empty or duplicate transcript line is added"
        );
        assert_eq!(
            node(&tree, "story-choice-0")
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some("Approach")
        );
        assert!(named(&tree, "Mood: 30 · Intimacy: 42.5 · Tension: 50"));
        assert!(provider.requests.lock().unwrap().is_empty());
        assert_eq!(
            fixture.stored(&fixture.first),
            before,
            "opening a scene must not rewrite it"
        );
    }
}

#[test]
fn advancing_a_legacy_scene_keeps_the_distinct_visible_subtitle_once() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    fixture.seed(&fixture.first, &["Opening"], "At the gate", &["Knock"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| {
        named(tree, "At the gate") && named(tree, "Knock")
    });
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    assert!(
        provider.requests.lock().unwrap()[0]
            .messages
            .iter()
            .any(|message| message.content.contains("Opening\nAt the gate\nKnock"))
    );
    finish(&inputs[0], "The door opens", &["Enter"]);
    wait_for(&mut ui, |tree| named(tree, "Enter"));
    assert_eq!(
        fixture.stored(&fixture.first).transcript,
        ["Opening", "At the gate", "Knock", "The door opens"]
    );
    ui.update(|s, _| s.navigate(anima_app::Screen::Cards));
    ui.update(|s, _| s.navigate(anima_app::Screen::Story));
    let tree = wait_for(&mut ui, |tree| named(tree, "Enter"));
    assert_eq!(count_named(&tree, "At the gate"), 1);
}

#[test]
fn two_real_choice_turns_preserve_metrics_universe_order_and_only_one_pending_submission() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let initial = fixture.seed(
        &fixture.first,
        &["Opening line"],
        "Opening line",
        &["Approach", "Wait"],
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-choice-0").is_some());
    ui.click("story-choice-0");
    let tree = wait_for(&mut ui, |tree| node(tree, "story-generating").is_some());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(node(&tree, "story-choice-1").is_none());
    assert!(
        ui.try_click("story-choice-1").is_err(),
        "a second offered choice cannot be dispatched while the first is pending"
    );
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    {
        let requests = provider.requests.lock().unwrap();
        let request = &requests[0];
        let context = narrative_context(request);
        assert_eq!(context, "Opening line\nApproach");
        assert!(context.len() <= 8192);
        assert!(
            request
                .messages
                .iter()
                .any(|m| m.content.contains("Opening line\nApproach"))
        );
        assert!(
            request
                .messages
                .iter()
                .any(|m| m.content.contains("Current mood: 30")
                    && m.content.contains("Current intimacy: 42.5"))
        );
    }
    finish(&inputs[0], "Next scene", &["Stay", "Leave"]);
    let scene = wait_for(&mut ui, |tree| {
        named(tree, "Stay") && node(tree, "story-generating").is_none()
    });
    assert!(named(&scene, "Leave"));
    assert_eq!(count_named(&scene, "Next scene"), 1);
    let saved = fixture.stored(&fixture.first);
    assert_eq!(saved.character_id, fixture.first);
    assert_eq!(saved.revision, initial.revision + 1);
    assert_eq!(saved.subtitle, "Next scene");
    assert_eq!(saved.choices, ["Stay", "Leave"]);
    assert_eq!(saved.transcript, ["Opening line", "Approach", "Next scene"]);
    assert_eq!((saved.mood, saved.intimacy), (Some(30.0), Some(42.5)));
    assert_eq!(saved.universe_id.as_deref(), Some("univ-tokyo"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    assert!(
        provider.requests.lock().unwrap()[1]
            .messages
            .iter()
            .any(|m| m
                .content
                .contains("Opening line\nApproach\nNext scene\nStay"))
    );
    finish(&inputs[1], "Third scene", &["Wave"]);
    wait_for(&mut ui, |tree| {
        named(tree, "Third scene") && named(tree, "Wave")
    });
    let saved = fixture.stored(&fixture.first);
    assert_eq!(
        saved.transcript,
        [
            "Opening line",
            "Approach",
            "Next scene",
            "Stay",
            "Third scene"
        ]
    );
    assert_eq!(saved.character_id, fixture.first);
    assert_eq!((saved.mood, saved.intimacy), (Some(30.0), Some(42.5)));
    assert_eq!(saved.universe_id.as_deref(), Some("univ-tokyo"));
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[test]
fn failed_narrative_clears_progress_hides_choices_and_keeps_the_saved_scene_for_explicit_retry() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(&fixture.first, &["Opening line"], "", &["Approach"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-choice-0").is_some());
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    inputs[0]
        .send(Err(LlmError::Provider(
            "private failure token=abc123".into(),
        )))
        .unwrap();
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-generation-error").is_some()
    });
    assert!(node(&tree, "story-generating").is_none());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(node(&tree, "story-retry").is_some());
    assert!(!format!("{tree:?}").contains("token=abc123"));
    assert!(!named(&tree, "Next scene"));
    assert_eq!(fixture.stored(&fixture.first), before);
    ui.click("story-retry");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    finish(&inputs[1], "Recovered scene", &["Stay"]);
    wait_for(&mut ui, |tree| {
        named(tree, "Recovered scene") && named(tree, "Stay")
    });
    assert_eq!(
        fixture.stored(&fixture.first).transcript,
        ["Opening line", "Approach", "Recovered scene"]
    );
}

#[test]
fn failed_choice_is_visible_but_uncommitted_until_explicit_retry() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(
        &fixture.first,
        &["Opening line"],
        "At the gate",
        &["Approach"],
    );
    let mut ui = fixture.open("stage", SIZE);
    enter_story(&mut ui);
    wait_for(&mut ui, |tree| named(tree, "Approach"));
    ui.click_by_role("button", "Approach");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    inputs[0]
        .send(Err(LlmError::Provider(
            "daemon refused secretly: https://user:pw@host/?token=abc123".into(),
        )))
        .unwrap();
    let failed = wait_for(&mut ui, |tree| {
        node(tree, "story-generation-error").is_some()
    });
    let message = node(&failed, "story-generation-error")
        .unwrap()
        .get("name")
        .and_then(Value::as_str)
        .unwrap();
    assert!(message.contains("Narrative unavailable"));
    let visible = failed.to_string();
    for secret in ["daemon refused secretly", "token=abc123", "user:pw@host"] {
        assert!(!visible.contains(secret));
    }
    assert!(named(&failed, "Not saved"));
    assert_eq!(count_named(&failed, "Approach"), 1);
    assert!(ui.find_by_role("button", "Approach").is_err());
    assert!(node(&failed, "story-generating").is_none());
    for invented in ["Next scene", "Stay", "Leave"] {
        assert!(!named(&failed, invented));
    }
    assert_eq!(fixture.stored(&fixture.first), before);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);

    // A later theme repaint fences the other window's flag change on the same
    // event subscription, without asking Story to reload the saved scene.
    let dark_page = |ui: &Runtime<State>| {
        ui.elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some("story-page"))
            .and_then(|el| el.effective_fill)
            .expect("painted Story page")
            .luminance()
            < 0.5
    };
    let dark = !dark_page(&ui);
    fixture.executor.block_on(async {
        fixture
            .handle
            .set_card_metadata(
                &fixture.first,
                CardMetadata {
                    liked: true,
                    bookmarked: true,
                },
            )
            .await
            .unwrap();
        fixture
            .handle
            .update::<ThemeSettings>(move |theme| theme.dark = dark)
            .await
            .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while dark_page(&ui) != dark {
        assert!(Instant::now() < deadline, "Story theme did not change");
        ui.frame(DT);
    }
    let retained = ui.accessibility_json();
    assert!(named(&retained, "Not saved"));
    assert_eq!(count_named(&retained, "Approach"), 1);
    assert!(node(&retained, "story-retry").is_some());
    assert_eq!(fixture.stored(&fixture.first), before);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);

    ui.click("story-retry");
    let pending = wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    assert!(node(&pending, "story-generating").is_some());
    assert!(!named(&pending, "Not saved"));
    assert!(!named(&pending, "Approach"));
    assert_eq!(fixture.stored(&fixture.first), before);
    for request in provider.requests.lock().unwrap().iter() {
        assert_eq!(
            narrative_context(request),
            "Opening line\nAt the gate\nApproach"
        );
    }
    finish(&inputs[1], "Next scene", &["Stay", "Leave"]);
    let saved = wait_for(&mut ui, |tree| named(tree, "Stay"));
    assert_eq!(count_named(&saved, "Approach"), 1);
    assert!(!named(&saved, "Not saved"));
    assert!(node(&saved, "story-retry").is_none());
    let after = fixture.stored(&fixture.first);
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(
        after.transcript,
        ["Opening line", "At the gate", "Approach", "Next scene"]
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[test]
fn choosing_another_response_discards_the_failed_choice_without_replaying_it() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let approach = "Approach the bridge and wait for the footsteps on the opposite bank to fade into the sound of the river.";
    let before = fixture.seed(&fixture.first, &["At the river"], "", &[approach, "Wait"]);
    let mut ui = fixture.open("story", (390., 844.));
    wait_for(&mut ui, |tree| named(tree, approach));
    ui.click_by_role("button", approach);
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    inputs[0]
        .send(Err(LlmError::Provider("refused".into())))
        .unwrap();
    let failed = wait_for(&mut ui, |tree| {
        node(tree, "story-generation-error").is_some()
    });
    let preview = node(&failed, "story-failed-choice").expect("show the unsaved response");
    let role = preview.get("role").and_then(Value::as_str).unwrap();
    assert_ne!(role, "button");
    ui.frame(DT);
    let [x, y, w, h] = ui.find_by_role(role, approach).unwrap().rect;
    assert!(x >= 0. && x + w <= 390. && y >= 0. && y + h <= 844. && h > 20.);
    let [x, y, w, h] = ui
        .find_by_role("button", "Choose another response")
        .unwrap()
        .rect;
    assert!(x >= 0. && x + w <= 390. && y >= 0. && y + h <= 844. && h >= 48.);
    assert!(ui.find_by_role("button", "Wait").is_err());
    assert_eq!(fixture.stored(&fixture.first), before);

    // Simulate a newer saved scene without an invalidation. Dismissing the error
    // alone would revive stale choices and submit the wrong revision.
    let mut current = before;
    current.revision += 1;
    current.subtitle = "The rain stops".into();
    DatingSimStateRepo::new(Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap())
        .set(&fixture.first, &serde_json::to_string(&current).unwrap())
        .unwrap();
    ui.click_by_role("button", "Choose another response");
    let restored = wait_for(&mut ui, |tree| named(tree, "Wait"));
    assert!(named(&restored, "The rain stops"));
    assert!(ui.find_by_role("button", approach).is_ok());
    assert!(!named(&restored, "Not saved"));
    assert!(node(&restored, "story-retry").is_none());
    assert!(node(&restored, "story-generation-error").is_none());
    assert_eq!(fixture.stored(&fixture.first), current);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    ui.click_by_role("button", "Wait");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    assert_eq!(
        narrative_context(&provider.requests.lock().unwrap()[1]),
        "At the river\nThe rain stops\nWait"
    );
    finish(&inputs[1], "All is quiet", &["Listen"]);
    let scene = wait_for(&mut ui, |tree| named(tree, "Listen"));
    assert!(!named(&scene, approach));
    let after = fixture.stored(&fixture.first);
    assert_eq!(
        after.transcript,
        ["At the river", "The rain stops", "Wait", "All is quiet"]
    );
    assert_eq!(after.revision, current.revision + 1);
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

fn hold(ui: &mut Runtime<State>, key: &str) -> (f32, f32) {
    let (x, y) = ui.find(key).unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(DT);
    assert!(ui.pressing());
    (x, y)
}

#[test]
fn held_retry_and_cancel_cannot_act_on_a_replacement_attempt() {
    fn retry_by_keyboard(ui: &mut Runtime<State>) {
        ui.update(|_, tx| tx.focus("story-retry", true));
        ui.frame(DT);
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(DT);
    }
    let (provider, inputs) = ControlledProvider::new(4);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(&fixture.first, &["Opening"], "", &["Approach"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Approach"));
    ui.click("story-choice-0");
    inputs[0]
        .send(Err(LlmError::Provider("refused".into())))
        .unwrap();
    wait_for(&mut ui, |tree| node(tree, "story-retry").is_some());
    let (x, y) = hold(&mut ui, "story-retry");
    retry_by_keyboard(&mut ui);
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    inputs[1]
        .send(Err(LlmError::Provider("refused".into())))
        .unwrap();
    wait_for(&mut ui, |tree| node(tree, "story-retry").is_some());
    assert_eq!(ui.find("story-retry"), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    assert!(ui.find("story-retry").is_some());
    assert_eq!(provider.requests.lock().unwrap().len(), 2);

    ui.click("story-retry");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 3);
    let (x, y) = hold(&mut ui, "story-cancel");
    inputs[2]
        .send(Err(LlmError::Provider("refused".into())))
        .unwrap();
    wait_for(&mut ui, |tree| node(tree, "story-retry").is_some());
    retry_by_keyboard(&mut ui);
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 4);
    assert_eq!(ui.find("story-cancel"), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    assert!(ui.find("story-cancel").is_some());
    ui.click("story-cancel");
    let restored = wait_for(&mut ui, |tree| {
        inputs[3].is_closed() && node(tree, "story-choice-0").is_some()
    });
    assert!(!named(&restored, "Not saved"));
    assert_eq!(fixture.stored(&fixture.first), before);
    assert_eq!(provider.requests.lock().unwrap().len(), 4);
}

#[test]
fn a_newer_saved_scene_supersedes_a_held_choice_without_retry_or_provider_redirect() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    fixture.seed(&fixture.first, &["Old scene"], "", &["Old choice"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Old choice"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    let newer = fixture.seed(&fixture.first, &["Newer scene"], "", &["Newer choice"]);
    finish(&inputs[0], "Rejected scene", &["Rejected choice"]);
    let tree = wait_for(&mut ui, |tree| named(tree, "Newer choice"));
    assert!(named(&tree, "Newer scene"));
    assert!(!named(&tree, "Old scene"));
    assert!(!named(&tree, "Rejected scene"));
    for key in ["story-retry", "story-provider-setup", "story-generating"] {
        assert!(node(&tree, key).is_none());
    }
    assert_eq!(fixture.stored(&fixture.first), newer);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[test]
fn a_rejected_local_write_does_not_offer_provider_setup_or_display_an_unsaved_scene() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(&fixture.first, &["Opening"], "", &["Go"]);
    let db = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER refuse_story BEFORE UPDATE ON dating_sim_state
            BEGIN SELECT RAISE(IGNORE); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Go"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    finish(&inputs[0], "Unsaved scene", &["Invented choice"]);
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-generation-error").is_some()
    });
    assert!(named(
        &tree,
        "The turn couldn’t be saved. Refresh your saved story before trying again."
    ));
    assert!(!named(&tree, "Unsaved scene"));
    assert!(!named(&tree, "Scene saved."));
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(node(&tree, "story-retry").is_none());
    assert!(node(&tree, "story-provider-setup").is_none());
    assert_eq!(fixture.stored(&fixture.first), before);
    ui.click("story-refresh");
    wait_for(&mut ui, |tree| named(tree, "Go"));
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[test]
fn cancelling_a_choice_and_leaving_a_second_one_return_to_the_saved_options() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.seed(&fixture.first, &["Opening"], "", &["Go", "Wait"]);
    let mut ui = fixture.open("stage", SIZE);
    enter_story(&mut ui);
    wait_for(&mut ui, |tree| named(tree, "Go"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    ui.click("story-cancel");
    let scene = wait_for(&mut ui, |tree| inputs[0].is_closed() && named(tree, "Wait"));
    assert!(node(&scene, "story-status").is_none());
    assert!(node(&scene, "story-generating").is_none());
    ui.click("story-choice-1");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    assert_eq!(
        narrative_context(&provider.requests.lock().unwrap()[1]),
        "Opening\nWait"
    );
    return_to_stage(&mut ui);
    enter_story(&mut ui);
    let restored = wait_for(&mut ui, |tree| inputs[1].is_closed() && named(tree, "Go"));
    assert!(named(&restored, "Wait"));
    assert!(node(&restored, "story-status").is_none());
    assert!(node(&restored, "story-generating").is_none());
    assert_eq!(fixture.stored(&fixture.first), before);
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[test]
fn a_live_stage_switch_cancels_the_automatic_story_but_not_an_explicit_pick() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let first = fixture.seed(&fixture.first, &["Hana opening"], "", &["Ask Hana"]);
    let second = fixture.seed(&fixture.second, &["Ren opening"], "", &["Ask Ren"]);
    let mut ui = fixture.app();
    let set_stage = |id: String| {
        fixture
            .executor
            .block_on(
                fixture
                    .handle
                    .update::<CardsSettings>(move |s| s.active_card_id = id),
            )
            .unwrap();
    };
    wait_for(&mut ui, |tree| named(tree, "Ask Hana"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    set_stage(fixture.second.clone());
    let tree = wait_for(&mut ui, |tree| {
        inputs[0].is_closed() && named(tree, "Ask Ren")
    });
    assert!(!named(&tree, "Hana opening"));
    // Pin Ren in the same frame as a competing change to the automatic owner.
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    queue_press(&mut ui, "Ren");
    set_stage(fixture.first.clone());
    ui.frame(DT);
    finish(&inputs[1], "Ren replies", &["Thank Ren"]);
    wait_for(&mut ui, |tree| named(tree, "Thank Ren"));
    ui.click("story-refresh");
    let tree = wait_for(&mut ui, |tree| named(tree, "Thank Ren"));
    assert!(!named(&tree, "Ask Hana"));
    assert_eq!(fixture.stored(&fixture.first), first);
    let saved = fixture.stored(&fixture.second);
    assert_eq!(saved.revision, second.revision + 1);
    assert_eq!(saved.transcript, ["Ren opening", "Ask Ren", "Ren replies"]);
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        fixture.first
    );
}

#[test]
fn changing_character_cancels_pending_generation_and_clears_the_outgoing_story() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let first = fixture.seed(&fixture.first, &["Hana rooftop"], "", &["Offer tea"]);
    let second = fixture.seed(&fixture.second, &["Ren cafe"], "", &["Wave back"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Offer tea"));
    ui.click("story-choice-0");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    ui.click(&format!("story-character-{}", fixture.second));
    let tree = ui.accessibility_json();
    assert!(!named(&tree, "Hana rooftop"));
    wait_for(&mut ui, |tree| {
        named(tree, "Ren cafe") && named(tree, "Wave back")
    });
    let _ = inputs[0].send(Ok(ChatChunk::text(
        r#"{"subtitle":"Late Hana result","topics":["Wrong choice"]}"#,
    )));
    let _ = inputs[0].send(Ok(ChatChunk::finish("stop")));
    ui.frame(DT);
    assert!(!named(&ui.accessibility_json(), "Late Hana result"));
    assert_eq!(fixture.stored(&fixture.first), first);
    assert_eq!(fixture.stored(&fixture.second), second);
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        fixture.first,
        "choosing a story character must not silently change the stage character"
    );
}

#[test]
fn a_deleted_story_selection_cannot_be_reused_on_return_or_after_live_deletion() {
    let mut fixture = Fixture::new(None, true);
    fixture.seed(&fixture.first, &["Hana saved scene"], "", &["Hana choice"]);
    let prior = fixture.seed(&fixture.second, &["Ren saved scene"], "", &["Ren choice"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Hana choice"));
    ui.click(&format!("story-character-{}", fixture.second));
    wait_for(&mut ui, |tree| named(tree, "Ren choice"));
    ui.update(|s, _| s.navigate(anima_app::Screen::Cards));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.delete_card(&fixture.second))
            .unwrap()
    );
    ui.update(|s, _| s.navigate(anima_app::Screen::Story));
    let tree = wait_for(&mut ui, |tree| named(tree, "Hana choice"));
    assert!(!named(&tree, "Ren saved scene"));
    assert_eq!(fixture.stored(&fixture.second), prior);
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.delete_card(&fixture.first))
            .unwrap()
    );
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-select-character").is_some()
    });
    assert!(!named(&tree, "Hana choice"));
    assert!(node(&tree, "story-begin").is_none());
}

#[test]
fn active_character_and_first_card_fallback_load_their_actual_saved_scenes() {
    for use_active in [true, false] {
        let mut fixture = Fixture::new(None, true);
        fixture.seed(&fixture.first, &["Hana saved scene"], "", &["Hana choice"]);
        fixture.seed(&fixture.second, &["Ren saved scene"], "", &["Ren choice"]);
        let selected = if use_active {
            fixture.second.clone()
        } else {
            String::new()
        };
        fixture
            .executor
            .block_on(
                fixture
                    .handle
                    .update::<CardsSettings>(move |s| s.active_card_id = selected),
            )
            .unwrap();
        let expected = if use_active {
            fixture.second.clone()
        } else {
            fixture.executor.block_on(fixture.handle.cards()).unwrap()[0]
                .id
                .clone()
        };
        let mut ui = fixture.app();
        let expected_text = if expected == fixture.first {
            "Hana saved scene"
        } else {
            "Ren saved scene"
        };
        let tree = wait_for(&mut ui, |tree| named(tree, expected_text));
        let other = if expected == fixture.first {
            "Ren saved scene"
        } else {
            "Hana saved scene"
        };
        assert!(!named(&tree, other));
    }
}

#[test]
fn malformed_legacy_state_is_empty_and_bare_strings_are_displayed_without_becoming_choices() {
    for (raw, expected) in [
        (r#""A bare string scene""#, Some("A bare string scene")),
        (r#""Bare opening""#, Some("Bare opening")),
        (r#""Solo line""#, Some("Solo line")),
        (r#""""#, None),
        ("{not valid json", None),
        (r#"["a","b"]"#, None),
        (r#"{"characterId":"c1","mood":"#, None),
    ] {
        let (provider, _inputs) = ControlledProvider::new(0);
        let mut fixture = Fixture::new(Some(provider.clone()), true);
        fixture.select_provider();
        let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
        let repository = DatingSimStateRepo::new(database);
        repository.set(&fixture.first, raw).unwrap();
        let mut ui = fixture.app();
        let tree = wait_for(&mut ui, |tree| {
            node(tree, "story-loading").is_none()
                && (node(tree, "story-empty").is_some()
                    || expected.is_some_and(|text| named(tree, text)))
        });
        if let Some(expected) = expected {
            assert_eq!(count_named(&tree, expected), 1);
            assert!(node(&tree, "story-empty").is_none());
        } else {
            assert!(node(&tree, "story-empty").is_some());
            assert!(!named(&tree, "a"));
            let unreadable = raw != r#""""#;
            assert_eq!(node(&tree, "story-load-error").is_some(), unreadable);
            assert_eq!(node(&tree, "story-begin").is_none(), unreadable);
        }
        assert!(node(&tree, "story-choice-0").is_none());
        assert!(
            provider.requests.lock().unwrap().is_empty(),
            "reading legacy progress never invokes inference"
        );
        assert_eq!(
            repository.get(&fixture.first).unwrap().as_deref(),
            Some(raw),
            "reading legacy progress never rewrites it"
        );
    }
}

#[test]
fn a_premise_requires_explicit_submission_and_cancel_never_invents_a_scene() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let before = fixture.stored(&fixture.first);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-empty").is_some());
    fill(&mut ui, "story-premise", "", "A quiet observatory at dusk");
    assert!(
        provider.requests.lock().unwrap().is_empty(),
        "editing a premise is not consent to invoke the provider"
    );
    ui.click("story-begin");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    assert!(
        provider.requests.lock().unwrap()[0]
            .messages
            .iter()
            .any(|m| m.content.contains("A quiet observatory at dusk"))
    );
    ui.click("story-cancel");
    let _ = inputs[0].send(Ok(ChatChunk::text(
        r#"{"subtitle":"Unwanted scene","topics":["Unwanted choice"]}"#,
    )));
    let _ = inputs[0].send(Ok(ChatChunk::finish("stop")));
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-empty").is_some() && node(tree, "story-loading").is_none()
    });
    assert!(!named(&tree, "Unwanted scene"));
    assert!(node(&tree, "story-choice-0").is_none());
    assert_eq!(fixture.stored(&fixture.first), before);
}

#[test]
fn an_oversize_utf8_premise_must_be_edited_and_retry_never_sends_the_previous_draft() {
    let (provider, inputs) = ControlledProvider::new(2);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-premise").is_some());
    ui.click("story-premise");
    let oversized = "界".repeat(2731);
    ui.key(KeyEvent::from(Key::Text(oversized.clone())));
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert_eq!(value_of(&tree, "story-premise"), oversized);
    assert!(node(&tree, "story-premise-limit").is_some());
    assert!(
        node(&tree, "story-begin")
            .unwrap()
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states
                .iter()
                .any(|state| state.as_str() == Some("disabled")))
    );
    assert!(provider.requests.lock().unwrap().is_empty());
    ui.key(KeyEvent::from(Key::End));
    ui.key(KeyEvent::from(Key::Backspace));
    ui.frame(DT);
    assert!(node(&ui.accessibility_json(), "story-premise-limit").is_none());
    ui.click("story-begin");
    wait_for(&mut ui, |_| !provider.requests.lock().unwrap().is_empty());
    assert_eq!(
        narrative_context(&provider.requests.lock().unwrap()[0]),
        "界".repeat(2730)
    );
    inputs[0]
        .send(Err(LlmError::Provider("refused".into())))
        .unwrap();
    wait_for(&mut ui, |tree| node(tree, "story-retry").is_some());
    fill(&mut ui, "story-premise", "", "!");
    assert!(node(&ui.accessibility_json(), "story-retry").is_none());
    ui.click("story-begin");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 2);
    let revised = format!("{}!", "界".repeat(2730));
    assert_eq!(
        narrative_context(&provider.requests.lock().unwrap()[1]),
        revised
    );
    finish(&inputs[1], "Revised scene", &["Stay"]);
    wait_for(&mut ui, |tree| named(tree, "Stay"));
    assert_eq!(
        fixture.stored(&fixture.first).transcript,
        [revised.as_str(), "Revised scene"]
    );
}

#[test]
fn an_unavailable_provider_reports_an_actionable_failure_without_saving_the_choice() {
    let mut fixture = Fixture::new(None, true);
    let before = fixture.seed(&fixture.first, &["Existing scene"], "", &["Stay"]);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-choice-0").is_some());
    ui.click("story-choice-0");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-generation-error").is_some()
    });
    assert!(node(&tree, "story-provider-setup").is_some());
    assert!(node(&tree, "story-generating").is_none());
    assert!(node(&tree, "story-choice-0").is_none());
    assert_eq!(fixture.stored(&fixture.first), before);
}

#[test]
fn changing_character_discards_an_unsent_premise_without_writing_either_story() {
    let mut fixture = Fixture::new(None, true);
    let first = fixture.stored(&fixture.first);
    let second = fixture.stored(&fixture.second);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-empty").is_some());
    fill(&mut ui, "story-premise", "", "Hana-only draft");
    ui.click(&format!("story-character-{}", fixture.second));
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-empty").is_some() && node(tree, "story-loading").is_none()
    });
    assert_eq!(value_of(&tree, "story-premise"), "");
    assert!(!format!("{tree:?}").contains("Hana-only draft"));
    assert_eq!(fixture.stored(&fixture.first), first);
    assert_eq!(fixture.stored(&fixture.second), second);
}

#[test]
fn a_story_read_failure_is_not_narrative_failure_and_never_displays_raw_storage_details() {
    let mut fixture = Fixture::new(None, true);
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|conn| {
            conn.execute_batch("DROP TABLE dating_sim_state")?;
            Ok(())
        })
        .unwrap();
    let mut ui = fixture.app();
    let tree = wait_for(&mut ui, |tree| node(tree, "story-load-error").is_some());
    assert!(node(&tree, "story-empty").is_some());
    assert!(!named(
        &tree,
        "Write a premise below to begin a scene with your saved provider."
    ));
    assert!(node(&tree, "story-premise").is_none());
    assert!(node(&tree, "story-loading").is_none());
    assert!(node(&tree, "story-generation-error").is_none());
    assert!(node(&tree, "story-choice-0").is_none());
    assert!(!format!("{tree:?}").contains("dating_sim_state"));
}

fn seed_summary_source(fixture: &Fixture) -> String {
    let session = fixture
        .executor
        .block_on(fixture.handle.create_session_with_metadata(
            "Rooftop",
            json!({
                "characterId": fixture.first, "universeId": "univ-tokyo"
            }),
        ))
        .unwrap();
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    let messages = anima_store::MessageRepo::new(database);
    for (id, role, content, at) in [
        ("source-user", "user", "We watched a meteor shower.", 1),
        (
            "source-assistant",
            "assistant",
            "I will remember the bright blue meteor.",
            2,
        ),
    ] {
        messages
            .insert(&anima_store::StoredMessage {
                id: id.into(),
                session_id: session.id.clone(),
                role: role.into(),
                content: content.into(),
                created_at: at,
                metadata: json!({}),
            })
            .unwrap();
    }
    session.id
}

fn summary_row(scope: &MemoryScope, id: &str, content: &str) -> StoredSummary {
    StoredSummary {
        id: id.into(),
        day: "2026-12-20".into(),
        content: content.into(),
        source_session_ids: Vec::new(),
        token_estimate: 3,
        created_at: 1,
        character_id: scope.character_id().map(str::to_owned),
        universe_id: scope.universe_id().map(str::to_owned),
    }
}

#[test]
fn held_confirm_cannot_rebuild_a_remounted_summary_range() {
    fn activate(ui: &mut Runtime<State>, key: &'static str) {
        ui.update(move |_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        ui.frame(DT);
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(DT);
    }

    for (tag, size) in [
        ("story-rebuild-narrow", (390., 844.)),
        ("story-rebuild-desktop", (1280., 800.)),
    ] {
        let (provider, inputs) = ControlledProvider::new(1);
        let mut fixture = Fixture::new(Some(provider.clone()), true);
        fixture.select_provider();
        fixture.seed(&fixture.first, &["Opening story"], "", &[]);
        let session = seed_summary_source(&fixture);
        let scope = MemoryScope::new(Some(&fixture.first), Some("univ-tokyo")).unwrap();
        let prior = summary_row(&scope, "earlier", "Our first rooftop visit.");
        fixture
            .executor
            .block_on(
                fixture
                    .handle
                    .upsert_summaries(scope.clone(), vec![prior.clone()]),
            )
            .unwrap();
        let mut ui = fixture.open("story", size);
        let summaries = || {
            fixture
                .executor
                .block_on(fixture.handle.summaries(scope.clone(), None))
                .unwrap()
        };
        wait_for(&mut ui, |tree| named(tree, "Opening story"));
        activate(&mut ui, "story-tab-summaries");
        wait_for(&mut ui, |tree| named(tree, &prior.content));
        activate(&mut ui, "story-rebuild-all");
        ui.settle_all();
        ui.frame(0.);
        capture::save(&mut ui, "ANIMA_CN_CAPTURE_DIR", "story-page", tag);

        // Do not synthesize a second pointer click: this Down must span both dialogs.
        let (x, y) = hold(&mut ui, "story-rebuild-confirm");
        activate(&mut ui, "story-rebuild-cancel");
        assert!(node(&ui.accessibility_json(), "story-rebuild-confirmation").is_none());
        activate(&mut ui, "story-rebuild-all");
        assert_eq!(ui.find("story-rebuild-confirm"), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(DT);
        let tree = ui.accessibility_json();
        let dialog =
            node(&tree, "story-rebuild-confirmation").expect("old Up accepted new consent");
        assert!(named(dialog, "Rebuild summaries for all days?"));
        assert!(named(
            node(dialog, "story-rebuild-confirm").unwrap(),
            "Rebuild all days"
        ));
        assert!(provider.requests.lock().unwrap().is_empty());
        assert_eq!(summaries(), std::slice::from_ref(&prior));

        ui.click("story-rebuild-confirm");
        wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
        assert!(
            provider.requests.lock().unwrap()[0]
                .messages
                .iter()
                .any(|m| m.content.contains("We watched a meteor shower."))
        );
        let text = "We spotted a blue meteor together.";
        inputs[0].send(Ok(ChatChunk::text(text))).unwrap();
        inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
        wait_for(&mut ui, |tree| named(tree, text));
        let rows = summaries();
        assert_eq!(rows.len(), 2);
        assert!(rows.contains(&prior));
        let saved = rows.iter().find(|row| row.content == text).unwrap();
        assert_eq!(saved.character_id.as_deref(), Some(fixture.first.as_str()));
        assert_eq!(saved.universe_id.as_deref(), Some("univ-tokyo"));
        assert_eq!(saved.source_session_ids, [session]);
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }
}

#[test]
fn refreshing_the_story_disarms_summary_consent() {
    let (provider, _inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let mut story = fixture.seed(&fixture.first, &["Opening story"], "", &[]);
    let next = MemoryScope::new(Some(&fixture.first), Some("univ-kyoto")).unwrap();
    let prior = summary_row(&next, "lanterns", "Lanterns in Kyoto.");
    fixture
        .executor
        .block_on(
            fixture
                .handle
                .upsert_summaries(next.clone(), vec![prior.clone()]),
        )
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Opening story"));
    ui.click("story-tab-summaries");
    wait_for(&mut ui, |tree| {
        node(tree, "story-summaries-empty").is_some()
    });
    for exit in [Some(Key::Escape), Some(Key::BrowserBack), None] {
        ui.click("story-rebuild-today");
        let (x, y) = hold(&mut ui, "story-rebuild-confirm");
        if let Some(key) = exit {
            ui.key(KeyEvent::from(key));
        } else {
            assert!(ui.back_gesture(BackGestureEvent::Cancelled));
            ui.frame(DT);
            assert!(node(&ui.accessibility_json(), "story-rebuild-confirmation").is_some());
            assert!(ui.back_gesture(BackGestureEvent::Committed));
        }
        ui.frame(DT);
        assert_eq!(ui.state.screen, Screen::Story);
        assert!(node(&ui.accessibility_json(), "story-rebuild-confirmation").is_none());

        // Enter alone must reopen Today via the focus returned to its opener.
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(DT);
        assert_eq!(ui.find("story-rebuild-confirm"), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(DT);
        let tree = ui.accessibility_json();
        let dialog = node(&tree, "story-rebuild-confirmation").unwrap();
        assert!(named(dialog, "Rebuild today’s summary?"));
        assert!(named(
            node(dialog, "story-rebuild-confirm").unwrap(),
            "Rebuild today"
        ));
        assert!(provider.requests.lock().unwrap().is_empty());
        ui.click("story-rebuild-cancel");
    }
    ui.click("story-rebuild-yesterday");
    let tree = ui.accessibility_json();
    let dialog = node(&tree, "story-rebuild-confirmation").unwrap();
    assert!(named(dialog, "Fill yesterday’s missing summary?"));
    assert!(named(
        node(dialog, "story-rebuild-confirm").unwrap(),
        "Fill yesterday if missing"
    ));
    let (x, y) = hold(&mut ui, "story-rebuild-confirm");
    let revision = story.revision;
    story.universe_id = Some("univ-kyoto".into());
    fixture
        .executor
        .block_on(fixture.handle.save_story(story, revision))
        .unwrap();
    let tree = wait_for(&mut ui, |tree| named(tree, &prior.content));
    assert!(node(&tree, "story-rebuild-confirmation").is_none());
    ui.pointer_up(x, y);
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(named(&tree, &prior.content));
    assert!(node(&tree, "story-rebuilding").is_none());
    assert!(provider.requests.lock().unwrap().is_empty());
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(next, None))
            .unwrap(),
        [prior]
    );
}

#[test]
fn rebuilding_uses_the_selected_story_universe_and_renders_the_saved_real_summary() {
    let (provider, inputs) = ControlledProvider::new(1);
    let mut fixture = Fixture::new(Some(provider.clone()), true);
    fixture.select_provider();
    let story = fixture.seed(&fixture.first, &["Opening story"], "", &[]);
    seed_summary_source(&fixture);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Opening story"));
    ui.click("story-tab-summaries");
    wait_for(&mut ui, |tree| {
        node(tree, "story-summaries-empty").is_some()
    });
    ui.click("story-rebuild-all");
    assert!(
        provider.requests.lock().unwrap().is_empty(),
        "confirmation must precede provider use"
    );
    ui.click("story-rebuild-confirm");
    wait_for(&mut ui, |_| provider.requests.lock().unwrap().len() == 1);
    assert!(
        provider.requests.lock().unwrap()[0]
            .messages
            .iter()
            .any(|m| m.content.contains("We watched a meteor shower."))
    );
    inputs[0]
        .send(Ok(ChatChunk::text(
            "We shared a meteor shower and remembered a blue meteor.",
        )))
        .unwrap();
    inputs[0].send(Ok(ChatChunk::finish("stop"))).unwrap();
    let tree = wait_for(&mut ui, |tree| {
        named(
            tree,
            "We shared a meteor shower and remembered a blue meteor.",
        )
    });
    assert!(node(&tree, "story-rebuilding").is_none());
    let scope = MemoryScope::new(Some(&fixture.first), Some("univ-tokyo")).unwrap();
    let summaries = fixture
        .executor
        .block_on(fixture.handle.summaries(scope, None))
        .unwrap();
    assert_eq!(
        summaries
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["We shared a meteor shower and remembered a blue meteor."]
    );
    assert_eq!(
        summaries[0].character_id.as_deref(),
        Some(fixture.first.as_str())
    );
    assert_eq!(summaries[0].universe_id.as_deref(), Some("univ-tokyo"));
    assert_eq!(fixture.stored(&fixture.first), story);
}

#[test]
fn story_preferences_save_only_user_edits_and_retain_invalid_numeric_drafts() {
    let mut fixture = Fixture::new(None, true);
    fixture
        .executor
        .block_on(fixture.handle.update::<DatingSimSettings>(|s| {
            s.intimacy_gating = true;
            s.game_mode = "goal_driven".into();
            s.context_depth = 9;
            s.max_score = 23;
            s.max_turns = 31;
            s.lightning_rounds = false;
        }))
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-empty").is_some());
    ui.click("story-tab-settings");
    wait_for(&mut ui, |tree| node(tree, "story-settings-save").is_some());
    ui.click("story-intimacy-gating");
    ui.click("story-mode-open_ended");
    fill(&mut ui, "story-context-depth", "9", "4");
    fill(&mut ui, "story-max-score", "23", "99");
    fill(&mut ui, "story-max-turns", "31", "not a number");
    ui.click("story-settings-save");
    wait_for(&mut ui, |tree| node(tree, "story-settings-error").is_some());
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.settings::<DatingSimSettings>())
            .unwrap()
            .max_score,
        23
    );
    assert_eq!(
        value_of(&ui.accessibility_json(), "story-max-turns"),
        "not a number"
    );
    fixture
        .executor
        .block_on(
            fixture
                .handle
                .update::<DatingSimSettings>(|s| s.lightning_rounds = true),
        )
        .unwrap();
    fill(&mut ui, "story-max-turns", "not a number", "13");
    ui.click("story-settings-save");
    wait_for(&mut ui, |tree| node(tree, "story-settings-saved").is_some());
    let saved = fixture
        .executor
        .block_on(fixture.handle.settings::<DatingSimSettings>())
        .unwrap();
    assert!(!saved.intimacy_gating);
    assert_eq!(
        (
            saved.game_mode.as_str(),
            saved.context_depth,
            saved.max_score,
            saved.max_turns
        ),
        ("open_ended", 4, 99, 13)
    );
    assert!(
        saved.lightning_rounds,
        "a stale editor must not overwrite a preference it did not edit"
    );
}

#[test]
fn summaries_and_journal_retrieval_stay_in_the_selected_story_scope_and_recall_is_honest() {
    let mut fixture = Fixture::new(None, true);
    fixture.seed(&fixture.first, &["Opening"], "", &[]);
    let scope = MemoryScope::new(Some(&fixture.first), Some("univ-tokyo")).unwrap();
    let foreign = MemoryScope::new(Some(&fixture.second), Some("univ-tokyo")).unwrap();
    fixture.executor.block_on(async {
        for (scope, id, content) in [
            (&scope, "own-summary", "Rooftop summary"),
            (&foreign, "foreign-summary", "Private Ren summary"),
        ] {
            fixture
                .handle
                .upsert_summaries(scope.clone(), vec![summary_row(scope, id, content)])
                .await
                .unwrap();
        }
        fixture
            .handle
            .append_journal(
                scope.clone(),
                JournalKind::Note,
                "A rooftop lantern".into(),
                None,
            )
            .await
            .unwrap();
        fixture
            .handle
            .append_journal(
                foreign,
                JournalKind::Note,
                "Private Ren lantern".into(),
                None,
            )
            .await
            .unwrap();
    });
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Opening"));
    ui.click("story-tab-summaries");
    let tree = wait_for(&mut ui, |tree| named(tree, "Rooftop summary"));
    assert!(!named(&tree, "Private Ren summary"));
    let before = fixture
        .executor
        .block_on(fixture.handle.summaries(scope.clone(), None))
        .unwrap();
    ui.click("story-rebuild-all");
    ui.click("story-rebuild-cancel");
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(scope.clone(), None))
            .unwrap(),
        before
    );
    ui.click("story-rebuild-all");
    ui.click("story-rebuild-confirm");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-summaries-error").is_some()
    });
    assert!(named(&tree, "Rooftop summary"));
    assert!(node(&tree, "story-rebuilding").is_none());
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(scope, None))
            .unwrap(),
        before
    );
    ui.click("story-tab-recall");
    fill(&mut ui, "story-recall-query", "", "lantern");
    ui.click("story-recall-search");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "A rooftop lantern") && node(tree, "story-recall-unavailable").is_some()
    });
    assert!(!named(&tree, "Private Ren lantern"));
    assert!(
        node(&tree, "story-recall-empty").is_none(),
        "an absent embedding backend is not an empty successful retrieval"
    );
}

#[test]
fn explicit_evaluation_applies_gated_metrics_rejects_invalid_input_and_never_generates() {
    let mut fixture = Fixture::new(None, true);
    fixture.seed(&fixture.first, &["Saved story"], "Saved story", &["Stay"]);
    fixture
        .executor
        .block_on(
            fixture
                .handle
                .update::<DatingSimSettings>(|s| s.intimacy_gating = false),
        )
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "story-evaluate").is_some());

    fill(&mut ui, "story-evaluation", "", "private invalid text");
    ui.click("story-evaluate");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "story-evaluation-error").is_some()
    });
    assert!(named(
        &tree,
        "This payload couldn’t be evaluated. Use an intimacy, tension, or mood change; nothing has changed."
    ));
    assert!(!named(&tree, "private invalid text"));
    assert_eq!(fixture.stored(&fixture.first).transcript, ["Saved story"]);
    assert_eq!(fixture.stored(&fixture.first).intimacy, Some(42.5));
    assert_eq!(fixture.stored(&fixture.first).revision, 1);

    fill(
        &mut ui,
        "story-evaluation",
        "private invalid text",
        r#"{"intimacyChange":8,"tensionChange":-4,"mood":"calm"}"#,
    );
    ui.click("story-evaluate");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Mood: 30 · Intimacy: 42.5 · Tension: 46")
    });
    assert!(named(&tree, "Emotion: calm"));
    let saved = fixture.stored(&fixture.first);
    assert_eq!((saved.intimacy, saved.tension), (Some(42.5), 46.0));
    assert_eq!(saved.emotion.as_deref(), Some("calm"));
    assert_eq!(saved.transcript, ["Saved story"]);

    fixture
        .executor
        .block_on(
            fixture
                .handle
                .update::<DatingSimSettings>(|s| s.intimacy_gating = true),
        )
        .unwrap();
    fill(
        &mut ui,
        "story-evaluation",
        r#"{"intimacyChange":8,"tensionChange":-4,"mood":"calm"}"#,
        r#"{"intimacyChange":8,"tensionChange":-4}"#,
    );
    ui.click("story-evaluate");
    wait_for(&mut ui, |tree| {
        named(tree, "Mood: 30 · Intimacy: 50.5 · Tension: 42")
    });
    assert_eq!(fixture.stored(&fixture.first).intimacy, Some(50.5));

    // An evaluation written elsewhere reaches the page without touching the transcript.
    fixture
        .executor
        .block_on(fixture.handle.evaluate_story(
            &fixture.first,
            fixture.stored(&fixture.first).revision,
            r#"{"tensionChange":10}"#.into(),
        ))
        .unwrap();
    wait_for(&mut ui, |tree| {
        named(tree, "Mood: 30 · Intimacy: 50.5 · Tension: 52")
    });
    let saved = fixture.stored(&fixture.first);
    assert_eq!((saved.intimacy, saved.tension), (Some(50.5), 52.0));
    assert_eq!(saved.transcript, ["Saved story"]);
}

#[test]
fn event_history_clear_requires_confirmation_and_does_not_change_saved_story() {
    let mut fixture = Fixture::new(None, true);
    let before = fixture.seed(&fixture.first, &["Saved story"], "", &["Stay"]);
    fixture
        .executor
        .block_on(fixture.handle.append_event(AiriSystemEvent {
            id: "memory-event".into(),
            timestamp: 1,
            iso_time: String::new(),
            category: EventCategory::Memory,
            event_type: "summary".into(),
            source: "memory".into(),
            text_summary: "A summary was rebuilt".into(),
            autonomous: None,
            payload: None,
            inspectable: None,
        }))
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Saved story"));
    ui.click("story-tab-events");
    wait_for(&mut ui, |tree| named(tree, "A summary was rebuilt"));
    ui.click("story-events-clear");
    wait_for(&mut ui, |tree| {
        node(tree, "story-clear-confirmation").is_some()
    });
    ui.click("story-events-clear-cancel");
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.recent_events(50))
            .unwrap()
            .len(),
        1
    );
    ui.click("story-events-clear");
    ui.click("story-events-clear-confirm");
    let tree = wait_for(&mut ui, |tree| node(tree, "story-events-empty").is_some());
    assert!(!named(&tree, "A summary was rebuilt"));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.recent_events(50))
            .unwrap()
            .is_empty()
    );
    assert_eq!(fixture.stored(&fixture.first), before);
}
