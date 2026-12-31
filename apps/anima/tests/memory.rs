// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

#[path = "support/capture.rs"]
mod capture;

use anima_core::memory::{JournalKind, format_local_day_key};
use anima_core::settings::{CardsSettings, ThemeSettings};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::cards::CardFlag;
use anima_runtime::memory::{MemoryCancellation, MemoryScope};
use anima_runtime::{ProfilePaths, Runtime as MemoryRuntime, RuntimeHandle};
use anima_store::{
    Database, MessageRepo, SessionRepo, StoredEchoChip, StoredMessage, StoredSummary,
};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Runtime};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

const SIZE: (f32, f32) = (980.0, 2400.0);
const DT: f64 = 1.0 / 60.0;

struct Fixture {
    _directory: tempfile::TempDir,
    executor: tokio::runtime::Runtime,
    runtime: Option<MemoryRuntime>,
    handle: RuntimeHandle,
    paths: ProfilePaths,
    scope: MemoryScope,
    other_universe: MemoryScope,
    other_character: MemoryScope,
}

impl Fixture {
    fn new() -> Self {
        Self::with_provider(None)
    }

    fn with_provider(provider: Option<Arc<dyn ChatProvider>>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let runtime = match provider {
            Some(provider) => MemoryRuntime::open_with_providers(
                paths.clone(),
                HashMap::from([("controlled".into(), provider)]),
            ),
            None => MemoryRuntime::open(paths.clone()),
        }
        .unwrap();
        let handle = runtime.handle();
        let scope = executor.block_on(async {
            let card = handle
                .create_card(
                    "Aria",
                    json!({
                        "spec": "chara_card_v2", "data": {"name": "Aria"}
                    })
                    .to_string(),
                )
                .await
                .unwrap();
            handle
                .update::<CardsSettings>(move |settings| settings.active_card_id = card.id.clone())
                .await
                .unwrap();
            let card = handle
                .settings::<CardsSettings>()
                .await
                .unwrap()
                .active_card_id;
            let session = handle
                .create_session_with_metadata(
                    "Observatory",
                    json!({
                        "characterId": card, "universeId": "observatory"
                    }),
                )
                .await
                .unwrap();
            handle.activate_session(Some(&session.id)).await.unwrap();
            MemoryScope::new(Some(&card), Some("observatory")).unwrap()
        });
        let other_universe = MemoryScope::new(scope.character_id(), Some("market")).unwrap();
        let other_character =
            MemoryScope::new(Some("other-character"), Some("observatory")).unwrap();
        Self {
            _directory: directory,
            executor,
            runtime: Some(runtime),
            handle,
            paths,
            scope,
            other_universe,
            other_character,
        }
    }

    fn app(&mut self) -> Runtime<anima_app::State> {
        self.app_at(SIZE)
    }

    fn app_at(&mut self, size: (f32, f32)) -> Runtime<anima_app::State> {
        let _entered = self.executor.enter();
        let app = anima_app::test_app_with_runtime("memory", size, self.runtime.take().unwrap());
        let mut ui = app.headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        ui.frame(0.0);
        ui
    }

    fn note(&self, scope: &MemoryScope, text: &str, kind: JournalKind) -> String {
        self.executor
            .block_on(
                self.handle
                    .append_journal(scope.clone(), kind, text.into(), None),
            )
            .unwrap()
    }

    fn entries(&self, scope: &MemoryScope) -> Vec<anima_store::StoredJournalEntry> {
        self.executor
            .block_on(self.handle.search_journal(
                scope.clone(),
                "",
                None,
                MemoryCancellation::default(),
            ))
            .unwrap()
            .entries
    }

    fn summary(&self, id: &str, day: &str, content: &str) {
        self.put_summary(&self.scope, id, day, content, 1);
    }

    fn put_summary(&self, scope: &MemoryScope, id: &str, day: &str, content: &str, tokens: i64) {
        self.executor
            .block_on(self.handle.upsert_summaries(
                scope.clone(),
                vec![StoredSummary {
                    id: id.into(),
                    day: day.into(),
                    content: content.into(),
                    source_session_ids: vec!["s1".into()],
                    token_estimate: tokens,
                    created_at: 1_764_000_000_000_000,
                    character_id: scope.character_id().map(str::to_owned),
                    universe_id: scope.universe_id().map(str::to_owned),
                }],
            ))
            .unwrap();
    }

    fn summaries(&self, scope: &MemoryScope) -> Vec<StoredSummary> {
        self.executor
            .block_on(self.handle.summaries(scope.clone(), None))
            .unwrap()
    }

    fn summary_sql(&self, sql: &str) {
        Database::open(&self.paths.data.join("airi.sqlite"))
            .unwrap()
            .with_connection(|connection| {
                connection.execute_batch(sql)?;
                Ok(())
            })
            .unwrap();
    }

    fn chip(&self, id: &str, content: &str) {
        self.executor
            .block_on(self.handle.upsert_echo_chip(
                self.scope.clone(),
                StoredEchoChip {
                    id: id.into(),
                    character_id: self.scope.character_id().unwrap().into(),
                    universe_id: self.scope.universe_id().map(str::to_owned),
                    chip_json: json!({"content": content, "type": "mood"}).to_string(),
                    created_at: 1,
                },
            ))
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

fn named(tree: &Value, text: &str) -> bool {
    tree.get("name").and_then(Value::as_str) == Some(text)
        || tree
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|children| children.iter().any(|child| named(child, text)))
}

fn wait_for(ui: &mut Runtime<anima_app::State>, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if predicate(&tree) {
            return tree;
        }
        assert!(
            Instant::now() < deadline,
            "memory view did not reach the expected state: {tree:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn fill(ui: &mut Runtime<anima_app::State>, key: &str, previous: &str, value: &str) {
    ui.click(key);
    ui.key(KeyEvent::from(Key::End));
    for _ in previous.chars() {
        ui.key(KeyEvent::from(Key::Backspace));
    }
    for ch in value.chars() {
        ui.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    ui.frame(DT);
}

fn input<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    fn value(tree: &Value) -> Option<&str> {
        tree.get("value")
            .and_then(Value::as_str)
            .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
    }
    value(node(tree, key)?)
}

fn has_state(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

fn summary_ids(fixture: &Fixture) -> Vec<String> {
    let mut ids = fixture
        .summaries(&fixture.scope)
        .into_iter()
        .map(|summary| summary.id)
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn activate(ui: &mut Runtime<anima_app::State>, key: &str) {
    let key = key.to_owned();
    ui.update(move |_, tx| {
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    ui.frame(DT);
    ui.key(KeyEvent::from(Key::Enter));
    ui.frame(DT);
}

const TODAY: &str = "memory-rebuild-today";
const YESTERDAY: &str = "memory-rebuild-yesterday";
const REVIEW: &str = "memory-rebuild-dialog";
const CONFIRM: &str = "memory-rebuild-confirm";
const DISMISS: &str = "memory-rebuild-dismiss";
const STOP: &str = "memory-rebuild-cancel";

struct SummaryCall {
    request: ChatRequest,
    chunks: mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
}

impl SummaryCall {
    fn finish(self, summary: &str) {
        self.chunks.send(Ok(ChatChunk::text(summary))).unwrap();
        self.chunks.send(Ok(ChatChunk::finish("stop"))).unwrap();
    }
}

struct SummaryProvider(mpsc::UnboundedSender<SummaryCall>);

#[async_trait::async_trait]
impl ChatProvider for SummaryProvider {
    fn id(&self) -> &str {
        "controlled"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(Vec::new())
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        let (chunks, receiver) = mpsc::unbounded_channel();
        self.0
            .send(SummaryCall { request, chunks })
            .map_err(|_| LlmError::Provider("unexpected summary request".into()))?;
        Ok(Box::pin(futures_util::stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) },
        )))
    }
}

fn summary_provider() -> (Fixture, mpsc::UnboundedReceiver<SummaryCall>) {
    let (sender, calls) = mpsc::unbounded_channel();
    let fixture = Fixture::with_provider(Some(Arc::new(SummaryProvider(sender))));
    fixture
        .executor
        .block_on(
            fixture
                .handle
                .select_provider("controlled", "summary-model"),
        )
        .unwrap();
    (fixture, calls)
}

// Each session spans both local-day buckets. A partial owner is not Legacy.
fn seed_summary_history(fixture: &Fixture) -> [String; 2] {
    let db = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    // The preceding local date may be less or more than 24 hours away at a DST change.
    let today = format_local_day_key(now);
    let (yesterday, previous_day) = (1..=48)
        .find_map(|hours| {
            let instant = now - hours * 3_600_000;
            let day = format_local_day_key(instant);
            (day != today).then_some((instant, day))
        })
        .expect("an instant on the previous local day");
    let days = [now, yesterday];
    let card = fixture.scope.character_id().unwrap();
    for (id, metadata) in [
        ("legacy", json!({})),
        ("private-card", json!({"characterId": card})),
        ("private-universe", json!({"universeId": "observatory"})),
        (
            "private-both",
            json!({"characterId": card, "universeId": "observatory"}),
        ),
    ] {
        sessions.create(id, id).unwrap();
        sessions.update(id, None, Some(&metadata)).unwrap();
        for (created_at, marker) in days.into_iter().zip(["sunrise", "moonrise"]) {
            messages
                .insert(&StoredMessage {
                    id: format!("{id}-{marker}"),
                    session_id: id.into(),
                    role: "user".into(),
                    content: format!("{id} at {marker}"),
                    created_at,
                    metadata: json!({}),
                })
                .unwrap();
        }
    }
    [today, previous_day]
}

fn legacy_summaries(fixture: &mut Fixture, size: (f32, f32)) -> Runtime<anima_app::State> {
    let mut ui = fixture.app_at(size);
    wait_for(&mut ui, |tree| node(tree, "memory-journal-body").is_some());
    activate(&mut ui, "memory-tab-summaries");
    for scope in ["memory-scope-character", "memory-scope-legacy"] {
        let tree = wait_for(&mut ui, |tree| {
            node(tree, "memory-summaries-body").is_some()
        });
        assert!(node(&tree, TODAY).is_none() && node(&tree, YESTERDAY).is_none());
        activate(&mut ui, scope);
    }
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "memory-summaries-body").is_some()
    });
    assert!(named(node(&tree, TODAY).unwrap(), "Rebuild Today"));
    assert!(named(node(&tree, YESTERDAY).unwrap(), "Ensure Yesterday"));
    ui
}

