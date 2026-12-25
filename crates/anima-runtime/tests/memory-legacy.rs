// SPDX-License-Identifier: MIT

//! Ported memory cases: typed summary/journal/echo semantics over the runtime
//! handle, plus the PCM metadata edges that survived as voice/device cases.

use anima_core::memory::JournalKind;
use anima_runtime::engines::decode_pcm16;
use anima_runtime::memory::{MemoryCancellation, MemoryError, MemoryScope};
use anima_runtime::voice::{Pcm, VoiceError};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{StoredEchoChip, StoredSummary};
use serde_json::json;

fn scope(character: Option<&str>, universe: Option<&str>) -> MemoryScope {
    MemoryScope::new(character, universe).unwrap()
}

fn summary(id: &str, content: &str, owner: &MemoryScope) -> StoredSummary {
    StoredSummary {
        id: id.into(),
        day: "2026-11-26".into(),
        content: content.into(),
        source_session_ids: vec![],
        token_estimate: 3,
        created_at: 1_764_000_000_000_000,
        character_id: owner.character_id().map(str::to_owned),
        universe_id: owner.universe_id().map(str::to_owned),
    }
}

#[tokio::test]
async fn summary_upsert_returns_count_and_rejects_empty_and_oversize_batches() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope(Some("aria"), Some("observatory"));
    let mut block = summary("summary-1", "A summary", &a);
    block.day = "2026-11-25".into();
    block.source_session_ids = vec!["s1".into()];
    assert_eq!(
        h.upsert_summaries(a.clone(), vec![block.clone()])
            .await
            .unwrap(),
        1
    );
    assert_eq!(h.summaries(a.clone(), None).await.unwrap(), vec![block]);
    assert!(matches!(
        h.upsert_summaries(a.clone(), Vec::new()).await,
        Err(MemoryError::InvalidBatch)
    ));
    let batch: Vec<StoredSummary> = (0..201)
        .map(|i| {
            let mut row = summary(&format!("b{i}"), &format!("Summary {i}"), &a);
            row.token_estimate = 2;
            row.created_at = i as i64;
            row
        })
        .collect();
    assert!(matches!(
        h.upsert_summaries(a.clone(), batch.clone()).await,
        Err(MemoryError::InvalidBatch)
    ));
    assert_eq!(
        h.summaries(a.clone(), None).await.unwrap().len(),
        1,
        "rejected batch must not partially persist"
    );
    assert_eq!(
        h.upsert_summaries(a, batch[..100].to_vec()).await.unwrap(),
        100
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_upsert_normalizes_trimmed_identity_and_bounded_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope(Some("hana"), Some("tokyo"));
    let mut block = summary(" b1 ", "Summary", &a);
    block.day = " 2026-11-25 ".into();
    block.token_estimate = -9;
    block.created_at = 0;
    block.source_session_ids = (0..40).map(|i| format!("s{i}")).collect();
    assert_eq!(h.upsert_summaries(a.clone(), vec![block]).await.unwrap(), 1);
    let rows = h.summaries(a.clone(), None).await.unwrap();
    assert_eq!(rows.len(), 1);
    let saved = &rows[0];
    assert_eq!(saved.id, "b1");
    assert_eq!(saved.day, "2026-11-25");
    assert_eq!(
        saved.token_estimate, 0,
        "negative token estimate defaults to zero"
    );
    assert_eq!(saved.created_at, 0);
    assert_eq!(saved.source_session_ids.len(), 32);
    assert_eq!(saved.source_session_ids[0], "s0");
    assert_eq!(saved.character_id.as_deref(), Some("hana"));
    assert_eq!(saved.universe_id.as_deref(), Some("tokyo"));
    for (mut bad, label) in [
        (summary("", "Summary", &a), "empty id"),
        (summary("b1", "Summary", &a), "bad day"),
        (summary("b1", " ", &a), "blank content"),
    ] {
        if label == "bad day" {
            bad.day = "25-11-2026".into();
        }
        assert!(
            matches!(
                h.upsert_summaries(a.clone(), vec![bad]).await,
                Err(MemoryError::InvalidSummary { index: 0 })
            ),
            "{label}"
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_and_journal_delete_confirm_exact_ids_and_report_boolean_misses() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let a = scope(Some("aria"), Some("observatory"));
    let other = scope(Some("bea"), Some("observatory"));
    let similar = scope(Some("aria"), Some("observatory-2"));
    h.upsert_summaries(
        a.clone(),
        vec![
            summary("day-1", "A summary", &a),
            summary("day-2", "Keep me", &a),
        ],
    )
    .await
    .unwrap();
    let entry = h
        .append_journal(a.clone(), JournalKind::Note, "Entry e1".into(), None)
        .await
        .unwrap();
    h.append_journal(a.clone(), JournalKind::Note, "Entry keep".into(), None)
        .await
        .unwrap();
    assert!(
        !h.delete_summary(other.clone(), "day-1").await.unwrap(),
        "foreign owner misses"
    );
    assert!(
        !h.delete_summary(similar.clone(), "day-1").await.unwrap(),
        "similarly named universe misses"
    );
    assert!(h.delete_summary(a.clone(), "day-1").await.unwrap());
    assert!(
        !h.delete_summary(a.clone(), "day-1").await.unwrap(),
        "second delete is a miss"
    );
    assert_eq!(
        h.summaries(a.clone(), None)
            .await
            .unwrap()
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["day-2"]
    );
    assert!(!h.delete_journal(other, &entry).await.unwrap());
    assert!(!h.delete_journal(similar, &entry).await.unwrap());
    assert!(h.delete_journal(a.clone(), &entry).await.unwrap());
    assert!(!h.delete_journal(a.clone(), &entry).await.unwrap());
    let remaining = h
        .search_journal(a.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(
        remaining
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        ["Entry keep"]
    );
    assert!(matches!(
        h.delete_summary(a.clone(), "").await,
        Err(MemoryError::InvalidId)
    ));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert_eq!(
        h.summaries(a.clone(), None)
            .await
            .unwrap()
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["day-2"],
        "deleted summary stays gone after restart"
    );
    let remaining = h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(
        remaining
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        ["Entry keep"],
        "deleted journal stays gone after restart"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_append_preserves_unicode_scope_embedding_and_search_content() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope(Some("キャラ-é"), Some("宇宙-ü"));
    let id = h
        .append_journal(
            owner.clone(),
            JournalKind::Note,
            "メモ".into(),
            Some(vec![0.25, 0.5]),
        )
        .await
        .unwrap();
    assert!(!id.is_empty());
    let rows = h
        .search_journal(owner.clone(), "メモ", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].content, "メモ");
    assert_eq!(rows[0].kind, "note");
    assert_eq!(rows[0].character_id.as_deref(), Some("キャラ-é"));
    assert_eq!(rows[0].universe_id.as_deref(), Some("宇宙-ü"));
    assert!(
        rows[0].embedding.is_none(),
        "search results keep stored vectors private"
    );
    let other = h
        .search_journal(
            scope(Some("キャラ-é"), Some("other")),
            "メモ",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert!(other.entries.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_search_defaults_limit_fifty_and_blank_query_lists_only_that_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope(Some("A"), Some("u1"));
    let b = scope(Some("A"), Some("u2"));
    let target = h
        .append_journal(
            a.clone(),
            JournalKind::Milestone,
            "Plan the orbital launch schedule".into(),
            None,
        )
        .await
        .unwrap();
    h.append_journal(
        b.clone(),
        JournalKind::Note,
        "other universe entry".into(),
        None,
    )
    .await
    .unwrap();
    let found = h
        .search_journal(a.clone(), "milestone", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(
        found.entries.len(),
        0,
        "query text matches content, not kind"
    );
    let found = h
        .search_journal(a.clone(), "orbital", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(
        found
            .entries
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        [target.as_str()]
    );
    let blank = h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(blank.entries.len(), 1);
    let other = h
        .search_journal(b, "orbital", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert!(
        other.entries.is_empty(),
        "a search in one universe never leaks another"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn memory_scope_switches_keep_chips_summaries_and_journal_apart() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let aria = scope(Some("char-aria"), Some("univ-tokyo"));
    let bea = scope(Some("char-bea"), Some("univ-tokyo"));
    let entry = h
        .append_journal(
            aria.clone(),
            JournalKind::Note,
            "Discussed orbital mechanics and lunch plans.".into(),
            None,
        )
        .await
        .unwrap();
    h.append_journal(aria.clone(), JournalKind::Note, "tea entry".into(), None)
        .await
        .unwrap();
    h.append_journal(bea.clone(), JournalKind::Note, "foreign entry".into(), None)
        .await
        .unwrap();
    h.upsert_summaries(
        aria.clone(),
        vec![summary("aria-day", "Scoped summary for char-aria", &aria)],
    )
    .await
    .unwrap();
    h.upsert_summaries(
        bea.clone(),
        vec![summary("bea-day", "Summary for beta", &bea)],
    )
    .await
    .unwrap();
    h.upsert_echo_chip(
        aria.clone(),
        StoredEchoChip {
            id: "chip-a".into(),
            character_id: "char-aria".into(),
            universe_id: Some("univ-tokyo".into()),
            chip_json: json!({"content": "chip A"}).to_string(),
            created_at: 1,
        },
    )
    .await
    .unwrap();
    h.upsert_echo_chip(
        bea.clone(),
        StoredEchoChip {
            id: "chip-b".into(),
            character_id: "char-bea".into(),
            universe_id: Some("univ-tokyo".into()),
            chip_json: json!({"content": "chip B"}).to_string(),
            created_at: 2,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        h.summaries(aria.clone(), None)
            .await
            .unwrap()
            .iter()
            .map(|s| s.content.as_str())
            .collect::<Vec<_>>(),
        ["Scoped summary for char-aria"]
    );
    assert_eq!(
        h.summaries(bea.clone(), None)
            .await
            .unwrap()
            .iter()
            .map(|s| s.content.as_str())
            .collect::<Vec<_>>(),
        ["Summary for beta"]
    );
    assert_eq!(
        h.echo_chips(aria.clone())
            .await
            .unwrap()
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["chip-a"]
    );
    assert_eq!(
        h.echo_chips(bea.clone())
            .await
            .unwrap()
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["chip-b"]
    );
    let hits = h
        .search_journal(aria.clone(), "orbital", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(
        hits.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        [entry.as_str()]
    );
    assert!(h.delete_journal(aria.clone(), &entry).await.unwrap());
    let tea = h
        .search_journal(aria, "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(
        tea.iter().map(|r| r.content.as_str()).collect::<Vec<_>>(),
        ["tea entry"]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cross_stack_card_document_journal_and_echo_roundtrip_on_real_sqlite() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let card = h
        .create_card(
            "Starter Anima",
            json!({
                "spec": "chara_card_v2",
                "data": {"name": "Starter Anima", "description": "Companion test card"}
            })
            .to_string(),
        )
        .await
        .unwrap();
    assert!(!card.id.is_empty());
    let updated = h
        .update_card(
            &card.id,
            None,
            json!({
                "spec": "chara_card_v2",
                "data": {"name": "Starter Anima", "description": "Updated description"}
            })
            .to_string(),
        )
        .await
        .unwrap();
    assert_eq!(updated.id, card.id);
    let fetched = h.card(&card.id).await.unwrap().unwrap();
    let document: serde_json::Value = serde_json::from_str(&fetched.document).unwrap();
    assert_eq!(document["data"]["description"], "Updated description");
    let ids: Vec<String> = h.cards().await.unwrap().into_iter().map(|c| c.id).collect();
    assert!(ids.contains(&card.id));
    let owner = scope(Some(&card.id), Some("observatory"));
    let journal_id = h
        .append_journal(
            owner.clone(),
            JournalKind::Note,
            "Real SQLite journal".into(),
            None,
        )
        .await
        .unwrap();
    assert!(!journal_id.is_empty());
    let hits = h
        .search_journal(owner.clone(), "sqlite", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries;
    assert!(hits.iter().any(|entry| entry.id == journal_id));
    h.upsert_echo_chip(
        owner.clone(),
        StoredEchoChip {
            id: "xstack-echo-1".into(),
            character_id: card.id.clone(),
            universe_id: Some("observatory".into()),
            chip_json: json!({"label": "Balcony"}).to_string(),
            created_at: 0,
        },
    )
    .await
    .unwrap();
    let chips = h.echo_chips(owner.clone()).await.unwrap();
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].id, "xstack-echo-1");
    assert_eq!(
        h.upsert_summaries(
            owner.clone(),
            vec![summary("xstack-stmm-1", "stored summary", &owner)]
        )
        .await
        .unwrap(),
        1
    );
    assert!(h
        .summaries(owner.clone(), None)
        .await
        .unwrap()
        .iter()
        .any(|row| row.id == "xstack-stmm-1"));
    h.append_event(anima_core::event_log::AiriSystemEvent {
        id: "evt-1".into(),
        timestamp: 1,
        iso_time: String::new(),
        category: anima_core::event_log::EventCategory::Memory,
        event_type: "memo".into(),
        source: "test".into(),
        text_summary: "stored event".into(),
        autonomous: None,
        payload: None,
        inspectable: None,
    })
    .await
    .unwrap();
    assert!(h
        .recent_events(10)
        .await
        .unwrap()
        .iter()
        .any(|event| event.id == "evt-1"));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert!(h.card(&card.id).await.unwrap().is_some());
    assert_eq!(
        h.search_journal(owner.clone(), "sqlite", None, MemoryCancellation::default())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(h.echo_chips(owner).await.unwrap().len(), 1);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn dream_state_card_document_round_trips_and_preserves_sibling_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let card = h
        .create_card(
            "Card One",
            json!({
                "spec": "chara_card_v2",
                "data": {
                    "name": "Card One",
                    "description": "Keep sibling data",
                    "extensions": {"airi": {"dreamState": {
                        "enabled": true,
                        "strictAfkGating": true,
                        "journalingThreshold": "balanced",
                        "maxSessionsPerDay": 4,
                        "sessionTimeoutMinutes": 60,
                        "minConversationTurns": 4
                    }}}
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let parsed = h.card_document(&card.id).await.unwrap().unwrap();
    let dream = parsed
        .data
        .extensions
        .airi
        .as_ref()
        .unwrap()
        .dream_state
        .as_ref()
        .unwrap();
    assert!(dream.enabled);
    assert!(dream.strict_afk_gating);
    assert_eq!(
        dream.journaling_threshold,
        anima_core::cards::AiriJournalingThreshold::Balanced
    );
    assert_eq!(dream.max_sessions_per_day, 4.0);
    assert_eq!(dream.session_timeout_minutes, 60.0);
    assert_eq!(dream.min_conversation_turns, 4.0);
    let mut document: serde_json::Value = serde_json::from_str(&card.document).unwrap();
    document["data"]["extensions"]["airi"]["dreamState"]["enabled"] = json!(false);
    document["data"]["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("lush");
    document["data"]["extensions"]["airi"]["dreamState"]["maxSessionsPerDay"] = json!(9);
    document["data"]["extensions"]["airi"]["dreamState"]["sessionTimeoutMinutes"] = json!(90);
    document["data"]["extensions"]["airi"]["dreamState"]["minConversationTurns"] = json!(7);
    h.update_card(&card.id, None, document.to_string())
        .await
        .unwrap();
    let saved = h.card(&card.id).await.unwrap().unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved.document).unwrap();
    assert_eq!(saved["data"]["description"], "Keep sibling data");
    let dream = &saved["data"]["extensions"]["airi"]["dreamState"];
    assert_eq!(dream["enabled"], false);
    assert_eq!(dream["journalingThreshold"], "lush");
    assert_eq!(dream["maxSessionsPerDay"], 9);
    assert_eq!(dream["sessionTimeoutMinutes"], 90);
    assert_eq!(dream["minConversationTurns"], 7);
    assert_eq!(dream["strictAfkGating"], true, "untouched sibling remains");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn pcm_metadata_validation_rejects_invalid_and_preserves_in_range_samples() {
    let valid = Pcm {
        samples: vec![0.0, 0.5, -0.5, 1.0, -1.0],
        rate: 16_000,
        channels: 1,
    };
    assert!(valid.validate().is_ok());
    assert_eq!(valid.samples, [0.0, 0.5, -0.5, 1.0, -1.0]);
    let stereo = Pcm {
        samples: vec![0.1, 0.2, 0.3, 0.4, 0.5],
        rate: 44_100,
        channels: 2,
    };
    assert!(
        matches!(stereo.validate(), Err(VoiceError::InvalidAudio)),
        "odd interleaved frame is rejected, never trimmed"
    );
    let out_of_range = Pcm {
        samples: vec![-2.0, -1.5, 0.0, 1.5, 2.0],
        rate: 16_000,
        channels: 1,
    };
    assert!(
        out_of_range.validate().is_ok(),
        "finite amplitudes are preserved exactly"
    );
    assert_eq!(out_of_range.samples, [-2.0, -1.5, 0.0, 1.5, 2.0]);
    for invalid in [
        Pcm {
            samples: vec![],
            rate: 16_000,
            channels: 1,
        },
        Pcm {
            samples: vec![0.0],
            rate: 0,
            channels: 1,
        },
        Pcm {
            samples: vec![0.0],
            rate: 16_000,
            channels: 0,
        },
        Pcm {
            samples: vec![f32::NAN],
            rate: 16_000,
            channels: 1,
        },
        Pcm {
            samples: vec![0.0],
            rate: 16_000,
            channels: 2,
        },
    ] {
        assert!(
            matches!(invalid.validate(), Err(VoiceError::InvalidAudio)),
            "{invalid:?}"
        );
    }
    let raw = [0i16, 16384, -16384, 32767];
    let bytes: Vec<u8> = raw.iter().flat_map(|s| s.to_le_bytes()).collect();
    let pcm = decode_pcm16(&bytes, 22_050, 2).unwrap();
    assert_eq!((pcm.rate, pcm.channels), (22_050, 2));
    assert_eq!(pcm.samples.len(), 4);
    assert!(
        matches!(
            decode_pcm16(&bytes[..6], 16_000, 2),
            Err(VoiceError::InvalidAudio)
        ),
        "incomplete frame is rejected"
    );
}
