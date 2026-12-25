// SPDX-License-Identifier: MIT

//! Echo-chip guards, summary/journal write validation and retrieval edges
//! against the real runtime API.

use anima_core::memory::JournalKind;
use anima_runtime::memory::{MemoryCancellation, MemoryScope};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{StoredEchoChip, StoredSummary};

fn scope(character: &str, universe: &str) -> MemoryScope {
    MemoryScope::new(Some(character), Some(universe)).unwrap()
}

fn summary(id: &str, content: &str, owner: &MemoryScope) -> StoredSummary {
    StoredSummary {
        id: id.into(),
        day: "2026-11-26".into(),
        content: content.into(),
        source_session_ids: vec!["s1".into()],
        token_estimate: 3,
        created_at: 1_764_000_000_000_000,
        character_id: owner.character_id().map(str::to_owned),
        universe_id: owner.universe_id().map(str::to_owned),
    }
}

fn chip(id: &str, payload: &str, owner: &MemoryScope) -> StoredEchoChip {
    StoredEchoChip {
        id: id.into(),
        character_id: owner.character_id().unwrap().into(),
        universe_id: owner.universe_id().map(str::to_owned),
        chip_json: payload.into(),
        created_at: 1_700_000_000_000,
    }
}

#[tokio::test]
async fn summary_empty_content_is_rejected_before_any_write() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    assert!(h
        .upsert_summaries(owner.clone(), vec![summary("summary-blank", "   ", &owner)],)
        .await
        .is_err());
    assert!(h.summaries(owner.clone(), None).await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_whitespace_append_is_silent_no_op_and_empty_search_lists_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    assert!(h
        .append_journal(owner.clone(), JournalKind::Note, "   ".into(), None,)
        .await
        .is_err());
    let rows = h
        .search_journal(owner.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert!(rows.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn echo_chip_create_guard_rejects_incomplete_and_foreign_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    let other = scope("bea", "observatory");
    let valid = chip("chip-good", r#"{"label":"note"}"#, &owner);
    assert!(h
        .upsert_echo_chip(owner.clone(), valid.clone())
        .await
        .is_ok());
    let blank = chip("", "payload", &owner);
    assert!(h.upsert_echo_chip(owner.clone(), blank).await.is_err());
    let empty_payload = chip("chip-empty", "", &owner);
    assert!(h
        .upsert_echo_chip(owner.clone(), empty_payload)
        .await
        .is_ok());
    let foreign = chip("chip-good", "payload", &other);
    assert!(h.upsert_echo_chip(other.clone(), foreign).await.is_err());
    assert!(h
        .upsert_echo_chip(owner.clone(), chip("chip-good", "intruder", &owner))
        .await
        .is_ok());
    let stored = h.echo_chips(owner.clone()).await.unwrap();
    assert_eq!(stored.len(), 2);
    assert_eq!(
        stored
            .iter()
            .find(|row| row.id == "chip-good")
            .unwrap()
            .chip_json,
        "intruder"
    );
    assert_eq!(
        stored
            .iter()
            .find(|row| row.id == "chip-empty")
            .unwrap()
            .chip_json,
        ""
    );
    assert!(!h
        .delete_echo_chip(other.clone(), "chip-good")
        .await
        .unwrap());
    assert_eq!(h.echo_chips(owner.clone()).await.unwrap().len(), 2);
    assert!(h
        .delete_echo_chip(owner.clone(), "chip-good")
        .await
        .unwrap());
    let remaining = h.echo_chips(owner).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "chip-empty");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_delete_is_exact_owner_and_foreign_miss() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    let other = scope("bea", "observatory");
    let id = h
        .append_journal(owner.clone(), JournalKind::Note, "Entry e1".into(), None)
        .await
        .unwrap();
    assert!(!h.delete_journal(other.clone(), &id).await.unwrap());
    assert!(h.delete_journal(owner.clone(), &id).await.unwrap());
    assert!(!h.delete_journal(owner.clone(), &id).await.unwrap());
    let remaining = h
        .search_journal(owner.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert!(remaining.is_empty());
    let survivor = h
        .append_journal(
            owner.clone(),
            JournalKind::Note,
            "Unrelated sibling".into(),
            None,
        )
        .await
        .unwrap();
    let doomed = h
        .append_journal(
            owner.clone(),
            JournalKind::Milestone,
            "Delete me".into(),
            None,
        )
        .await
        .unwrap();
    assert!(h.delete_journal(owner.clone(), &doomed).await.unwrap());
    let kept = h
        .search_journal(owner.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, survivor);
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = reopened.handle();
    let persisted = h
        .search_journal(owner, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, survivor);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn retrieval_is_unavailable_without_backend_and_not_an_empty_library() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    h.append_journal(owner.clone(), JournalKind::Note, "dust mote".into(), None)
        .await
        .unwrap();
    let result = h
        .retrieve_memories(
            owner.clone(),
            "dust mote",
            Some(anima_runtime::memory::MemorySource::Journal),
            10,
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert!(matches!(
        result,
        anima_runtime::memory::RetrievalResult::Unavailable
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_search_lists_only_the_selected_scope_and_ignores_embedding_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("aria", "observatory");
    let first = h
        .append_journal(
            owner.clone(),
            JournalKind::Note,
            "memo: Met Aria at the observatory".into(),
            Some(vec![1.0, 0.0]),
        )
        .await
        .unwrap();
    let second = h
        .append_journal(
            owner.clone(),
            JournalKind::Milestone,
            "A quiet milestone".into(),
            None,
        )
        .await
        .unwrap();
    let found = h
        .search_journal(owner.clone(), "memo", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].id, first);
    assert!(found.entries[0].embedding.is_none());
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = reopened.handle();
    let rows = h
        .search_journal(owner.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(rows.len(), 2);
    let first_row = rows.iter().find(|row| row.id == first).unwrap();
    assert_eq!(first_row.content, "memo: Met Aria at the observatory");
    assert_eq!(first_row.character_id.as_deref(), Some("aria"));
    assert_eq!(first_row.universe_id.as_deref(), Some("observatory"));
    assert!(first_row.embedding.is_none());
    let second_row = rows.iter().find(|row| row.id == second).unwrap();
    assert_eq!(second_row.content, "A quiet milestone");
    assert_eq!(second_row.character_id.as_deref(), Some("aria"));
    assert_eq!(second_row.universe_id.as_deref(), Some("observatory"));
    reopened.shutdown().await.unwrap();
}