fn confirm_rebuild(ui: &mut Runtime<anima_app::State>, action: &str) {
    activate(ui, action);
    let tree = ui.accessibility_json();
    let review = node(&tree, REVIEW).expect("confirmation before provider use");
    let (title, retention) = if action == TODAY {
        (
            "Rebuild Today?",
            "Retention may remove older global summaries.",
        )
    } else {
        ("Ensure Yesterday?", "No older summaries are removed.")
    };
    assert!(named(review, title));
    let disclosure = review.to_string();
    for detail in [
        "selected chat provider",
        "no character and no universe",
        "visible to all characters",
        retention,
    ] {
        assert!(
            disclosure.contains(detail),
            "missing review detail: {detail}"
        );
    }
    activate(ui, CONFIRM);
}

fn pending_summary(
    ui: &mut Runtime<anima_app::State>,
    calls: &mut mpsc::UnboundedReceiver<SummaryCall>,
) -> SummaryCall {
    let tree = wait_for(ui, |_| !calls.is_empty());
    assert!(node(&tree, "memory-rebuild-progress").is_some());
    assert!(named(node(&tree, STOP).unwrap(), "Stop"));
    calls.try_recv().unwrap()
}

#[test]
fn legacy_rebuild_today_and_ensure_yesterday_use_only_untagged_history() {
    let (mut fixture, mut calls) = summary_provider();
    let [today, yesterday] = seed_summary_history(&fixture);
    fixture.summary("private", &yesterday, "Character-only summary");
    let mut ui = legacy_summaries(&mut fixture, SIZE);
    for (action, day, included, excluded, result) in [
        (TODAY, today, "sunrise", "moonrise", "A bright morning."),
        (
            YESTERDAY,
            yesterday,
            "moonrise",
            "sunrise",
            "A clear evening.",
        ),
    ] {
        confirm_rebuild(&mut ui, action);
        let call = pending_summary(&mut ui, &mut calls);
        let messages = &call.request.messages;
        assert!(
            messages
                .iter()
                .any(|m| m.content.contains(&format!("legacy at {included}")))
        );
        assert!(
            messages
                .iter()
                .all(|m| !m.content.contains("private-") && !m.content.contains(excluded))
        );
        call.finish(result);
        let tree = wait_for(&mut ui, |tree| {
            named(tree, result) && node(tree, "memory-status").is_some()
        });
        assert!(!named(&tree, "Character-only summary"));
        assert!(node(&tree, STOP).is_none());
        let rows = fixture.summaries(&MemoryScope::default());
        let row = rows.iter().find(|row| row.day == day).unwrap();
        assert_eq!(row.content, result);
        assert_eq!(row.source_session_ids, ["legacy"]);
        assert!(row.character_id.is_none() && row.universe_id.is_none());
    }
    let before = fixture.summaries(&MemoryScope::default());
    assert_eq!(before.len(), 2);
    confirm_rebuild(&mut ui, YESTERDAY);
    let tree = wait_for(&mut ui, |tree| named(tree, "No new yesterday summary."));
    assert!(named(&tree, "A bright morning.") && named(&tree, "A clear evening."));
    assert!(calls.is_empty());
    assert_eq!(fixture.summaries(&MemoryScope::default()), before);
    assert!(
        fixture
            .summaries(&fixture.scope)
            .iter()
            .any(|row| row.id == "private" && row.content == "Character-only summary")
    );
}

fn capture_rebuild(ui: &mut Runtime<anima_app::State>, layout: &str, review: bool) {
    let (scene, bounds, keys) = if review {
        ("confirmation", "memory-page", [DISMISS, CONFIRM])
    } else {
        ui.update(|_, tx| tx.scroll_into_view(YESTERDAY));
        ui.frame(DT);
        ("actions", "memory-scroll", [TODAY, YESTERDAY])
    };
    ui.settle_all();
    ui.frame(0.);
    let elements = ui.elements();
    let live = |key: &str| {
        elements
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .unwrap()
    };
    let [left, top, width, height] = live(bounds).rect;
    let [first, second] = keys.map(|key| {
        let button = live(key);
        let [x, y, w, h] = button.rect;
        assert!(
            w >= 48.
                && h >= 48.
                && x >= left
                && y >= top
                && x + w <= left + width
                && y + h <= top + height,
            "{layout}: clipped {key}"
        );
        for (visible, raw) in button.visible.into_iter().zip(button.rect) {
            assert!((visible - raw).abs() < 0.5, "{layout}: clipped {key}");
        }
        button.rect
    });
    assert!(first[0] + first[2] <= second[0] || first[1] + first[3] <= second[1]);
    capture::save(
        ui,
        "ANIMA_CN_CAPTURE_DIR",
        "memory-page",
        &format!("memory-rebuild-{layout}-{scene}"),
    );
}

#[test]
fn legacy_rebuild_review_requires_fresh_consent_on_phone_and_desktop() {
    for (layout, size) in [("phone", (390., 844.)), ("desktop", (900., 900.))] {
        let (mut fixture, mut calls) = summary_provider();
        seed_summary_history(&fixture);
        let mut ui = legacy_summaries(&mut fixture, size);
        capture_rebuild(&mut ui, layout, false);
        for exit in [Some(Key::Escape), Some(Key::BrowserBack), None] {
            activate(&mut ui, YESTERDAY);
            assert!(node(&ui.accessibility_json(), REVIEW).is_some());
            if let Some(key) = exit {
                ui.key(KeyEvent::from(key));
            } else {
                assert!(ui.back_gesture(BackGestureEvent::Cancelled));
                ui.frame(DT);
                assert!(node(&ui.accessibility_json(), REVIEW).is_some());
                assert!(ui.back_gesture(BackGestureEvent::Committed));
            }
            ui.frame(DT);
            assert_eq!(ui.state.screen, anima_app::Screen::Memory);
            assert!(has_state(&ui.accessibility_json(), YESTERDAY, "focused"));
        }
        activate(&mut ui, TODAY);
        capture_rebuild(&mut ui, layout, true);
        let (x, y) = ui.find(CONFIRM).unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.frame(DT);
        assert!(ui.pressing());
        activate(&mut ui, DISMISS);
        assert!(has_state(&ui.accessibility_json(), TODAY, "focused"));
        activate(&mut ui, TODAY);
        ui.settle_all();
        ui.frame(0.);
        assert_eq!(ui.find(CONFIRM), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(DT);
        assert!(node(&ui.accessibility_json(), REVIEW).is_some());
        assert!(calls.is_empty());
        assert!(fixture.summaries(&MemoryScope::default()).is_empty());
        activate(&mut ui, CONFIRM);
        pending_summary(&mut ui, &mut calls).finish("Deliberately confirmed.");
        wait_for(&mut ui, |tree| named(tree, "Deliberately confirmed."));
        assert!(calls.is_empty());
        ui.key(KeyEvent::from(Key::BrowserBack));
        ui.frame(DT);
        assert_ne!(ui.state.screen, anima_app::Screen::Memory);
    }
}

#[test]
fn legacy_rebuild_cancellation_retires_the_provider_stream() {
    let (mut fixture, mut calls) = summary_provider();
    seed_summary_history(&fixture);
    let mut ui = legacy_summaries(&mut fixture, SIZE);
    confirm_rebuild(&mut ui, TODAY);
    let first = pending_summary(&mut ui, &mut calls);
    let (x, y) = ui.find(STOP).unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(DT);
    assert!(ui.pressing());
    activate(&mut ui, STOP);
    wait_for(&mut ui, |tree| {
        first.chunks.is_closed() && named(tree, "Rebuild stopped.")
    });
    assert!(
        first
            .chunks
            .send(Ok(ChatChunk::text("Late result")))
            .is_err()
    );
    assert!(fixture.summaries(&MemoryScope::default()).is_empty());
    confirm_rebuild(&mut ui, TODAY);
    let next = pending_summary(&mut ui, &mut calls);
    assert_eq!(ui.find(STOP), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    assert!(node(&ui.accessibility_json(), STOP).is_some());
    next.finish("Replacement summary.");
    wait_for(&mut ui, |tree| named(tree, "Replacement summary."));
    let saved = fixture.summaries(&MemoryScope::default());
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].content, "Replacement summary.");
    confirm_rebuild(&mut ui, YESTERDAY);
    let outgoing = pending_summary(&mut ui, &mut calls);
    activate(&mut ui, "memory-scope-character");
    let tree = wait_for(&mut ui, |tree| {
        outgoing.chunks.is_closed() && node(tree, "memory-summaries-body").is_some()
    });
    assert!(node(&tree, TODAY).is_none() && node(&tree, STOP).is_none());
    assert!(node(&tree, "memory-status").is_none());
    assert_eq!(fixture.summaries(&MemoryScope::default()), saved);
}

#[test]
fn legacy_rebuild_unavailable_keeps_saved_summaries() {
    let mut fixture = Fixture::new();
    let [today, _] = seed_summary_history(&fixture);
    let scope = MemoryScope::default();
    fixture.put_summary(&scope, "existing", &today, "Keep this summary", 4);
    let before = fixture.summaries(&scope);
    let mut ui = legacy_summaries(&mut fixture, SIZE);
    confirm_rebuild(&mut ui, TODAY);
    let tree = wait_for(&mut ui, |tree| {
        named(
            tree,
            "Select a chat provider and model before rebuilding summaries.",
        )
    });
    assert!(named(&tree, "Keep this summary"));
    assert!(node(&tree, STOP).is_none() && node(&tree, "memory-status").is_none());
    assert_eq!(fixture.summaries(&scope), before);
}

