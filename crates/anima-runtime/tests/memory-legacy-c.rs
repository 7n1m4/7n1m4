// SPDX-License-Identifier: MIT
//! Legacy memory/cards/session cases ported to the profile-local runtime.

use anima_core::memory::JournalKind;
use anima_core::{AiriSystemEvent, EventCategory};
use anima_runtime::memory::{MemoryCancellation, MemoryScope};
use anima_runtime::story::StoryError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{StoredEchoChip, StoredSummary};
use serde_json::json;

fn scope(character: &str, universe: &str) -> MemoryScope {
    MemoryScope::new(Some(character), Some(universe)).unwrap()
}

fn summary(id: &str, day: &str, content: &str, scope: &MemoryScope) -> StoredSummary {
    StoredSummary {
        id: id.into(),
        day: day.into(),
        content: content.into(),
        source_session_ids: vec!["s1".into()],
        token_estimate: 3,
        created_at: 1_764_000_000_000_000,
        character_id: scope.character_id().map(str::to_owned),
        universe_id: scope.universe_id().map(str::to_owned),
    }
}

fn chip(id: &str, payload: &str, scope: &MemoryScope, created_at: i64) -> StoredEchoChip {
    StoredEchoChip {
        id: id.into(),
        character_id: scope.character_id().unwrap().into(),
        universe_id: scope.universe_id().map(str::to_owned),
        chip_json: payload.into(),
        created_at,
    }
}

