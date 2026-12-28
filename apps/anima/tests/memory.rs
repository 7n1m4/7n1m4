// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_core::memory::JournalKind;
use anima_core::settings::CardsSettings;
use anima_runtime::memory::{MemoryCancellation, MemoryScope};
use anima_runtime::{ProfilePaths, Runtime as MemoryRuntime, RuntimeHandle};
use anima_store::{Database, StoredEchoChip, StoredSummary};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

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
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let runtime = MemoryRuntime::open(paths.clone()).unwrap();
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
        let _entered = self.executor.enter();
        let app = anima_app::test_app_with_runtime("memory", SIZE, self.runtime.take().unwrap());
        let mut ui = app.headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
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
        self.executor
            .block_on(self.handle.upsert_summaries(
                self.scope.clone(),
                vec![StoredSummary {
                    id: id.into(),
                    day: day.into(),
                    content: content.into(),
                    source_session_ids: vec![],
                    token_estimate: 1,
                    created_at: 1,
                    character_id: self.scope.character_id().map(str::to_owned),
                    universe_id: self.scope.universe_id().map(str::to_owned),
                }],
            ))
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

fn summary_ids(fixture: &Fixture) -> Vec<String> {
    let mut ids = fixture
        .executor
        .block_on(fixture.handle.summaries(fixture.scope.clone(), None))
        .unwrap()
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
    let mut ui = fixture.app();
    wait_for(&mut ui, |tree| node(tree, "memory-journal-empty").is_some());
    fill(
        &mut ui,
        "memory-journal-content",
        "",
        "Private observatory draft",
    );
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