#[test]
fn summary_scope_switch_renders_the_selected_owner_and_clears_previous_summaries() {
    let mut fixture = Fixture::new();
    fixture.summary("alpha-summary", "2026-12-16", "Summary for alpha");
    let beta = fixture
        .executor
        .block_on(fixture.handle.create_card(
            "Beta",
            json!({"spec": "chara_card_v2", "data": {"name": "Beta"}}).to_string(),
        ))
        .unwrap();
    let beta_scope = MemoryScope::new(Some(&beta.id), Some("observatory")).unwrap();
    fixture.put_summary(
        &beta_scope,
        "beta-summary",
        "2026-12-17",
        "Summary for beta",
        12,
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    ui.click("memory-tab-summaries");
    let tree = ui.accessibility_json();
    assert!(named(&tree, "Summary for alpha"));
    assert!(named(&tree, "2026-12-16"));
    assert!(!named(&tree, "Summary for beta"));

    ui.click("memory-scope-legacy");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-summary-empty").is_some());
    assert!(!named(&tree, "Summary for alpha"));
    assert!(!named(&tree, "Summary for beta"));
    ui.click("memory-scope-character");
    let tree = wait_for(&mut ui, |tree| named(tree, "Summary for alpha"));
    assert!(named(&tree, "2026-12-16"));
    assert!(!named(&tree, "Summary for beta"));

    fixture
        .executor
        .block_on(fixture.handle.update::<CardsSettings>(move |settings| {
            settings.active_card_id = beta.id.clone();
        }))
        .unwrap();
    let tree = wait_for(&mut ui, |tree| named(tree, "Summary for beta"));
    assert!(named(&tree, "2026-12-17"));
    assert!(!named(&tree, "Summary for alpha"));
    assert!(!named(&tree, "2026-12-16"));
}

#[test]
fn explicit_journal_search_filters_and_bounds_real_scoped_results() {
    let mut fixture = Fixture::new();
    let mut matches = Vec::new();
    for index in 0..51 {
        matches.push(fixture.note(
            &fixture.scope,
            &format!("milestone {index:02}"),
            JournalKind::Milestone,
        ));
    }
    fixture.note(&fixture.scope, "A quiet tea note", JournalKind::Note);
    fixture.note(
        &fixture.other_universe,
        "milestone in another universe",
        JournalKind::Note,
    );
    fixture.note(
        &fixture.other_character,
        "milestone for another character",
        JournalKind::Note,
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "A quiet tea note"));
    fill(&mut ui, "memory-search", "", "milestone");
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "memory-loading").is_none() && named(tree, "milestone 50")
    });
    assert_eq!(input(&tree, "memory-search"), Some("milestone"));
    for id in matches.iter().skip(1) {
        assert!(node(&tree, &format!("memory-journal-row-{id}")).is_some());
    }
    assert!(node(&tree, &format!("memory-journal-row-{}", matches[0])).is_none());
    assert!(!named(&tree, "A quiet tea note"));
    assert!(!named(&tree, "milestone in another universe"));
    assert!(!named(&tree, "milestone for another character"));
}

const SEARCH_FAILURE: &str = "Journal search failed. Try Search again or refresh this scope.";

fn break_journal_read(fixture: &Fixture, id: &str) -> (Database, i64) {
    let created_at = fixture
        .entries(&fixture.scope)
        .into_iter()
        .find(|row| row.id == id)
        .unwrap()
        .created_at;
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute(
                "update journal_entries set created_at = 'SECRET journal read detail' where id = ?1",
                [id],
            )?;
            Ok(())
        })
        .unwrap();
    (database, created_at)
}

fn restore_journal_read(database: &Database, id: &str, created_at: i64) {
    database
        .with_connection(|connection| {
            connection.execute(
                "update journal_entries set created_at = ?1 where id = ?2",
                anima_store::params![created_at, id],
            )?;
            Ok(())
        })
        .unwrap();
}

fn assert_failed_search(tree: &Value, query: &str) {
    assert_eq!(input(tree, "memory-search"), Some(query));
    assert!(named(tree, SEARCH_FAILURE));
    assert!(node(tree, "memory-search-submit").is_some());
    assert!(!has_state(tree, "memory-search-submit", "disabled"));
    assert!(node(tree, "memory-loading").is_none());
    assert!(node(tree, "memory-journal-empty").is_none());
    assert!(node(tree, "memory-journal-save").is_none());
    assert!(!tree.to_string().contains("SECRET journal read detail"));
}

fn failed_search(ui: &mut Runtime<anima_app::State>, query: &str) -> Value {
    let tree = wait_for(ui, |tree| node(tree, "memory-error").is_some());
    assert_failed_search(&tree, query);
    tree
}

fn like_card_and_await_repaint(fixture: &Fixture, ui: &mut Runtime<anima_app::State>) {
    let card = fixture.scope.character_id().unwrap();
    let flags = fixture
        .executor
        .block_on(fixture.handle.set_card_flag(card, CardFlag::Liked(true)))
        .unwrap();
    assert!(flags.liked);

    // The shell processes events in order and serializes snapshot reloads. A later
    // theme repaint proves the flag invalidation has reached this window too.
    let theme = fixture
        .executor
        .block_on(fixture.handle.update::<ThemeSettings>(|t| t.dark = !t.dark))
        .unwrap();
    let expected = anima_app::theme::Theme::at_millis(&theme, ui.reduced_motion(), 0).bg;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        ui.frame(DT);
        if ui.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("memory-page")
                && el.effective_fill == Some(expected)
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Memory did not repaint after Like"
        );
        std::thread::yield_now();
    }
}

#[test]
fn failed_debounced_journal_search_keeps_query_and_retries_from_search() {
    let mut fixture = Fixture::new();
    let id = fixture.note(&fixture.scope, "xy at the observatory", JournalKind::Note);
    fixture.note(&fixture.scope, "x alone", JournalKind::Note);
    fixture.note(
        &fixture.other_universe,
        "xy at the market",
        JournalKind::Note,
    );
    fixture.note(&fixture.other_character, "xy elsewhere", JournalKind::Note);
    let mut ui = fixture.app_at((900., 1100.));
    wait_for(&mut ui, |tree| named(tree, "xy at the observatory"));
    let (database, created_at) = break_journal_read(&fixture, &id);

    fill(&mut ui, "memory-search", "", "x");
    let tree = failed_search(&mut ui, "x");
    assert!(has_state(
        node(&tree, "memory-search").unwrap(),
        "input",
        "focused"
    ));
    assert!(!named(&tree, "xy at the observatory"));
    assert!(!named(&tree, "x alone"));

    // Keep typing without refocusing. The second read must fail independently.
    ui.key(KeyEvent::from(Key::Text("y".into())));
    ui.frame(DT);
    let pending = ui.accessibility_json();
    assert_eq!(input(&pending, "memory-search"), Some("xy"));
    assert!(node(&pending, "memory-error").is_none());
    let tree = failed_search(&mut ui, "xy");
    assert!(has_state(
        node(&tree, "memory-search").unwrap(),
        "input",
        "focused"
    ));
    assert!(!named(&tree, "xy at the observatory"));

    like_card_and_await_repaint(&fixture, &mut ui);
    let tree = ui.accessibility_json();
    assert_failed_search(&tree, "xy");
    assert!(has_state(
        node(&tree, "memory-search").unwrap(),
        "input",
        "focused"
    ));
    assert!(!named(&tree, "xy at the observatory"));
    assert!(!named(&tree, "x alone"));
    ui.settle_all();
    ui.frame(0.0);
    assert!(ui.elements().iter().any(|el| {
        el.key.as_deref() == Some("memory-error") && !el.exiting && el.opacity > 0.0
    }));
    capture::save(
        &mut ui,
        "ANIMA_CF_CAPTURE_DIR",
        "memory-page",
        "cf3-memory-repeated-failure",
    );

    restore_journal_read(&database, &id, created_at);
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| named(tree, "xy at the observatory"));
    // The accessibility tree omits exiting paint. Check the first recovered frame, before settling.
    assert!(
        !ui.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("memory-error") && el.opacity > 0.0),
        "the previous error must not paint over Refresh when the scope returns"
    );
    assert_eq!(input(&tree, "memory-search"), Some("xy"));
    assert!(node(&tree, "memory-error").is_none());
    assert!(node(&tree, "memory-loading").is_none());
    assert!(node(&tree, &format!("memory-journal-row-{id}")).is_some());
    assert!(!named(&tree, "x alone"));
    assert!(!named(&tree, "xy at the market"));
    assert!(!named(&tree, "xy elsewhere"));
    ui.settle_all();
    ui.frame(0.0);
    assert!(
        !ui.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("memory-error"))
    );
    capture::save(
        &mut ui,
        "ANIMA_CF_CAPTURE_DIR",
        "memory-page",
        "cf3-memory-search-recovered",
    );
}

#[test]
fn failed_journal_search_retry_does_not_carry_the_query_across_scope_changes() {
    let mut fixture = Fixture::new();
    let id = fixture.note(
        &fixture.scope,
        "Private observatory text",
        JournalKind::Note,
    );
    fixture.note(&MemoryScope::default(), "Legacy note", JournalKind::Note);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "Private observatory text"));
    let (database, created_at) = break_journal_read(&fixture, &id);
    fill(&mut ui, "memory-search", "", "Private");
    failed_search(&mut ui, "Private");
    ui.click("memory-scope-legacy");
    let tree = wait_for(&mut ui, |tree| named(tree, "Legacy note"));
    assert!(node(&tree, "memory-error").is_none());
    assert!(!tree.to_string().contains("Private"));
    assert!(node(&tree, "memory-search").is_some());
    assert!(input(&tree, "memory-search").unwrap_or_default().is_empty());
    restore_journal_read(&database, &id, created_at);
    ui.click("memory-scope-conversation");
    let tree = wait_for(&mut ui, |tree| named(tree, "Private observatory text"));
    assert!(node(&tree, "memory-search").is_some());
    assert!(input(&tree, "memory-search").unwrap_or_default().is_empty());
    assert!(!named(&tree, "Legacy note"));
    assert!(node(&tree, "memory-error").is_none());
}