#[tokio::test]
async fn stmm_authority_sequence_preserves_fields_and_delete_never_resurrects() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = MemoryScope::default();
    let row = StoredSummary {
        id: "summary-1".into(),
        day: "2026-11-25".into(),
        content: "A summary".into(),
        source_session_ids: vec!["s1".into()],
        token_estimate: 3,
        created_at: 1_764_000_000_000_000,
        character_id: None,
        universe_id: None,
    };
    assert_eq!(
        h.upsert_summaries(owner.clone(), vec![row.clone()])
            .await
            .unwrap(),
        1
    );
    let listed = h.summaries(owner.clone(), None).await.unwrap();
    assert_eq!(listed, vec![row.clone()]);
    assert_eq!(listed[0].token_estimate, 3);
    assert_eq!(listed[0].created_at, 1_764_000_000_000_000);
    assert_eq!(listed[0].source_session_ids, ["s1"]);
    assert_eq!(
        h.upsert_summaries(owner.clone(), vec![row]).await.unwrap(),
        1
    );
    assert!(h.delete_summary(owner.clone(), "summary-1").await.unwrap());
    assert!(h.summaries(owner, None).await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cards_golden_flow_mints_ids_keeps_documents_and_deletes() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let document = r#"{"data":{"name":"Aria"},"spec":"chara_card_v2"}"#;
    let created = h.create_card("Aria", document.into()).await.unwrap();
    assert!(!created.id.is_empty());
    assert_ne!(created.id, "card-7");
    assert_eq!(created.name, "Aria");
    assert_eq!(created.document, document);
    assert_eq!(
        h.card(&created.id).await.unwrap().unwrap().document,
        document
    );
    let page = h.cards_page(50, None).await.unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, created.id);
    assert!(page.next.is_none());
    let updated_document =
        r#"{"data":{"name":"Aria","description":"updated"},"spec":"chara_card_v2"}"#;
    let updated = h
        .update_card(&created.id, Some("Aria"), updated_document.into())
        .await
        .unwrap();
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.document, updated_document);
    assert!(h.delete_card(&created.id).await.unwrap());
    assert!(h.card(&created.id).await.unwrap().is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_metadata_and_dating_evaluations_clamp_at_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let metadata = json!({
        "characterId": "char-hiyori",
        "universeId": "univ-tokyo",
        "customTag": "e2e",
    });
    let created = h
        .create_session_with_metadata("Evening Chat", metadata)
        .await
        .unwrap();
    assert_eq!(created.title, "Evening Chat");
    assert_eq!(created.metadata["characterId"], "char-hiyori");
    assert_eq!(created.metadata["universeId"], "univ-tokyo");
    assert_eq!(created.metadata["customTag"], "e2e");
    let mut state = h.story_state("char-hiyori").await.unwrap();
    state.universe_id = Some("univ-tokyo".into());
    state.intimacy = Some(50.0);
    state.tension = 10.0;
    let state = h.save_story(state, 0).await.unwrap();
    let evaluated = h
        .evaluate_story(
            "char-hiyori",
            state.revision,
            r#"{"intimacyChange": 200, "tensionChange": -999, "mood": "ecstatic"}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!(evaluated.intimacy, Some(100.0));
    assert_eq!(evaluated.tension, 0.0);
    assert_eq!(evaluated.emotion.as_deref(), Some("ecstatic"));
    let error = h
        .evaluate_story(
            "char-hiyori",
            evaluated.revision,
            "plain text without json".into(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoryError::InvalidState));
    assert_eq!(h.story_state("char-hiyori").await.unwrap(), evaluated);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_search_is_scoped_across_characters_and_universes() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    let a1 = h
        .append_journal(
            a.clone(),
            JournalKind::Milestone,
            "Alpha scope: constellations over the hilltop".into(),
            Some(vec![1.0, 0.0, 0.0]),
        )
        .await
        .unwrap();
    let a2 = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "Alpha other note".into(),
            None,
        )
        .await
        .unwrap();
    let b1 = h
        .append_journal(
            b.clone(),
            JournalKind::Note,
            "Beta constellations".into(),
            Some(vec![1.0, 0.0, 0.0]),
        )
        .await
        .unwrap();
    let a_entries = h
        .search_journal(a.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(a_entries.len(), 2);
    assert!(a_entries.iter().any(|e| e.id == a1));
    assert!(a_entries.iter().any(|e| e.id == a2));
    assert!(!a_entries.iter().any(|e| e.id == b1));
    let b_entries = h
        .search_journal(b, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(b_entries.len(), 1);
    assert_eq!(b_entries[0].id, b1);
    let a_substr = h
        .search_journal(a, "constellations", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(a_substr.len(), 1);
    assert_eq!(a_substr[0].id, a1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_scope_isolation_preserves_foreign_scope_on_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    let a1 = summary("stmm-a-1", "2026-12-15", "Alpha daily summary one", &a);
    let a2 = summary("stmm-a-2", "2026-12-16", "Alpha daily summary two", &a);
    let b1 = summary("stmm-b-1", "2026-12-15", "Beta daily summary one", &b);
    assert_eq!(
        h.upsert_summaries(a.clone(), vec![a1, a2]).await.unwrap(),
        2
    );
    assert_eq!(h.upsert_summaries(b.clone(), vec![b1]).await.unwrap(), 1);
    let a_summaries = h.summaries(a.clone(), None).await.unwrap();
    assert_eq!(a_summaries.len(), 2);
    assert!(a_summaries.iter().any(|s| s.id == "stmm-a-1"));
    assert!(a_summaries.iter().any(|s| s.id == "stmm-a-2"));
    let b_summaries = h.summaries(b.clone(), None).await.unwrap();
    assert_eq!(b_summaries.len(), 1);
    assert_eq!(b_summaries[0].id, "stmm-b-1");
    assert!(h.delete_summary(a.clone(), "stmm-a-1").await.unwrap());
    let a_after = h.summaries(a, None).await.unwrap();
    assert_eq!(a_after.len(), 1);
    assert_eq!(a_after[0].id, "stmm-a-2");
    let b_after = h.summaries(b, None).await.unwrap();
    assert_eq!(b_after.len(), 1);
    assert_eq!(b_after[0].id, "stmm-b-1");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn echo_scope_isolation_preserves_foreign_chip_on_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    h.upsert_echo_chip(
        a.clone(),
        chip(
            "chip-a-1",
            r#"{"label":"stargazer","weight":0.9}"#,
            &a,
            1_700_000_100_000,
        ),
    )
    .await
    .unwrap();
    h.upsert_echo_chip(
        b.clone(),
        chip(
            "chip-b-1",
            r#"{"label":"riverwalker","weight":0.4}"#,
            &b,
            1_700_000_200_000,
        ),
    )
    .await
    .unwrap();
    let a_chips = h.echo_chips(a.clone()).await.unwrap();
    assert_eq!(a_chips.len(), 1);
    assert_eq!(a_chips[0].id, "chip-a-1");
    assert_eq!(a_chips[0].universe_id.as_deref(), Some("SCOPE-A-UNIV"));
    let b_chips = h.echo_chips(b.clone()).await.unwrap();
    assert_eq!(b_chips.len(), 1);
    assert!(h.delete_echo_chip(a.clone(), "chip-a-1").await.unwrap());
    assert!(h.echo_chips(a).await.unwrap().is_empty());
    let b_after = h.echo_chips(b).await.unwrap();
    assert_eq!(b_after.len(), 1);
    assert_eq!(b_after[0].id, "chip-b-1");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_alpha_pillars_empties_alpha_and_keeps_every_beta_record() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    let j_a = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "Alpha journal entry to be deleted".into(),
            None,
        )
        .await
        .unwrap();
    let j_b = h
        .append_journal(
            b.clone(),
            JournalKind::Note,
            "Beta journal entry kept".into(),
            None,
        )
        .await
        .unwrap();
    h.upsert_summaries(
        a.clone(),
        vec![summary("stmm-del-a", "2026-12-15", "Alpha summary", &a)],
    )
    .await
    .unwrap();
    h.upsert_summaries(
        b.clone(),
        vec![summary("stmm-del-b", "2026-12-15", "Beta summary", &b)],
    )
    .await
    .unwrap();
    h.upsert_echo_chip(a.clone(), chip("echo-del-a", "alpha chip", &a, 1))
        .await
        .unwrap();
    h.upsert_echo_chip(b.clone(), chip("echo-del-b", "beta chip", &b, 2))
        .await
        .unwrap();
    assert!(h.delete_journal(a.clone(), &j_a).await.unwrap());
    assert!(h.delete_summary(a.clone(), "stmm-del-a").await.unwrap());
    assert!(h.delete_echo_chip(a.clone(), "echo-del-a").await.unwrap());
    assert!(h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries
        .is_empty());
    let b_journal = h
        .search_journal(b.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(b_journal.len(), 1);
    assert_eq!(b_journal[0].id, j_b);
    let b_summaries = h.summaries(b.clone(), None).await.unwrap();
    assert_eq!(b_summaries.len(), 1);
    assert_eq!(b_summaries[0].id, "stmm-del-b");
    let b_echo = h.echo_chips(b).await.unwrap();
    assert_eq!(b_echo.len(), 1);
    assert_eq!(b_echo[0].id, "echo-del-b");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn all_memory_pillars_stay_scoped_and_global_event_clear_empties_log() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    let ja = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "Alpha journal marker".into(),
            None,
        )
        .await
        .unwrap();
    let jb = h
        .append_journal(
            b.clone(),
            JournalKind::Note,
            "Beta journal marker".into(),
            None,
        )
        .await
        .unwrap();
    h.upsert_summaries(
        a.clone(),
        vec![summary(
            "sum-all-a",
            "2026-12-15",
            "Alpha summary marker",
            &a,
        )],
    )
    .await
    .unwrap();
    h.upsert_summaries(
        b.clone(),
        vec![summary(
            "sum-all-b",
            "2026-12-15",
            "Beta summary marker",
            &b,
        )],
    )
    .await
    .unwrap();
    h.upsert_echo_chip(a.clone(), chip("echo-all-a", "alpha chip", &a, 1))
        .await
        .unwrap();
    h.upsert_echo_chip(b.clone(), chip("echo-all-b", "beta chip", &b, 2))
        .await
        .unwrap();
    h.append_event(AiriSystemEvent {
        id: "event-1".into(),
        timestamp: 1_700_000_000_000,
        iso_time: String::new(),
        category: EventCategory::Chat,
        event_type: "turn.complete".into(),
        source: "memory-legacy-c".into(),
        text_summary: "Alpha scope event".into(),
        autonomous: Some(false),
        payload: None,
        inspectable: Some(false),
    })
    .await
    .unwrap();
    let a_journal = h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(a_journal.len(), 1);
    assert_eq!(a_journal[0].id, ja);
    let b_journal = h
        .search_journal(b.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(b_journal.len(), 1);
    assert_eq!(b_journal[0].id, jb);
    let b_echo = h.echo_chips(b).await.unwrap();
    assert_eq!(b_echo.len(), 1);
    assert_eq!(b_echo[0].id, "echo-all-b");
    h.clear_events().await.unwrap();
    assert!(h.recent_events(10).await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_note_fields_survive_reopen_and_other_profile_stays_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    let id = h
        .append_journal(owner.clone(), JournalKind::Note, "daemon note".into(), None)
        .await
        .unwrap();
    assert!(!id.is_empty());
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let rows = reopened
        .handle()
        .search_journal(owner, "daemon note", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].kind, "note");
    assert_eq!(rows[0].content, "daemon note");
    reopened.shutdown().await.unwrap();
    let other = tempfile::tempdir().unwrap();
    let other_runtime = Runtime::open(ProfilePaths::preview(other.path()).unwrap()).unwrap();
    let rows = other_runtime
        .handle()
        .search_journal(
            scope("aria", "observatory"),
            "",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap()
        .entries;
    assert!(rows.is_empty());
    other_runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_attribution_and_note_kind_are_retrieved_from_selected_store() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    let mut row = summary(
        "summary-daemon",
        "2026-11-26",
        "Summary with more context",
        &owner,
    );
    row.created_at = 1_700_000_000_123;
    assert_eq!(
        h.upsert_summaries(owner.clone(), vec![row.clone()])
            .await
            .unwrap(),
        1
    );
    assert_eq!(h.summaries(owner.clone(), None).await.unwrap(), vec![row]);
    let id = h
        .append_journal(owner.clone(), JournalKind::Note, "daemon note".into(), None)
        .await
        .unwrap();
    assert!(!id.is_empty());
    let found = h
        .search_journal(owner, "daemon note", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, id);
    assert_eq!(found[0].kind, "note");
    assert_eq!(found[0].content, "daemon note");
    assert_eq!(found[0].character_id.as_deref(), Some("aria"));
    assert_eq!(found[0].universe_id.as_deref(), Some("observatory"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cross_scope_deletes_reject_foreign_ids_and_keep_both_universes_exact() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("SCOPE-A-CHAR", "SCOPE-A-UNIV");
    let b = scope("SCOPE-B-CHAR", "SCOPE-B-UNIV");
    let ja = h
        .append_journal(a.clone(), JournalKind::Note, "Alpha kept note".into(), None)
        .await
        .unwrap();
    let jb = h
        .append_journal(b.clone(), JournalKind::Note, "Beta kept note".into(), None)
        .await
        .unwrap();
    let sa = summary("sum-cross-a", "2026-12-20", "Alpha kept summary", &a);
    let sb = summary("sum-cross-b", "2026-12-20", "Beta kept summary", &b);
    h.upsert_summaries(a.clone(), vec![sa.clone()])
        .await
        .unwrap();
    h.upsert_summaries(b.clone(), vec![sb.clone()])
        .await
        .unwrap();
    let ca = chip("echo-cross-a", "alpha kept chip", &a, 11);
    let cb = chip("echo-cross-b", "beta kept chip", &b, 22);
    h.upsert_echo_chip(a.clone(), ca.clone()).await.unwrap();
    h.upsert_echo_chip(b.clone(), cb.clone()).await.unwrap();
    assert!(!h.delete_journal(a.clone(), &jb).await.unwrap());
    assert!(!h.delete_summary(a.clone(), "sum-cross-b").await.unwrap());
    assert!(!h.delete_echo_chip(a.clone(), "echo-cross-b").await.unwrap());
    assert!(!h.delete_journal(b.clone(), &ja).await.unwrap());
    assert!(!h.delete_summary(b.clone(), "sum-cross-a").await.unwrap());
    assert!(!h.delete_echo_chip(b.clone(), "echo-cross-a").await.unwrap());
    let a_journal = h
        .search_journal(a.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(a_journal.len(), 1);
    assert_eq!(a_journal[0].id, ja);
    assert_eq!(a_journal[0].content, "Alpha kept note");
    let b_journal = h
        .search_journal(b.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(b_journal.len(), 1);
    assert_eq!(b_journal[0].id, jb);
    assert_eq!(b_journal[0].content, "Beta kept note");
    assert_eq!(h.summaries(a.clone(), None).await.unwrap(), vec![sa]);
    assert_eq!(h.summaries(b.clone(), None).await.unwrap(), vec![sb]);
    assert_eq!(h.echo_chips(a.clone()).await.unwrap(), vec![ca]);
    assert_eq!(h.echo_chips(b.clone()).await.unwrap(), vec![cb]);
    runtime.shutdown().await.unwrap();
}