#[test]
fn failed_journal_search_preserves_query_hides_details_and_refresh_recovers() {
    let mut fixture = Fixture::new();
    let id = fixture.note(&fixture.scope, "A searchable local note", JournalKind::Note);
    fixture.note(
        &fixture.other_character,
        "A searchable foreign note",
        JournalKind::Note,
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "A searchable local note"));
    let (database, created_at) = break_journal_read(&fixture, &id);
    fill(&mut ui, "memory-search", "", "searchable");
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(&tree, SEARCH_FAILURE));
    assert!(node(&tree, "memory-loading").is_none());
    assert!(node(&tree, "memory-journal-empty").is_none());
    assert!(!format!("{tree:?}").contains("SECRET journal read detail"));
    restore_journal_read(&database, &id, created_at);
    ui.click("memory-refresh");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "memory-loading").is_none() && named(tree, "A searchable local note")
    });
    assert_eq!(input(&tree, "memory-search"), Some("searchable"));
    assert!(node(&tree, "memory-error").is_none());
    assert!(!named(&tree, "A searchable foreign note"));
    assert_eq!(fixture.entries(&fixture.scope)[0].id, id);
}

#[test]
fn journal_search_clear_append_and_confirmed_delete_use_the_conversation_scope() {
    let mut fixture = Fixture::new();
    fixture.note(
        &fixture.scope,
        "Met Aria at the observatory",
        JournalKind::Milestone,
    );
    fixture.note(&fixture.scope, "Bought green tea", JournalKind::Note);
    fixture.note(
        &fixture.other_universe,
        "Private market observatory",
        JournalKind::Note,
    );
    let foreign = fixture.note(
        &fixture.other_character,
        "Private character observatory",
        JournalKind::Note,
    );
    let mut ui = fixture.app();
    let tree = wait_for(&mut ui, |tree| named(tree, "Bought green tea"));
    assert!(!named(&tree, "Private market observatory"));
    assert!(!named(&tree, "Private character observatory"));

    fill(&mut ui, "memory-search", "", "observatory");
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "memory-loading").is_none() && named(tree, "Met Aria at the observatory")
    });
    assert!(!named(&tree, "Bought green tea"));
    ui.click("memory-filter-milestone");
    assert!(named(
        &ui.accessibility_json(),
        "Met Aria at the observatory"
    ));
    fill(&mut ui, "memory-search", "observatory", "  ");
    ui.click("memory-search-submit");
    ui.click("memory-filter-all");
    wait_for(&mut ui, |tree| named(tree, "Bought green tea"));

    fill(
        &mut ui,
        "memory-journal-content",
        "",
        "  メモ: midnight stars  ",
    );
    ui.click("memory-journal-save");
    wait_for(&mut ui, |tree| named(tree, "  メモ: midnight stars  "));
    let rows = fixture.entries(&fixture.scope);
    let written = rows
        .iter()
        .find(|row| row.content == "  メモ: midnight stars  ")
        .unwrap();
    assert_eq!(
        written.character_id.as_deref(),
        fixture.scope.character_id()
    );
    assert_eq!(written.universe_id.as_deref(), Some("observatory"));
    assert_eq!(written.kind, "note");
    assert_eq!(
        fixture
            .entries(&fixture.other_character)
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [foreign.as_str()]
    );
    let written_id = written.id.clone();
    ui.click(&format!("memory-journal-delete-{written_id}"));
    assert!(node(&ui.accessibility_json(), "memory-confirm-delete").is_some());
    assert!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .any(|row| row.id == written_id)
    );
    ui.click("memory-delete-cancel");
    assert!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .any(|row| row.id == written_id)
    );
    ui.click(&format!("memory-journal-delete-{written_id}"));
    ui.click("memory-delete-confirm");
    wait_for(&mut ui, |tree| {
        node(tree, &format!("memory-journal-row-{written_id}")).is_none()
            && node(tree, "memory-loading").is_none()
    });
    assert!(
        !fixture
            .entries(&fixture.scope)
            .iter()
            .any(|row| row.id == written_id)
    );
    assert!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .any(|row| row.content == "Bought green tea")
    );
}

#[test]
fn summary_form_validates_calendar_days_and_saves_a_real_scoped_summary() {
    let mut fixture = Fixture::new();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    ui.click("memory-tab-summaries");
    fill(
        &mut ui,
        "memory-summary-content",
        "",
        "  Reviewed session notes  ",
    );
    let mut previous = "";
    for invalid in ["26-11-2026", "2026-02-30"] {
        fill(&mut ui, "memory-summary-day", previous, invalid);
        ui.click("memory-summary-save");
        assert!(node(&ui.accessibility_json(), "memory-error").is_some());
        assert!(
            fixture
                .executor
                .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
                .unwrap()
                .is_empty()
        );
        previous = invalid;
    }
    fill(&mut ui, "memory-summary-day", previous, "2026-11-26");
    ui.click("memory-summary-save");
    wait_for(&mut ui, |tree| named(tree, "Reviewed session notes"));
    let summaries = fixture
        .executor
        .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
        .unwrap();
    let summary = summaries
        .iter()
        .find(|summary| summary.content == "Reviewed session notes")
        .unwrap();
    assert_eq!(summary.day, "2026-11-26");
    assert_eq!(
        summary.character_id.as_deref(),
        fixture.scope.character_id()
    );
    assert_eq!(summary.universe_id.as_deref(), Some("observatory"));
    assert!(summary.created_at > 1_000_000_000_000);
    assert!(summary.source_session_ids.is_empty());
    assert!(
        fixture
            .executor
            .block_on(
                fixture
                    .handle
                    .summaries(fixture.other_character.clone(), None)
            )
            .unwrap()
            .is_empty()
    );
    ui.click(&format!("memory-summary-delete-{}", summary.id));
    ui.click("memory-delete-confirm");
    wait_for(&mut ui, |tree| node(tree, "memory-summary-empty").is_some());
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
            .unwrap()
            .is_empty()
    );
}

const EDIT_DAY: &str = "memory-summary-edit-day";
const EDIT_TEXT: &str = "memory-summary-edit-content";
const SAVE_EDIT: &str = "memory-summary-edit-save";
const CANCEL_EDIT: &str = "memory-summary-edit-cancel";
const KEEP_DRAFT: &str = "memory-summary-edit-keep";

fn open_summaries(fixture: &mut Fixture) -> Runtime<anima_app::State> {
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-body").is_some());
    ui.click("memory-tab-summaries");
    ui
}

#[test]
fn editing_prefills_the_selected_summary_and_cancel_restores_the_unsent_new_summary() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "First line\nSecond line");
    fixture.summary("two", "2026-11-25", "Same day, different row");
    let before = fixture.summaries(&fixture.scope);
    let mut ui = open_summaries(&mut fixture);
    fill(&mut ui, "memory-summary-day", "", "2026-11-27");
    fill(&mut ui, "memory-summary-content", "", "Unsent new summary");
    activate(&mut ui, "memory-summary-edit-one");
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, EDIT_DAY), Some("2026-11-25"));
    assert_eq!(input(&tree, EDIT_TEXT), Some("First line\nSecond line"));
    assert!(has_state(
        node(&tree, EDIT_DAY).unwrap(),
        "input",
        "focused"
    ));
    assert!(has_state(&tree, SAVE_EDIT, "disabled"));
    assert!(has_state(&tree, "memory-summary-edit-two", "disabled"));
    fill(&mut ui, EDIT_DAY, "2026-11-25", "2026-11-26");
    ui.click("memory-summary-edit-two");
    ui.click("memory-refresh");
    let tree = wait_for(&mut ui, |tree| input(tree, EDIT_DAY) == Some("2026-11-26"));
    assert_eq!(input(&tree, EDIT_TEXT), Some("First line\nSecond line"));
    activate(&mut ui, CANCEL_EDIT);
    let tree = ui.accessibility_json();
    assert!(has_state(&tree, "memory-summary-edit-one", "focused"));
    assert_eq!(
        input(&tree, "memory-summary-content"),
        Some("Unsent new summary")
    );
    assert_eq!(input(&tree, "memory-summary-day"), Some("2026-11-27"));
    assert_eq!(fixture.summaries(&fixture.scope), before);
}

#[test]
fn editing_a_shared_summary_updates_only_its_day_and_text_not_the_view_owner_or_neighbors() {
    let mut fixture = Fixture::new();
    let shared = MemoryScope::default();
    fixture.summary("neighbor", "2026-11-25", "Observatory");
    fixture.put_summary(&fixture.other_universe, "other", "2026-11-25", "Market", 12);
    fixture.put_summary(&shared, "shared", "2026-11-25", "Before", 7);
    let mut expected = fixture.summaries(&shared).remove(0);
    let neighbor = fixture
        .summaries(&fixture.scope)
        .into_iter()
        .find(|row| row.id == "neighbor")
        .unwrap();
    let other = fixture
        .summaries(&fixture.other_universe)
        .into_iter()
        .find(|row| row.id == "other")
        .unwrap();
    let mut ui = open_summaries(&mut fixture);
    fill(&mut ui, "memory-summary-content", "", "Not submitted");
    ui.click("memory-summary-edit-shared");
    assert!(named(
        node(&ui.accessibility_json(), "memory-summary-editor").unwrap(),
        "Legacy shared memory"
    ));
    fill(&mut ui, EDIT_DAY, "2026-11-25", "2026-11-26");
    fill(&mut ui, EDIT_TEXT, "Before", "Night sky");
    ui.key(KeyEvent::from(Key::Enter));
    ui.key(KeyEvent::from(Key::Text("星".into())));
    ui.frame(DT);
    assert_eq!(
        input(&ui.accessibility_json(), EDIT_TEXT),
        Some("Night sky\n星")
    );
    activate(&mut ui, SAVE_EDIT);
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Summary updated.") && named(tree, "Night sky\n星")
    });
    assert_eq!(
        input(&tree, "memory-summary-content"),
        Some("Not submitted")
    );
    assert!(named(&tree, "Observatory") && !named(&tree, "Market"));
    expected.day = "2026-11-26".into();
    expected.content = "Night sky\n星".into();
    expected.token_estimate = 2;
    assert_eq!(fixture.summaries(&shared), [expected.clone()]);
    assert_eq!(
        fixture.summaries(&fixture.scope),
        [expected.clone(), neighbor]
    );
    assert_eq!(
        fixture.summaries(&fixture.other_universe),
        [expected, other]
    );
}

#[test]
fn authoritative_summary_refresh_edit_and_confirmed_delete_never_duplicate_or_resurrect() {
    let mut fixture = Fixture::new();
    fixture.put_summary(
        &fixture.scope,
        "summary-1",
        "2026-11-25",
        "Stale client draft",
        99,
    );
    let mut ui = open_summaries(&mut fixture);
    assert!(named(&ui.accessibility_json(), "Stale client draft"));
    fixture.put_summary(&fixture.scope, "summary-1", "2026-11-25", "A summary", 3);
    let tree = wait_for(&mut ui, |tree| named(tree, "A summary"));
    assert!(named(&tree, "2026-11-25") && !named(&tree, "Stale client draft"));
    let mut authoritative = fixture.summaries(&fixture.scope).remove(0);
    assert_eq!(authoritative.token_estimate, 3);
    // Correct the day and then put it back. Both are real edits of the same row.
    for day in ["2026-11-26", "2026-11-25"] {
        ui.click("memory-summary-edit-summary-1");
        let tree = ui.accessibility_json();
        assert_eq!(input(&tree, EDIT_TEXT), Some("A summary"));
        assert_eq!(input(&tree, EDIT_DAY), Some(authoritative.day.as_str()));
        fill(&mut ui, EDIT_DAY, &authoritative.day, day);
        ui.click(SAVE_EDIT);
        let tree = wait_for(&mut ui, |tree| {
            named(tree, "Summary updated.") && named(tree, day)
        });
        assert!(named(&tree, "A summary") && !named(&tree, "Stale client draft"));
        let rows = ui
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting
                    && element
                        .key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("memory-summary-row-"))
            })
            .count();
        assert_eq!(rows, 1, "the same summary must only appear once");
        authoritative.day = day.into();
        assert_eq!(fixture.summaries(&fixture.scope), [authoritative.clone()]);
    }
    ui.click("memory-summary-delete-summary-1");
    assert!(named(&ui.accessibility_json(), "Delete summary?"));
    ui.click("memory-delete-confirm");
    wait_for(&mut ui, |tree| {
        named(tree, "Deleted summary for 2026-11-25.")
    });
    ui.click("memory-refresh");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-summary-empty").is_some());
    assert!(!named(&tree, "A summary") && !named(&tree, "Stale client draft"));
    assert!(fixture.summaries(&fixture.scope).is_empty());
}

#[test]
fn rejected_new_summary_keeps_the_exact_draft_until_a_successful_retry() {
    let mut fixture = Fixture::new();
    fixture.summary_sql("create trigger reject_summary before insert on summaries begin select raise(abort, 'SECRET sqlite create detail'); end;");
    let mut ui = open_summaries(&mut fixture);
    fill(&mut ui, "memory-summary-content", "", "Rejected draft");
    fill(&mut ui, "memory-summary-day", "", "2026-11-25");
    ui.click("memory-summary-save");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(
        &tree,
        "Couldn’t save this summary. Your text is still here. Try again."
    ));
    assert!(!tree.to_string().contains("SECRET sqlite create detail"));
    assert!(node(&tree, "memory-status").is_none());
    assert_eq!(
        input(&tree, "memory-summary-content"),
        Some("Rejected draft")
    );
    assert_eq!(input(&tree, "memory-summary-day"), Some("2026-11-25"));
    assert!(fixture.summaries(&fixture.scope).is_empty());
    ui.click("memory-tab-journal");
    ui.click("memory-tab-summaries");
    assert!(named(
        &ui.accessibility_json(),
        "Couldn’t save this summary. Your text is still here. Try again."
    ));
    fixture.summary_sql("drop trigger reject_summary");
    ui.click("memory-summary-save");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Summary saved.") && named(tree, "Rejected draft")
    });
    assert!(node(&tree, "memory-error").is_none());
    let rows = fixture.summaries(&fixture.scope);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].day, "2026-11-25");
    assert_eq!(rows[0].content, "Rejected draft");
}

#[test]
fn rejected_summary_edit_retains_both_fields_and_retries_without_recreating() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "Original");
    let original = fixture.summaries(&fixture.scope);
    fixture.summary_sql("create trigger reject_edit before update on summaries begin select raise(abort, 'SECRET sqlite edit detail'); end;");
    let mut ui = open_summaries(&mut fixture);
    ui.click("memory-summary-edit-one");
    fill(&mut ui, EDIT_DAY, "2026-11-25", "2026-02-29");
    ui.click(SAVE_EDIT);
    assert!(named(
        &ui.accessibility_json(),
        "Enter a valid calendar day as YYYY-MM-DD."
    ));
    fill(&mut ui, EDIT_DAY, "2026-02-29", "2026-11-26");
    fill(&mut ui, EDIT_TEXT, "Original", "  ");
    ui.click(SAVE_EDIT);
    assert!(named(&ui.accessibility_json(), "Write a summary first."));
    fill(&mut ui, EDIT_TEXT, "  ", "Edited");
    ui.click(SAVE_EDIT);
    let tree = wait_for(&mut ui, |tree| {
        named(
            tree,
            "Couldn’t save this summary. Your text is still here. Try again.",
        )
    });
    assert!(!tree.to_string().contains("SECRET sqlite edit detail"));
    assert!(node(&tree, "memory-status").is_none());
    assert_eq!(input(&tree, EDIT_DAY), Some("2026-11-26"));
    assert_eq!(input(&tree, EDIT_TEXT), Some("Edited"));
    assert_eq!(fixture.summaries(&fixture.scope), original);
    fixture.summary_sql("drop trigger reject_edit");
    ui.click(SAVE_EDIT);
    wait_for(&mut ui, |tree| {
        named(tree, "Summary updated.") && named(tree, "Edited")
    });
    assert_eq!(summary_ids(&fixture), ["one"]);
    assert_eq!(fixture.summaries(&fixture.scope)[0].day, "2026-11-26");
}

#[test]
fn stale_summary_requires_review_of_the_latest_version_even_across_a_held_press() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "First");
    let mut ui = open_summaries(&mut fixture);
    ui.click("memory-summary-edit-one");
    fill(&mut ui, EDIT_TEXT, "First", "My draft");
    // No invalidation before Save: the write must compare with the loaded original.
    fixture.summary_sql(
        "update summaries set content = 'Second', day = '2026-11-26' where id = 'one'",
    );
    ui.click(SAVE_EDIT);
    let tree = wait_for(&mut ui, |tree| {
        node(tree, KEEP_DRAFT).is_some() && named(tree, "Second")
    });
    assert_eq!(input(&tree, EDIT_TEXT), Some("My draft"));
    assert!(has_state(&tree, SAVE_EDIT, "disabled"));
    assert!(node(&tree, "memory-status").is_none());
    assert_eq!(fixture.summaries(&fixture.scope)[0].content, "Second");
    let (x, y) = ui.find(KEEP_DRAFT).unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(DT);
    assert!(ui.pressing());
    fixture.summary("one", "2026-11-27", "Third");
    wait_for(&mut ui, |tree| named(tree, "Third"));
    assert_eq!(ui.find(KEEP_DRAFT), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(has_state(&tree, SAVE_EDIT, "disabled"));
    assert_eq!(input(&tree, EDIT_TEXT), Some("My draft"));
    ui.click(KEEP_DRAFT);
    assert_eq!(fixture.summaries(&fixture.scope)[0].content, "Third");
    ui.click(SAVE_EDIT);
    wait_for(&mut ui, |tree| {
        named(tree, "Summary updated.") && named(tree, "My draft")
    });
    assert_eq!(fixture.summaries(&fixture.scope)[0].content, "My draft");
}

#[test]
fn removed_summary_keeps_a_recoverable_draft_across_reopen_but_not_scope_changes() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "Removed");
    let mut ui = open_summaries(&mut fixture);
    ui.click("memory-summary-edit-one");
    fill(&mut ui, EDIT_TEXT, "Removed", "Private draft");
    fixture.summary_sql("delete from summaries where id = 'one'");
    ui.click(SAVE_EDIT);
    let missing = |tree: &Value| node(tree, "memory-summary-edit-missing").is_some();
    let tree = wait_for(&mut ui, missing);
    assert!(node(&tree, "memory-status").is_none());
    assert!(node(&tree, KEEP_DRAFT).is_none());
    assert!(has_state(&tree, SAVE_EDIT, "disabled"));
    assert_eq!(input(&tree, EDIT_TEXT), Some("Private draft"));
    ui.update(|s, _| s.navigate(anima_app::Screen::Sessions));
    ui.frame(DT);
    ui.update(|s, _| s.navigate(anima_app::Screen::Memory));
    let tree = wait_for(&mut ui, missing);
    assert_eq!(input(&tree, EDIT_TEXT), Some("Private draft"));
    ui.click(SAVE_EDIT);
    ui.click("memory-scope-legacy");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-summary-empty").is_some());
    assert!(!tree.to_string().contains("Private draft"));
    ui.click("memory-scope-conversation");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-summary-empty").is_some());
    assert!(node(&tree, EDIT_TEXT).is_none());
    assert!(fixture.summaries(&fixture.scope).is_empty());
}

#[test]
fn releasing_save_after_cancel_and_same_summary_reopen_cannot_commit_the_replacement() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "Original");
    let mut ui = open_summaries(&mut fixture);
    let change = |ui: &mut Runtime<anima_app::State>, suffix: &str| {
        activate(ui, "memory-summary-edit-one");
        ui.update(|_, tx| tx.focus(EDIT_TEXT, true));
        ui.frame(DT);
        ui.key(KeyEvent::from(Key::End));
        ui.key(KeyEvent::from(Key::Text(suffix.into())));
        ui.frame(DT);
    };
    change(&mut ui, " A");
    let (x, y) = ui.find(SAVE_EDIT).unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(DT);
    assert!(ui.pressing());
    activate(&mut ui, CANCEL_EDIT);
    change(&mut ui, " B");
    assert_eq!(ui.find(SAVE_EDIT), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, EDIT_TEXT), Some("Original B"));
    assert!(node(&tree, "memory-saving").is_none());
    assert_eq!(fixture.summaries(&fixture.scope)[0].content, "Original");
    activate(&mut ui, SAVE_EDIT);
    wait_for(&mut ui, |tree| {
        named(tree, "Summary updated.") && named(tree, "Original B")
    });
}

fn wait_for_phone_editor(ui: &mut Runtime<anima_app::State>, with_error: bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        ui.frame(DT);
        let elements = ui.elements();
        let [left, top, width, height] = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("memory-scroll"))
            .unwrap()
            .rect;
        let visible = |key: &str, min_height: f32| {
            elements.iter().any(|el| {
                let [x, y, w, h] = el.rect;
                !el.exiting
                    && el.key.as_deref() == Some(key)
                    && x >= left
                    && y >= top
                    && w >= 48.
                    && h >= min_height
                    && x + w <= left + width
                    && y + h <= top + height
            })
        };
        if [EDIT_DAY, EDIT_TEXT, SAVE_EDIT, CANCEL_EDIT]
            .into_iter()
            .all(|key| visible(key, 48.))
            && (!with_error || visible("memory-summary-edit-error", 1.))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "phone editor fields, alert or actions are clipped (with_error={with_error})"
        );
    }
}

#[test]
fn phone_edit_reveals_the_focused_day_and_both_full_size_actions() {
    let mut fixture = Fixture::new();
    fixture.summary("one", "2026-11-25", "A summary");
    fixture.summary_sql("create trigger reject_edit before update on summaries begin select raise(abort, 'refused'); end;");
    let mut ui = fixture.app_at((390., 844.));
    wait_for(&mut ui, |tree| node(tree, "memory-journal-body").is_some());
    activate(&mut ui, "memory-tab-summaries");
    activate(&mut ui, "memory-summary-edit-one");
    wait_for_phone_editor(&mut ui, false);
    assert!(has_state(
        node(&ui.accessibility_json(), EDIT_DAY).unwrap(),
        "input",
        "focused"
    ));
    fill(&mut ui, EDIT_DAY, "2026-11-25", "2026-02-29");
    activate(&mut ui, SAVE_EDIT);
    let tree = ui.accessibility_json();
    assert!(named(&tree, "Enter a valid calendar day as YYYY-MM-DD."));
    assert_eq!(input(&tree, EDIT_DAY), Some("2026-02-29"));
    wait_for_phone_editor(&mut ui, true);

    fill(&mut ui, EDIT_DAY, "2026-02-29", "2026-11-26");
    activate(&mut ui, SAVE_EDIT);
    let tree = wait_for(&mut ui, |tree| {
        named(
            tree,
            "Couldn’t save this summary. Your text is still here. Try again.",
        )
    });
    assert_eq!(input(&tree, EDIT_DAY), Some("2026-11-26"));
    wait_for_phone_editor(&mut ui, true);
    ui.click(CANCEL_EDIT);
    assert!(has_state(
        &ui.accessibility_json(),
        "memory-summary-edit-one",
        "focused"
    ));
}

#[test]
fn echo_create_and_confirmed_delete_keep_other_chips_and_universes_intact() {
    let mut fixture = Fixture::new();
    fixture
        .executor
        .block_on(fixture.handle.upsert_echo_chip(
            fixture.scope.clone(),
            StoredEchoChip {
                id: "lantern".into(),
                character_id: fixture.scope.character_id().unwrap().into(),
                universe_id: Some("observatory".into()),
                chip_json: json!({"content":"lantern glow", "type":"mood"}).to_string(),
                created_at: 1,
            },
        ))
        .unwrap();
    fixture
        .executor
        .block_on(fixture.handle.upsert_echo_chip(
            fixture.other_universe.clone(),
            StoredEchoChip {
                id: "market-chip".into(),
                character_id: fixture.scope.character_id().unwrap().into(),
                universe_id: Some("market".into()),
                chip_json: json!({"content":"private market chip", "type":"mood"}).to_string(),
                created_at: 2,
            },
        ))
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    ui.click("memory-tab-chips");
    let tree = ui.accessibility_json();
    assert!(named(&tree, "lantern glow"));
    assert!(named(&tree, "mood"));
    assert!(!named(&tree, "private market chip"));
    ui.click("memory-chip-type-mood");
    fill(&mut ui, "memory-chip-content", "", "paper boats");
    ui.click("memory-chip-save");
    wait_for(&mut ui, |tree| named(tree, "paper boats"));
    let chips = fixture
        .executor
        .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
        .unwrap();
    let chip = chips
        .iter()
        .find(|chip| {
            serde_json::from_str::<serde_json::Value>(&chip.chip_json).unwrap()["content"]
                == "paper boats"
        })
        .unwrap();
    let document: serde_json::Value = serde_json::from_str(&chip.chip_json).unwrap();
    assert_eq!(document["type"], "mood");
    assert_eq!(chip.universe_id.as_deref(), Some("observatory"));
    ui.click(&format!("memory-chip-delete-{}", chip.id));
    assert!(named(&ui.accessibility_json(), "Delete echo chip?"));
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        !named(tree, "paper boats") && node(tree, "memory-loading").is_none()
    });
    assert!(named(&tree, "lantern glow"));
    let chips = fixture
        .executor
        .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
        .unwrap();
    assert_eq!(
        chips
            .iter()
            .map(|chip| chip.id.as_str())
            .collect::<Vec<_>>(),
        ["lantern"]
    );
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.other_universe.clone()))
            .unwrap()[0]
            .id,
        "market-chip"
    );
}

#[test]
fn scope_changes_clear_loaded_rows_confirmation_and_unsent_memory_text() {
    let mut fixture = Fixture::new();
    let observatory = fixture.note(&fixture.scope, "observatory beta", JournalKind::Note);
    fixture.note(&fixture.other_universe, "market beta", JournalKind::Note);
    fixture.note(&MemoryScope::default(), "legacy beta", JournalKind::Note);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "observatory beta"));
    fill(&mut ui, "memory-journal-content", "", "observatory draft");
    ui.click(&format!("memory-journal-delete-{observatory}"));
    ui.click("memory-delete-cancel");
    fill(&mut ui, "memory-search", "", "beta");
    ui.click("memory-search-submit");
    ui.click("memory-scope-character");
    ui.click("memory-scope-legacy");
    for _ in 0..3 {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        assert!(!named(&tree, "observatory beta"));
        assert!(!named(&tree, "market beta"));
        assert!(node(&tree, "memory-confirm-delete").is_none());
    }
    let tree = wait_for(&mut ui, |tree| named(tree, "legacy beta"));
    assert!(!named(&tree, "observatory beta"));
    assert!(!named(&tree, "market beta"));
    ui.click("memory-journal-save");
    assert!(
        !fixture
            .entries(&MemoryScope::default())
            .iter()
            .any(|row| row.content == "observatory draft")
    );
    ui.click("memory-scope-conversation");
    let tree = wait_for(&mut ui, |tree| named(tree, "observatory beta"));
    assert!(!named(&tree, "legacy beta"));
    assert!(!named(&tree, "market beta"));
}

#[test]
fn reopening_after_a_same_session_retag_never_saves_the_previous_universes_draft() {
    let mut fixture = Fixture::new();
    let session = fixture
        .executor
        .block_on(fixture.handle.active_session())
        .unwrap()
        .unwrap();
    fixture.note(
        &fixture.other_universe,
        "Only at the market",
        JournalKind::Note,
    );
    fixture.summary("old", "2026-11-25", "Original");
    let mut original = fixture.summaries(&fixture.scope).remove(0);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    fill(
        &mut ui,
        "memory-journal-content",
        "",
        "Private observatory draft",
    );
    ui.click("memory-tab-summaries");
    ui.click("memory-summary-edit-old");
    fill(&mut ui, EDIT_TEXT, "Original", "Private summary edit");
    ui.click("memory-tab-journal");
    ui.update(|s, _| s.navigate(anima_app::Screen::Sessions));
    fixture
        .executor
        .block_on(fixture.handle.set_session_universe(&session.id, "market"))
        .unwrap();
    ui.update(|s, _| s.navigate(anima_app::Screen::Memory));
    let tree = wait_for(&mut ui, |tree| named(tree, "Only at the market"));
    let editor = node(&tree, "memory-journal-content").unwrap();
    assert!(!editor.to_string().contains("Private observatory draft"));
    ui.click("memory-journal-save");
    assert!(named(
        &ui.accessibility_json(),
        "Write a journal entry first."
    ));
    assert_eq!(
        fixture
            .entries(&fixture.other_universe)
            .iter()
            .map(|entry| entry.content.as_str())
            .collect::<Vec<_>>(),
        ["Only at the market"]
    );
    assert!(fixture.entries(&fixture.scope).is_empty());
    ui.click("memory-tab-summaries");
    let tree = ui.accessibility_json();
    assert!(!named(&tree, "Write a journal entry first."));
    let row = node(&tree, "memory-summary-row-old").unwrap();
    assert!(named(row, "Original"));
    assert!(named(row, "Universe: market"));
    assert!(node(&tree, "memory-summary-editor").is_none());
    assert!(node(&tree, EDIT_TEXT).is_none());
    assert!(!tree.to_string().contains("Private summary edit"));
    // Retagging moves the saved row, never the unsent changes.
    original.universe_id = Some("market".into());
    assert_eq!(fixture.summaries(&fixture.other_universe), [original]);
    assert!(fixture.summaries(&fixture.scope).is_empty());
}

#[test]
fn confirmed_deletion_of_the_only_entry_and_chip_restores_their_empty_states() {
    let mut fixture = Fixture::new();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    fill(&mut ui, "memory-journal-content", "", "One journal memory");
    ui.click("memory-journal-save");
    wait_for(&mut ui, |tree| named(tree, "One journal memory"));
    let id = fixture.entries(&fixture.scope)[0].id.clone();
    ui.click(&format!("memory-journal-delete-{id}"));
    assert!(named(&ui.accessibility_json(), "Delete journal entry?"));
    ui.click("memory-delete-confirm");
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    assert!(fixture.entries(&fixture.scope).is_empty());
    ui.click("memory-tab-chips");
    assert!(node(&ui.accessibility_json(), "memory-chip-empty").is_some());
    fill(&mut ui, "memory-chip-content", "", "One echo memory");
    ui.click("memory-chip-save");
    wait_for(&mut ui, |tree| named(tree, "One echo memory"));
    let id = fixture
        .executor
        .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
        .unwrap()[0]
        .id
        .clone();
    ui.click(&format!("memory-chip-delete-{id}"));
    assert!(named(&ui.accessibility_json(), "Delete echo chip?"));
    ui.click("memory-delete-confirm");
    wait_for(&mut ui, |tree| node(tree, "memory-chip-empty").is_some());
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn character_search_clears_the_conversation_universe_and_blank_query_restores_its_entries() {
    let mut fixture = Fixture::new();
    fixture.note(
        &fixture.scope,
        "lantern at the observatory",
        JournalKind::Note,
    );
    fixture.note(
        &fixture.other_universe,
        "tea at the market",
        JournalKind::Note,
    );
    fixture.note(
        &fixture.other_character,
        "foreign lantern",
        JournalKind::Note,
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "lantern at the observatory"));
    ui.click("memory-scope-character");
    let tree = wait_for(&mut ui, |tree| named(tree, "tea at the market"));
    assert!(named(&tree, "lantern at the observatory"));
    assert!(!named(&tree, "foreign lantern"));
    fill(&mut ui, "memory-search", "", "lantern");
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| {
        node(tree, "memory-loading").is_none() && named(tree, "lantern at the observatory")
    });
    assert!(!named(&tree, "tea at the market"));
    fill(&mut ui, "memory-search", "lantern", "  ");
    ui.click("memory-search-submit");
    let tree = wait_for(&mut ui, |tree| named(tree, "tea at the market"));
    assert!(named(&tree, "lantern at the observatory"));
    assert!(!named(&tree, "foreign lantern"));
}

#[test]
fn unavailable_semantic_recall_is_not_reported_as_an_empty_success() {
    let mut fixture = Fixture::new();
    fixture.note(
        &fixture.scope,
        "A searchable local memory",
        JournalKind::Note,
    );
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "A searchable local memory"));
    ui.click("memory-tab-recall");
    let tree = ui.accessibility_json();
    assert!(node(&tree, "memory-recall-unavailable").is_some());
    assert!(node(&tree, "memory-recall-empty").is_none());
    ui.click("memory-open-journal");
    assert!(named(&ui.accessibility_json(), "A searchable local memory"));
}

#[test]
fn a_failed_journal_write_keeps_the_draft_and_hides_database_details_on_retry() {
    let mut fixture = Fixture::new();
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database.with_connection(|connection| {
        connection.execute_batch("create trigger reject_memory_write before insert on journal_entries begin select raise(abort, 'SECRET sqlite write detail'); end;")?;
        Ok(())
    }).unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    fill(
        &mut ui,
        "memory-journal-content",
        "",
        "Keep this draft after failure",
    );
    ui.click("memory-journal-save");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(!format!("{tree:?}").contains("SECRET sqlite write detail"));
    assert!(!named(&tree, "Journal entry added."));
    assert!(fixture.entries(&fixture.scope).is_empty());
    database
        .with_connection(|connection| {
            connection.execute_batch("drop trigger reject_memory_write;")?;
            Ok(())
        })
        .unwrap();
    ui.click("memory-journal-save");
    wait_for(&mut ui, |tree| named(tree, "Keep this draft after failure"));
    assert_eq!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .map(|entry| entry.content.as_str())
            .collect::<Vec<_>>(),
        ["Keep this draft after failure"]
    );
}

#[test]
fn corrupt_summary_is_an_error_not_an_empty_library_and_refresh_recovers() {
    let mut fixture = Fixture::new();
    fixture.note(&fixture.scope, "A durable local note", JournalKind::Note);
    fixture
        .executor
        .block_on(fixture.handle.upsert_summaries(
            fixture.scope.clone(),
            vec![StoredSummary {
                id: "broken-provenance".into(),
                day: "2026-11-26".into(),
                content: "An existing summary".into(),
                source_session_ids: vec![],
                token_estimate: 3,
                created_at: 1,
                character_id: fixture.scope.character_id().map(str::to_owned),
                universe_id: Some("observatory".into()),
            }],
        ))
        .unwrap();
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database.with_connection(|connection| {
        connection.execute("update summaries set source_session_ids = 'SECRET local database detail' where id = 'broken-provenance'", [])?;
        Ok(())
    }).unwrap();
    let mut ui = fixture.app();
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(node(&tree, "memory-journal-empty").is_none());
    assert!(node(&tree, "memory-summary-empty").is_none());
    assert!(!format!("{tree:?}").contains("SECRET local database detail"));
    ui.click("memory-tab-summaries");
    let tree = ui.accessibility_json();
    assert!(node(&tree, "memory-error").is_some());
    assert!(node(&tree, "memory-summary-empty").is_none());
    ui.click("memory-tab-journal");
    database
        .with_connection(|connection| {
            connection.execute(
                "update summaries set source_session_ids = '[]' where id = 'broken-provenance'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    ui.click("memory-refresh");
    let tree = wait_for(&mut ui, |tree| named(tree, "A durable local note"));
    assert!(node(&tree, "memory-error").is_none());
    ui.click("memory-tab-summaries");
    assert!(named(&ui.accessibility_json(), "An existing summary"));
}

#[test]
fn memory_delete_cancel_leaves_entries_unchanged_without_write() {
    let mut fixture = Fixture::new();
    let alpha = fixture.note(&fixture.scope, "journal alpha", JournalKind::Note);
    let beta = fixture.note(&fixture.scope, "journal beta", JournalKind::Note);
    fixture.summary("sum-1", "2026-12-01", "summary alpha");
    fixture.summary("sum-2", "2026-12-02", "summary beta");
    fixture.chip("chip-1", "chip alpha");
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "journal alpha"));

    ui.click(&format!("memory-journal-delete-{alpha}"));
    assert!(named(&ui.accessibility_json(), "Delete journal entry?"));
    ui.click("memory-delete-cancel");
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(node(&tree, "memory-confirm-delete").is_none());
    assert!(named(&tree, "journal alpha"));
    assert!(named(&tree, "journal beta"));
    let rows = fixture.entries(&fixture.scope);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.id == alpha));
    assert!(rows.iter().any(|row| row.id == beta));

    ui.click("memory-tab-summaries");
    ui.click("memory-summary-delete-sum-1");
    assert!(named(&ui.accessibility_json(), "Delete summary?"));
    assert!(named(
        &ui.accessibility_json(),
        "Delete the summary for 2026-12-01? This cannot be undone."
    ));
    ui.click("memory-delete-cancel");
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(node(&tree, "memory-confirm-delete").is_none());
    assert!(named(&tree, "summary alpha"));
    assert!(named(&tree, "summary beta"));
    let summaries = fixture
        .executor
        .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
        .unwrap();
    assert!(summaries.iter().any(|summary| summary.id == "sum-1"));
    assert!(summaries.iter().any(|summary| summary.id == "sum-2"));
    assert_eq!(summaries.len(), 2);

    ui.click("memory-tab-chips");
    ui.click("memory-chip-delete-chip-1");
    assert!(named(&ui.accessibility_json(), "Delete echo chip?"));
    ui.click("memory-delete-cancel");
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(node(&tree, "memory-confirm-delete").is_none());
    assert!(named(&tree, "chip alpha"));
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .iter()
            .map(|chip| chip.id.as_str())
            .collect::<Vec<_>>(),
        ["chip-1"]
    );
}

#[test]
fn memory_confirmed_delete_failure_keeps_entries_and_shows_safe_error() {
    let mut fixture = Fixture::new();
    let alpha = fixture.note(&fixture.scope, "journal alpha", JournalKind::Note);
    fixture.summary("sum-1", "2026-12-01", "summary alpha");
    fixture.chip("chip-1", "chip alpha");
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "create trigger reject_journal_delete before delete on journal_entries begin select raise(abort, 'SECRET sqlite delete detail'); end;
                 create trigger reject_summary_delete before delete on summaries begin select raise(abort, 'SECRET sqlite delete detail'); end;
                 create trigger reject_chip_delete before delete on echo_chips begin select raise(abort, 'SECRET sqlite delete detail'); end;",
            )?;
            Ok(())
        })
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "journal alpha"));

    ui.click(&format!("memory-journal-delete-{alpha}"));
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(
        &tree,
        "Couldn’t delete this memory. Your saved memories haven’t changed. Try again."
    ));
    assert!(!format!("{tree:?}").contains("SECRET sqlite delete detail"));
    assert!(!named(&tree, "Memory deleted."));
    assert!(named(&tree, "journal alpha"));
    assert!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .any(|row| row.id == alpha)
    );

    ui.click("memory-tab-summaries");
    ui.click("memory-summary-delete-sum-1");
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(
        &tree,
        "Couldn’t delete this memory. Your saved memories haven’t changed. Try again."
    ));
    assert!(!named(&tree, "Memory deleted."));
    assert!(named(&tree, "summary alpha"));
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
            .unwrap()
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<Vec<_>>(),
        ["sum-1"]
    );

    ui.click("memory-tab-chips");
    ui.click("memory-chip-delete-chip-1");
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(
        &tree,
        "Couldn’t delete this memory. Your saved memories haven’t changed. Try again."
    ));
    assert!(!named(&tree, "Memory deleted."));
    assert!(named(&tree, "chip alpha"));
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .iter()
            .map(|chip| chip.id.as_str())
            .collect::<Vec<_>>(),
        ["chip-1"]
    );
}

#[test]
fn already_gone_memory_rows_report_absence_without_removing_others() {
    let mut fixture = Fixture::new();
    let alpha = fixture.note(&fixture.scope, "journal alpha", JournalKind::Note);
    let beta = fixture.note(&fixture.scope, "journal beta", JournalKind::Note);
    fixture.summary("sum-1", "2026-12-01", "summary alpha");
    fixture.summary("sum-2", "2026-12-02", "summary beta");
    fixture.chip("chip-1", "chip alpha");
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "journal alpha"));

    // Pre-delete in storage, not through the runtime handle: a runtime delete
    // publishes MemoryChanged, whose refresh invalidates the open confirmation
    // before the already-gone path can run.
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    ui.click(&format!("memory-journal-delete-{alpha}"));
    database
        .with_connection(|connection| {
            connection.execute("delete from journal_entries where id = ?1", [&alpha])?;
            Ok(())
        })
        .unwrap();
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "This memory was already removed.")
            && !named(tree, "journal alpha")
            && node(tree, "memory-loading").is_none()
    });
    assert!(named(&tree, "journal beta"));
    assert_eq!(
        fixture
            .entries(&fixture.scope)
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [beta.as_str()]
    );

    ui.click("memory-tab-summaries");
    ui.click("memory-summary-delete-sum-1");
    assert!(named(
        &ui.accessibility_json(),
        "Delete the summary for 2026-12-01? This cannot be undone."
    ));
    database
        .with_connection(|connection| {
            connection.execute("delete from summaries where id = 'sum-1'", [])?;
            Ok(())
        })
        .unwrap();
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Summary for 2026-12-01 was already gone.")
            && !named(tree, "summary alpha")
            && node(tree, "memory-loading").is_none()
    });
    assert!(!named(&tree, "summary alpha"));
    assert!(named(&tree, "summary beta"));
    let summaries = fixture
        .executor
        .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
        .unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, "sum-2");
    ui.click("memory-tab-chips");
    ui.click("memory-chip-delete-chip-1");
    database
        .with_connection(|connection| {
            connection.execute("delete from echo_chips where id = 'chip-1'", [])?;
            Ok(())
        })
        .unwrap();
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "This memory was already removed.")
            && !named(tree, "chip alpha")
            && node(tree, "memory-loading").is_none()
    });
    assert!(!named(&tree, "chip alpha"));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn confirmed_memory_delete_reports_success_and_removes_only_the_target() {
    let mut fixture = Fixture::new();
    let alpha = fixture.note(&fixture.scope, "journal alpha", JournalKind::Note);
    let beta = fixture.note(&fixture.scope, "journal beta", JournalKind::Note);
    fixture.summary("sum-1", "2026-12-01", "summary alpha");
    fixture.summary("sum-2", "2026-12-02", "summary beta");
    fixture.chip("chip-1", "chip alpha");
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "journal alpha"));

    ui.click(&format!("memory-journal-delete-{alpha}"));
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| named(tree, "Memory deleted."));
    assert!(!named(&tree, "journal alpha"));
    assert!(named(&tree, "journal beta"));
    let rows = fixture.entries(&fixture.scope);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, beta);

    ui.click("memory-tab-summaries");
    ui.click("memory-summary-delete-sum-1");
    assert!(named(
        &ui.accessibility_json(),
        "Delete the summary for 2026-12-01? This cannot be undone."
    ));
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Deleted summary for 2026-12-01.") && !named(tree, "summary alpha")
    });
    assert!(!named(&tree, "summary alpha"));
    assert!(named(&tree, "summary beta"));
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
            .unwrap()
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<Vec<_>>(),
        ["sum-2"]
    );

    ui.click("memory-tab-chips");
    ui.click("memory-chip-delete-chip-1");
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Memory deleted.") && !named(tree, "chip alpha")
    });
    assert!(!named(&tree, "chip alpha"));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn memory_create_guards_reject_blank_values_without_writes() {
    let mut fixture = Fixture::new();
    fixture.note(&fixture.scope, "journal alpha", JournalKind::Note);
    fixture.note(&fixture.scope, "journal beta", JournalKind::Note);
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| named(tree, "journal alpha"));

    fill(&mut ui, "memory-journal-content", "", "   ");
    ui.click("memory-journal-save");
    let tree = wait_for(&mut ui, |tree| named(tree, "Write a journal entry first."));
    assert!(!named(&tree, "Journal entry added."));
    assert!(named(&tree, "journal alpha"));
    assert!(named(&tree, "journal beta"));
    let entries = fixture.entries(&fixture.scope);
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|entry| entry.content == "journal alpha"));
    assert!(entries.iter().any(|entry| entry.content == "journal beta"));

    ui.click("memory-tab-summaries");
    fill(&mut ui, "memory-summary-day", "", "2026-12-02");
    ui.click("memory-summary-save");
    wait_for(&mut ui, |tree| named(tree, "Write a summary first."));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
            .unwrap()
            .is_empty()
    );
    fill(&mut ui, "memory-summary-content", "", "   ");
    ui.click("memory-summary-save");
    ui.frame(DT);
    assert!(named(&ui.accessibility_json(), "Write a summary first."));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
            .unwrap()
            .is_empty()
    );

    ui.click("memory-tab-chips");
    ui.click("memory-chip-save");
    wait_for(&mut ui, |tree| named(tree, "Write an echo chip first."));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
    fill(&mut ui, "memory-chip-content", "", "   ");
    ui.click("memory-chip-save");
    ui.frame(DT);
    assert!(named(&ui.accessibility_json(), "Write an echo chip first."));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );

    fill(&mut ui, "memory-chip-content", "   ", "paper boats");
    let tree = ui.accessibility_json();
    let editor = node(&tree, "memory-chip-content").unwrap();
    assert!(editor.to_string().contains("paper boats"));
    ui.click("memory-scope-legacy");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Select a character scope to read or add echo chips.")
    });
    assert!(node(&tree, "memory-chip-save").is_none());
    assert!(node(&tree, "memory-chip-content").is_none());
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
    ui.click("memory-scope-conversation");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-chip-content").is_some());
    let editor = node(&tree, "memory-chip-content").unwrap();
    assert!(!editor.to_string().contains("paper boats"));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn memory_create_guards_clear_prior_success_status() {
    let mut fixture = Fixture::new();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());

    fill(&mut ui, "memory-journal-content", "", "first journal entry");
    ui.click("memory-journal-save");
    wait_for(&mut ui, |tree| named(tree, "Journal entry added."));
    fill(&mut ui, "memory-journal-content", "", "   ");
    ui.click("memory-journal-save");
    let tree = wait_for(&mut ui, |tree| named(tree, "Write a journal entry first."));
    assert!(!named(&tree, "Journal entry added."));

    ui.click("memory-tab-summaries");
    fill(&mut ui, "memory-summary-day", "", "2026-12-02");
    fill(&mut ui, "memory-summary-content", "", "a real summary");
    ui.click("memory-summary-save");
    wait_for(&mut ui, |tree| named(tree, "Summary saved."));
    fill(&mut ui, "memory-summary-day", "2026-12-02", "2026-02-30");
    ui.click("memory-summary-save");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Enter a valid calendar day as YYYY-MM-DD.")
    });
    assert!(!named(&tree, "Summary saved."));

    ui.click("memory-tab-chips");
    fill(&mut ui, "memory-chip-content", "", "paper boats");
    ui.click("memory-chip-save");
    wait_for(&mut ui, |tree| named(tree, "Echo chip added."));
    fill(&mut ui, "memory-chip-content", "", "   ");
    ui.click("memory-chip-save");
    let tree = wait_for(&mut ui, |tree| named(tree, "Write an echo chip first."));
    assert!(!named(&tree, "Echo chip added."));
}

#[test]
fn cancelled_confirmation_cannot_delete_a_reopened_summary_on_release() {
    let mut fixture = Fixture::new();
    fixture.summary("sum-1", "2026-12-01", "summary alpha");
    fixture.summary("sum-2", "2026-12-02", "summary beta");
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    ui.click("memory-tab-summaries");
    for delete_key in ["memory-summary-delete-sum-1", "memory-summary-delete-sum-2"] {
        ui.click(delete_key);
        let (x, y) = ui.find("memory-delete-confirm").unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.frame(DT);
        assert!(ui.pressing());
        activate(&mut ui, "memory-delete-cancel");
        assert!(node(&ui.accessibility_json(), "memory-confirm-delete").is_none());
        activate(&mut ui, "memory-summary-delete-sum-1");
        assert_eq!(ui.find("memory-delete-confirm"), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(DT);
        let tree = ui.accessibility_json();
        let dialog = node(&tree, "memory-confirm-delete").unwrap();
        assert!(named(
            dialog,
            "Delete the summary for 2026-12-01? This cannot be undone."
        ));
        assert_eq!(
            summary_ids(&fixture),
            vec!["sum-1".to_owned(), "sum-2".to_owned()]
        );
        activate(&mut ui, "memory-delete-cancel");
        assert!(node(&ui.accessibility_json(), "memory-confirm-delete").is_none());
    }
    ui.click("memory-summary-delete-sum-1");
    assert!(ui.find("memory-delete-confirm").is_some());
    ui.click("memory-delete-confirm");
    let tree = wait_for(&mut ui, |tree| {
        named(tree, "Deleted summary for 2026-12-01.") && !named(tree, "summary alpha")
    });
    assert!(named(&tree, "summary beta"));
    assert_eq!(summary_ids(&fixture), vec!["sum-2".to_owned()]);
}

#[test]
fn memory_chip_write_refusal_keeps_the_draft_and_hides_database_details() {
    let mut fixture = Fixture::new();
    let database = Database::open(&fixture.paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch("create trigger reject_echo_chip_write before insert on echo_chips begin select raise(abort, 'SECRET sqlite write detail'); end;")?;
            Ok(())
        })
        .unwrap();
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    ui.click("memory-tab-chips");
    fill(&mut ui, "memory-chip-content", "", "paper boats");
    ui.click("memory-chip-save");
    let tree = wait_for(&mut ui, |tree| node(tree, "memory-error").is_some());
    assert!(named(
        &tree,
        "Couldn’t save this echo chip. Your text is still here. Try again."
    ));
    assert!(!format!("{tree:?}").contains("SECRET sqlite write detail"));
    assert!(!named(&tree, "Echo chip added."));
    assert!(
        fixture
            .executor
            .block_on(fixture.handle.echo_chips(fixture.scope.clone()))
            .unwrap()
            .is_empty()
    );
    let editor = node(&tree, "memory-chip-content").unwrap();
    assert!(editor.to_string().contains("paper boats"));
}
