// SPDX-License-Identifier: MIT
//! Profile-local session behavior through the production in-process runtime.

use anima_runtime::sessions::{
    ForkPoint, PageSize, SessionError, SessionSearch, SessionSearchCancellation, MAX_PAGE_SIZE,
};
use anima_runtime::transfer::TransferError;
use anima_runtime::{AppEvent, ProfilePaths, Runtime};
use anima_store::{Database, MessageRepo, SessionRepo, SettingsRepo, StoredMessage, StoredSession};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture(seed: impl FnOnce(&Database)) -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    seed(&database);
    drop(database);
    (directory, paths)
}

fn message(id: &str, session: &str, role: &str, content: &str, at: i64) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: session.into(),
        role: role.into(),
        content: content.into(),
        created_at: at,
        metadata: json!({"extension": {"source": id}, "tags": ["one", "two"]}),
    }
}

fn changed(receiver: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> usize {
    let mut count = 0;
    while let Ok(event) = receiver.try_recv() {
        if matches!(event, AppEvent::SessionsChanged) {
            count += 1;
        }
    }
    count
}

fn assert_copied(source: &[StoredMessage], copied: &[StoredMessage], session: &str) {
    assert_eq!(copied.len(), source.len());
    let source_ids: std::collections::HashSet<_> = source.iter().map(|m| &m.id).collect();
    let copied_ids: std::collections::HashSet<_> = copied.iter().map(|m| &m.id).collect();
    assert_eq!(copied_ids.len(), copied.len());
    assert!(copied_ids.is_disjoint(&source_ids));
    for (original, copy) in source.iter().zip(copied) {
        assert_eq!(copy.session_id, session);
        assert_eq!(copy.role, original.role);
        assert_eq!(copy.content, original.content);
        assert_eq!(copy.created_at, original.created_at);
        assert_eq!(copy.metadata, original.metadata);
    }
}

#[tokio::test]
async fn created_sessions_preserve_scope_identity_and_renames_across_reopen() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(handle.sessions().await.unwrap().is_empty());
    assert!(handle.activate_session(None).await.unwrap().is_none());
    let mut events = handle.subscribe();
    let metadata = json!({
        "characterId": "c1", "universeId": "u1", "nap": true,
        "extensions": {"future": [3, {"unchanged": true}]}
    });
    let created: StoredSession = handle
        .create_session_with_metadata("  nap time  ", metadata.clone())
        .await
        .unwrap();
    let bare: StoredSession = handle.create_session(" \n ").await.unwrap();
    assert!(!created.id.is_empty());
    assert_ne!(created.id, bare.id);
    assert_eq!(created.title, "nap time");
    assert_eq!(created.metadata, metadata);
    assert!(created.created_at > 0);
    assert!(created.updated_at >= created.created_at);
    assert_eq!(bare.title, "New chat");
    assert_eq!(bare.metadata, json!({}));
    assert_eq!(changed(&mut events), 2);

    let before = handle.sessions().await.unwrap();
    assert_eq!(before.len(), 2);
    assert!(before.contains(&created));
    assert!(before.contains(&bare));
    assert!(matches!(
        handle
            .create_session_with_metadata("invalid", json!("nope"))
            .await,
        Err(SessionError::InvalidMetadata)
    ));
    assert_eq!(handle.sessions().await.unwrap(), before);
    assert!(handle.history(&created.id).await.unwrap().is_empty());
    assert!(handle.history(&bare.id).await.unwrap().is_empty());
    assert_eq!(changed(&mut events), 0);

    let renamed = handle
        .rename_session(&created.id, "  Renamed session  ")
        .await
        .unwrap();
    assert_eq!(renamed.id, created.id);
    assert_eq!(renamed.created_at, created.created_at);
    assert!(renamed.updated_at >= created.updated_at);
    assert_eq!(renamed.title, "Renamed session");
    assert_eq!(renamed.metadata, metadata);
    assert_eq!(
        handle.session(&created.id).await.unwrap(),
        Some(renamed.clone())
    );
    assert!(handle.session("missing").await.unwrap().is_none());
    assert!(matches!(
        handle.rename_session("missing", "nope").await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(changed(&mut events), 1);
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().session(&created.id).await.unwrap(),
        Some(renamed)
    );
    assert_eq!(
        reopened.handle().session(&bare.id).await.unwrap(),
        Some(bare)
    );
    let (_other_directory, other_paths) = fixture(|_| {});
    let other = Runtime::open(other_paths).unwrap();
    assert!(other.handle().sessions().await.unwrap().is_empty());
    assert!(other.handle().session(&created.id).await.unwrap().is_none());
    other.shutdown().await.unwrap();
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn guarded_rename_preserves_the_exact_inactive_conversation_across_reopen() {
    let id = " thread ";
    let item = message("m", id, "user", "Keep this", 7);
    let (_directory, paths) = fixture(|database| {
        let sessions = SessionRepo::new(database.clone());
        sessions.create("thread", "Same").unwrap();
        sessions.create(id, "Same").unwrap();
        sessions
            .update(id, None, Some(&json!({"characterId":"c", "extra":[1,2]})))
            .unwrap();
        MessageRepo::new(database.clone()).insert(&item).unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let active = handle.activate_session(Some("thread")).await.unwrap();
    handle.set_draft("thread", "Unsent".into()).await.unwrap();
    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let row = rows.iter().find(|row| row.id == id).unwrap();
    let target = handle.session_title_target(row, &revision).unwrap();
    let other = handle.create_session("Unrelated").await.unwrap();
    handle.delete_session(&other.id).await.unwrap();
    let scoped = handle.set_session_universe(id, "new").await.unwrap();
    let mut events = handle.subscribe();
    let (left, right) = tokio::join!(
        handle.rename_session_if_unchanged(target.clone(), "  New title  "),
        handle.rename_session_if_unchanged(target, "New title")
    );
    let saved = match (left, right) {
        (Ok(row), Err(SessionError::Changed)) | (Err(SessionError::Changed), Ok(row)) => row,
        _ => panic!("exactly one reviewed rename should commit"),
    };
    assert_eq!(saved.id, id);
    assert_eq!(saved.title, "New title");
    assert_eq!(saved.created_at, row.created_at);
    assert_eq!(saved.metadata, scoped.metadata);
    assert_eq!(changed(&mut events), 1);
    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let row = rows.iter().find(|row| row.id == id).unwrap();
    let target = handle.session_title_target(row, &revision).unwrap();
    assert_eq!(
        handle
            .rename_session_if_unchanged(target.clone(), " New title ")
            .await
            .unwrap(),
        saved
    );
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert!(matches!(
        handle.rename_session_if_unchanged(target, "Stale").await,
        Err(SessionError::Changed)
    ));
    assert_eq!(handle.session(id).await.unwrap(), Some(saved));
    assert_eq!(handle.history(id).await.unwrap(), [item]);
    assert_eq!(handle.active_session().await.unwrap(), active);
    assert_eq!(handle.draft("thread").await.unwrap(), "Unsent");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn delayed_forks_reject_reimported_history_even_when_the_anchor_survives() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let document = |at: i64, text: &str| {
        let header = json!({"type":"session", "session":{
            "id":"s", "title":"Same", "created_at":1, "updated_at":at, "metadata":{}
        }});
        let row = json!({"type":"message", "message":message("m", "s", "user", text, 2)});
        format!("{header}\n{row}\n").into_bytes()
    };
    handle
        .import_session(document(3, "reviewed"))
        .await
        .unwrap();
    let reviewed = handle.history_revision("s").unwrap();
    // The import wins the write gate after the user chooses to fork.
    let whole = handle.fork_session("s", ForkPoint::All);
    let prefix = handle.fork_session("s", ForkPoint::ThroughMessage("m".into()));
    handle
        .import_session(document(4, "replacement"))
        .await
        .unwrap();
    let current = handle.history_revision("s").unwrap();
    assert_ne!(current, reviewed);
    let mut events = handle.subscribe();
    assert!(matches!(whole.await, Err(SessionError::Changed)));
    assert!(matches!(prefix.await, Err(SessionError::Changed)));
    assert_eq!(handle.sessions().await.unwrap().len(), 1);
    assert_eq!(changed(&mut events), 0);
    let fork = handle.fork_session("s", ForkPoint::All).await.unwrap();
    assert_eq!(
        handle.history(&fork.id).await.unwrap()[0].content,
        "replacement"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn guarded_rename_rejects_deleted_and_replaced_rows_even_before_editor_open() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let document = |at: i64, text: &str| {
        let header = json!({"type":"session", "session":{
            "id":"s", "title":"Same", "created_at":1, "updated_at":at, "metadata":{}
        }});
        let row = json!({"type":"message", "message":message("m", "s", "user", text, 2)});
        format!("{header}\n{row}\n").into_bytes()
    };
    handle
        .import_session(document(3, "original"))
        .await
        .unwrap();
    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let opened = handle.session_title_target(&rows[0], &revision).unwrap();
    assert!(handle.delete_session("s").await.unwrap());
    let mut events = handle.subscribe();
    assert!(matches!(
        handle
            .rename_session_if_unchanged(opened.clone(), "Stale")
            .await,
        Err(SessionError::NotFound)
    ));
    assert!(handle.session("s").await.unwrap().is_none());
    assert_eq!(changed(&mut events), 0);

    // The old picker row is indistinguishable from the reimported header.
    handle
        .import_session(document(3, "replacement"))
        .await
        .unwrap();
    let replacement = handle.export_session("s").await.unwrap();
    let delayed = handle.session_title_target(&rows[0], &revision).unwrap();
    let mut events = handle.subscribe();
    for target in [opened, delayed] {
        assert!(matches!(
            handle.rename_session_if_unchanged(target, "Stale").await,
            Err(SessionError::Changed)
        ));
    }
    assert_eq!(handle.export_session("s").await.unwrap(), replacement);
    assert_eq!(changed(&mut events), 0);

    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let target = handle.session_title_target(&rows[0], &revision).unwrap();
    handle
        .import_session(document(4, "new history"))
        .await
        .unwrap();
    let newer = handle.export_session("s").await.unwrap();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.rename_session_if_unchanged(target, "Stale").await,
        Err(SessionError::Changed)
    ));
    assert_eq!(handle.export_session("s").await.unwrap(), newer);
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn guarded_rename_rejects_competing_titles_recipient_changes_and_ignored_writes() {
    let (_directory, paths) = fixture(|database| {
        SessionRepo::new(database.clone())
            .create("s", " Morning ")
            .unwrap();
        MessageRepo::new(database.clone())
            .insert(&message("m", "s", "user", "Morning", 1))
            .unwrap();
        database
            .with_connection(|connection| {
                connection.execute_batch(
                    "create trigger ignore_title before update of title on sessions
                     when new.title = 'Ignored' begin select raise(ignore); end;",
                )?;
                Ok(())
            })
            .unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let original = handle.session_title_target(&rows[0], &revision).unwrap();
    let automatic = handle.auto_title_session("s").await.unwrap();
    assert_eq!(automatic.title, "Morning");
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.rename_session_if_unchanged(original, "Stale").await,
        Err(SessionError::Changed)
    ));
    assert_eq!(handle.session("s").await.unwrap(), Some(automatic));
    assert_eq!(changed(&mut events), 0);

    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let previous = handle.session_title_target(&rows[0], &revision).unwrap();
    let reassigned = handle.set_session_character("s", "other").await.unwrap();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.rename_session_if_unchanged(previous, "Stale").await,
        Err(SessionError::Changed)
    ));
    let (rows, revision) = handle.sessions_with_revision().await.unwrap();
    let current = handle.session_title_target(&rows[0], &revision).unwrap();
    assert!(matches!(
        handle.rename_session_if_unchanged(current, "Ignored").await,
        Err(SessionError::Runtime(anima_runtime::RuntimeError::Store))
    ));
    assert_eq!(handle.session("s").await.unwrap(), Some(reassigned));
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_activation_and_repeated_deletion_keep_conversations_distinct() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let metadata = json!({"characterId":"char-a", "universeId":"univ-a", "tag":"a"});
    let alpha = handle
        .create_session_with_metadata("Alpha", metadata.clone())
        .await
        .unwrap();
    let beta = handle
        .create_session_with_metadata("Beta", json!({"tag":"b"}))
        .await
        .unwrap();
    assert_ne!(alpha.id, beta.id);
    assert_eq!(alpha.title, "Alpha");
    assert_eq!(alpha.metadata, metadata);
    assert_eq!(beta.title, "Beta");
    assert_eq!(beta.metadata, json!({"tag":"b"}));
    let listed = handle.sessions().await.unwrap();
    assert!(listed.contains(&alpha));
    assert!(listed.contains(&beta));

    assert_eq!(
        handle
            .activate_session(Some(&alpha.id))
            .await
            .unwrap()
            .as_ref(),
        Some(&alpha)
    );
    assert!(matches!(
        handle.activate_session(Some("does-not-exist")).await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(
        handle.active_session().await.unwrap().as_ref(),
        Some(&alpha)
    );
    for id in [&alpha.id, &beta.id] {
        assert!(handle.delete_session(id).await.unwrap());
        assert!(!handle.delete_session(id).await.unwrap());
    }
    assert!(handle.sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_session_actions_cannot_replace_or_export_the_selected_conversation() {
    let (_directory, paths) = fixture(|database| {
        SessionRepo::new(database.clone())
            .create("kept", "Kept")
            .unwrap();
        MessageRepo::new(database.clone())
            .insert(&message("original", "kept", "user", "Keep this", 1))
            .unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let selected = handle
        .activate_session(Some("kept"))
        .await
        .unwrap()
        .unwrap();
    let history = handle.history("kept").await.unwrap();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle
            .create_session_with_metadata("Bad", json!([1, 2, 3]))
            .await,
        Err(SessionError::InvalidMetadata)
    ));
    assert!(matches!(
        handle.delete_session("").await,
        Err(SessionError::InvalidId)
    ));
    assert!(matches!(
        handle.export_session("unknown-session").await,
        Err(TransferError::InvalidSession)
    ));
    assert!(matches!(
        handle.fork_session("unknown-session", ForkPoint::All).await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(
        handle.active_session().await.unwrap().as_ref(),
        Some(&selected)
    );
    assert_eq!(handle.sessions().await.unwrap(), [selected]);
    assert_eq!(handle.history("kept").await.unwrap(), history);
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
}

fn preview_png(width: u32, red: u8) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    RgbaImage::from_pixel(width, 1, Rgba([red, 17, 35, 255]))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[tokio::test]
async fn message_image_preview_uses_exact_stored_slots_across_reopen_scrub_and_replacement() {
    let id = " thread ";
    let first = STANDARD.encode(preview_png(1, 23));
    let second = STANDARD.encode(preview_png(2048, 87));
    let mut row = message("", id, "user", &format!("data:image/png;base64,{first}"), 1);
    row.metadata = json!({"attachments":[
        {"fileName":"same.png", "mimeType":"image/png", "data":first},
        null,
        {"fileName":"same.png", "mimeType":"IMAGE/PNG", "data":second,
         "url":"https://example.invalid/ignored"},
        {"mimeType":"image/png", "data":""},
        {"mimeType":"image/png", "data":first}
    ]});
    let (_directory, paths) = fixture(|db| {
        for session in [id, "thread"] {
            SessionRepo::new(db.clone())
                .create(session, session)
                .unwrap();
        }
        MessageRepo::new(db.clone()).insert(&row).unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let revision = handle.history_revision(id).unwrap();
    let mut events = handle.subscribe();
    let pixels = handle
        .preview_message_image(id, "", 2, revision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pixels.dimensions(), (1024, 1));
    assert_eq!(pixels.get_pixel(0, 0).0, [87, 17, 35, 255]);
    for (session, key, index) in [
        (id, "", 1),
        (id, "", 3),
        (id, "", 4),
        ("thread", "", 0),
        (id, " ", 0),
    ] {
        assert!(handle
            .preview_message_image(session, key, index, revision)
            .await
            .unwrap()
            .is_none());
    }
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let before = handle.history_revision(id).unwrap();
    let original = handle
        .preview_message_image(id, "", 0, before)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.get_pixel(0, 0).0, [23, 17, 35, 255]);
    handle
        .scrub_media(anima_runtime::transfer::ScrubDecision::WithoutBackup)
        .await
        .unwrap();
    assert!(handle
        .preview_message_image(id, "", 0, before)
        .await
        .unwrap()
        .is_none());
    let scrubbed = handle.history_revision(id).unwrap();
    assert_eq!(
        handle
            .preview_message_image(id, "", 0, scrubbed)
            .await
            .unwrap(),
        Some(original)
    );

    let mut session = handle.session(id).await.unwrap().unwrap();
    session.updated_at = i64::MAX;
    row.metadata["attachments"][0]["data"] = json!(STANDARD.encode(preview_png(1, 105)));
    let header = json!({"type":"session", "session":session});
    let replacement = json!({"type":"message", "message":row});
    handle
        .import_session(format!("{header}\n{replacement}\n").into_bytes())
        .await
        .unwrap();
    assert!(handle
        .preview_message_image(id, "", 0, scrubbed)
        .await
        .unwrap()
        .is_none());
    let current = handle.history_revision(id).unwrap();
    let fresh = handle
        .preview_message_image(id, "", 0, current)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fresh.get_pixel(0, 0).0, [105, 17, 35, 255]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn message_image_preview_refuses_invalid_oversized_or_external_sources() {
    let png = STANDARD.encode(preview_png(1, 20));
    let mut oversized = preview_png(1, 23);
    // One byte over the decoded limit still fits the maximum padded base64 length.
    oversized.resize(anima_types::CHAT_ATTACHMENT_MAX_BYTES + 1, 0);
    let cases = [
        ("assistant", json!({"mimeType":"image/png", "data":png})),
        ("huge-metadata", json!({"mimeType":"image/png", "data":png})),
        ("mismatch", json!({"mimeType":"image/gif", "data":png})),
        (
            "malformed",
            json!({"mimeType":"image/png", "data":"not base64"}),
        ),
        (
            "corrupt",
            json!({"mimeType":"image/png", "data":"AQIDBA=="}),
        ),
        (
            "wide",
            json!({"mimeType":"image/png", "data":STANDARD.encode(preview_png(8193, 7))}),
        ),
        (
            "large",
            json!({"mimeType":"image/png", "data":STANDARD.encode(oversized)}),
        ),
        (
            "url",
            json!({"mimeType":"image/png", "url":"https://example.invalid/image.png"}),
        ),
        (
            "path",
            json!({"mimeType":"image/png", "fileName":"/private/photo.png"}),
        ),
        (
            "asset",
            json!({"mimeType":"image/png", "data":"airi-asset://photo.png"}),
        ),
        (
            "uri",
            json!({"mimeType":"image/png", "data":format!("data:image/png;base64,{png}")}),
        ),
    ];
    let (_directory, paths) = fixture(|db| {
        SessionRepo::new(db.clone()).create("s", "test").unwrap();
        for (id, descriptor) in &cases {
            let role = if *id == "assistant" {
                "assistant"
            } else {
                "user"
            };
            let mut row = message(id, "s", role, "", 1);
            row.metadata = json!({"attachments":[descriptor]});
            if *id == "huge-metadata" {
                row.metadata["extension"] = Value::String("x".repeat(1024 * 1024));
            }
            MessageRepo::new(db.clone()).insert(&row).unwrap();
        }
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let revision = handle.history_revision("s").unwrap();
    for (id, _) in cases {
        assert!(
            handle
                .preview_message_image("s", id, 0, revision)
                .await
                .unwrap()
                .is_none(),
            "{id}"
        );
    }
    runtime.shutdown().await.unwrap();
}

fn search_profile(seed: &str) -> (TempDir, Runtime) {
    let (directory, paths) = fixture(|db| {
        db.with_connection(|connection| {
            connection.execute_batch(seed)?;
            Ok(())
        })
        .unwrap();
    });
    (directory, Runtime::open(paths).unwrap())
}

async fn message_hits(runtime: &Runtime, query: &str, limit: usize) -> SessionSearch {
    runtime
        .handle()
        .search_session_messages(
            "Hero",
            query,
            PageSize::new(limit).unwrap(),
            Default::default(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn session_message_search_requires_explicit_ownership_beyond_loaded_pages() {
    let (_directory, runtime) = search_profile(
        r#"insert into sessions (id, created_at, updated_at, metadata) values
             (' old ', 1, 2, '{"characterId":"\u3000Hero\t","universeId":"elsewhere"}'),
             ('old', 1, 3, '{"characterId":"hero"}'),
             ('  ', 1, 3, '{"characterId":"Hero"}'),
             ('missing', 1, 3, '{}'),
             ('blank', 1, 3, '{"characterId":" "}'),
             ('null', 1, 3, '{"characterId":null}'),
             ('array', 1, 3, '{"characterId":["Hero"]}'),
             ('broken', 1, 3, '{"characterId":"Hero"'),
             ('out-of-range', 1, 3, '{"characterId":"Hero","note":1e9999}'),
             ('first-only', 1, 3, '{"characterId":"Hero","characterId":"Other"}'),
             ('last-only', 1, 3, '{"characterId":"Other","characterId":"Hero"}');
           insert into messages (id, session_id, role, content, created_at)
             select 'match-' || id, id, 'user', 'needle', 1 from sessions;
           with recursive newer(n) as (values(1) union all select n+1 from newer where n < 220)
           insert into sessions (id, created_at, updated_at, metadata)
             select 'recent-' || n, 4, 4, '{"characterId":"Hero"}' from newer;
           insert into messages (id, session_id, role, content, created_at)
             select id, ' old ', 'assistant', 'unrelated', 2 from sessions where updated_at = 4;"#,
    );
    let handle = runtime.handle();
    let page = PageSize::new(MAX_PAGE_SIZE).unwrap();
    let recent = handle.sessions_page(page, None).await.unwrap();
    assert!(recent.sessions.iter().all(|row| row.id != " old "));
    let history = handle.history_page(" old ", page, None).await.unwrap();
    assert!(history.messages.iter().all(|row| row.content != "needle"));

    let result = message_hits(&runtime, "needle", 1).await;
    assert!(!result.truncated);
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].session_id, " old ");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_message_search_matches_only_visible_literal_text() {
    let (_directory, runtime) = search_profile(
        r#"insert into sessions (id, title, created_at, updated_at, metadata) values
             ('chat', 'sealed', 1, 6, '{"characterId":"Hero","note":"sealed"}');
           insert into messages (id, session_id, role, content, created_at, metadata) values
             ('user', 'chat', 'user', '<|ACT:private|>', 1, '{}'),
             ('reply', 'chat', 'assistant',
              'İ <|ACT:private|>İZ' || char(65279) || char(10) || '100%_ <|ACTOR:sealed|>夕',
              2, '{"reasoning":"sealed"}'),
             ('wildcard', 'chat', 'user', 'İZ 100xyz', 3, '{}'),
             ('system', 'chat', 'system', 'sealed İZ 100%_', 4, '{}'),
             ('tool', 'chat', 'tool', 'sealed', 5, '{}');"#,
    );
    let result = message_hits(&runtime, "\u{feff} i\u{307}z\t 100%_ ", 1).await;
    let hit = &result.hits[0];
    assert!(!hit.from_user);
    assert_eq!(hit.before, "İ ");
    assert_eq!(hit.matched, "İZ 100%_");
    assert_eq!(hit.after, " 夕");

    let literal = message_hits(&runtime, "private", 1).await;
    let hit = &literal.hits[0];
    assert!(hit.from_user);
    assert_eq!(hit.before, "<|ACT:");
    assert_eq!(hit.after, "|>");
    for query in ["sealed", " \u{feff}\n"] {
        let empty = message_hits(&runtime, query, 1).await;
        assert!(empty.hits.is_empty() && !empty.truncated);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_message_search_orders_newest_hits_and_bounds_snippets() {
    let (_directory, runtime) = search_profile(&format!(
        r#"insert into sessions (id, created_at, updated_at, metadata) values
             (' chat ', 1, 10, '{{"characterId":"Hero"}}'),
             ('chat', 1, 10, '{{"characterId":"Hero"}}'),
             ('older', 1, 9, '{{"characterId":"Hero"}}');
           insert into messages (id, session_id, role, content, created_at) values
             ('z', 'chat', 'user', 'hit first', 5),
             ('a', 'chat', 'assistant', '{}HiT{}hit', 5),
             ('late', 'chat', 'user', 'hit earlier', 4),
             ('new', 'chat', 'user', 'unrelated', 6),
             ('other', ' chat ', 'user', 'HIT', 7),
             ('last', 'older', 'assistant', 'hit', 8);"#,
        "水".repeat(17),
        "雪".repeat(81),
    ));
    let all = message_hits(&runtime, "hit", 3).await;
    assert!(!all.truncated);
    let [first, second, third] = all.hits.as_slice() else {
        panic!("expected one hit per conversation: {all:?}");
    };
    assert_eq!(first.session_id, "chat");
    assert!(!first.from_user);
    assert_eq!(first.before, format!("…{}", "水".repeat(16)));
    assert_eq!(first.matched, "HiT");
    assert_eq!(first.after, format!("{}…", "雪".repeat(80)));
    assert_eq!(second.session_id, " chat ");
    assert!(second.from_user);
    assert_eq!(third.session_id, "older");
    let limited = message_hits(&runtime, "hit", 1).await;
    assert!(limited.truncated);
    assert_eq!(limited.hits.len(), 1);
    assert_eq!(limited.hits[0].session_id, "chat");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_message_search_distinguishes_incomplete_empty_cancelled_and_failed() {
    let (_directory, runtime) = search_profile(
        r#"insert into sessions (id, created_at, updated_at, metadata) values
             ('chat', 1, 2, '{"characterId":"Hero"}');
           insert into messages (id, session_id, role, content, created_at) values
             ('older', 'chat', 'assistant', 'visible', 1),
             ('large', 'chat', 'user', printf('%262139s', '') || 'hidden', 2);"#,
    );
    let partial = message_hits(&runtime, "visible", 1).await;
    assert!(partial.truncated);
    assert_eq!(partial.hits[0].matched, "visible");
    let skipped = message_hits(&runtime, "hidden", 1).await;
    assert!(skipped.hits.is_empty() && skipped.truncated);

    let handle = runtime.handle();
    let size = PageSize::default();
    let token = SessionSearchCancellation::default();
    let worker = token.clone();
    token.cancel();
    assert!(matches!(
        handle
            .search_session_messages("Hero", "visible", size, worker)
            .await,
        Err(SessionError::Cancelled)
    ));
    assert!(matches!(
        handle
            .search_session_messages(" ", "visible", size, Default::default())
            .await,
        Err(SessionError::InvalidScope)
    ));
    assert!(matches!(
        handle
            .search_session_messages("Hero", &"水".repeat(257), size, Default::default())
            .await,
        Err(SessionError::InvalidQuery)
    ));
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        handle
            .search_session_messages("Hero", "visible", size, Default::default())
            .await,
        Err(SessionError::Runtime(anima_runtime::RuntimeError::Closed))
    ));
}

#[tokio::test]
async fn history_pages_cover_long_tied_history_without_gaps_or_reordering() {
    let mut expected = Vec::new();
    let (_directory, paths) = fixture(|database| {
        SessionRepo::new(database.clone())
            .create("history", "Long history")
            .unwrap();
        SessionRepo::new(database.clone())
            .create("other", "Other history")
            .unwrap();
        database.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            for index in 0..2317 {
                // Larger than ten pages and with ties spanning several pages.
                // IDs intentionally run opposite to insertion/rowid order.
                let mut row = message(
                    &format!("message-{:05}", 2317 - index),
                    "history",
                    if index % 2 == 0 { "user" } else { "assistant" },
                    &format!("turn-{index:04}: 日本語 🌌\n{}", "history ".repeat(96)),
                    1_700_000_000_000 + index % 5,
                );
                row.metadata["index"] = json!(index);
                connection.execute(
                    "insert into messages (id, session_id, role, content, created_at, metadata) values (?1, ?2, ?3, ?4, ?5, ?6)",
                    anima_store::params![row.id, row.session_id, row.role, row.content, row.created_at, serde_json::to_string(&row.metadata)?],
                )?;
                expected.push(row);
                if index % 101 == 0 {
                    connection.execute(
                        "insert into messages (id, session_id, role, content, created_at, metadata) values (?1, 'other', 'user', 'never leak', ?2, '{}')",
                        anima_store::params![format!("foreign-{index}"), 1_700_000_000_000 + index % 5],
                    )?;
                }
            }
            transaction.commit()?;
            Ok(())
        }).unwrap();
    });
    expected.sort_by_key(|row| row.created_at);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let size = PageSize::new(97).unwrap();
    let first = handle.history_page("history", size, None).await.unwrap();
    assert_eq!(first.messages, expected[expected.len() - size.get()..]);
    let mut cursor = first.next;
    assert!(cursor.is_some());
    let mut pages = vec![first.messages];
    for _ in 1..expected.len().div_ceil(size.get()) {
        let before = cursor
            .take()
            .expect("history cannot end before all expected rows");
        let page = handle
            .history_page("history", size, Some(before))
            .await
            .unwrap();
        assert!(!page.messages.is_empty());
        assert!(page.messages.len() <= size.get());
        cursor = page.next;
        pages.push(page.messages);
    }
    assert!(
        cursor.is_none(),
        "history must end without repeating its cursor"
    );
    let actual: Vec<StoredMessage> = pages.into_iter().rev().flatten().collect();
    assert_eq!(actual, expected);
    assert_eq!(handle.history("history").await.unwrap(), expected);
    assert!(handle.history("missing").await.unwrap().is_empty());
    let missing = handle.history_page("missing", size, None).await.unwrap();
    assert!(missing.messages.is_empty());
    assert!(missing.next.is_none());
    assert!(handle.history("").await.is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_pages_partition_timestamps_and_survive_interleaved_writes() {
    let mut expected = Vec::new();
    let (_directory, paths) = fixture(|database| {
        database.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            for index in 0..427 {
                let session = StoredSession {
                    id: format!("session-{:04}", 427 - index),
                    title: format!("Session {index}"),
                    created_at: 10,
                    updated_at: 100 + index / 73,
                    metadata: json!({"characterId": "hero", "index": index}),
                };
                connection.execute(
                    "insert into sessions (id, title, created_at, updated_at, metadata) values (?1, ?2, ?3, ?4, ?5)",
                    anima_store::params![session.id, session.title, session.created_at, session.updated_at, serde_json::to_string(&session.metadata)?],
                )?;
                expected.push(session);
            }
            transaction.commit()?;
            Ok(())
        }).unwrap();
    });
    expected.reverse();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(PageSize::new(0).is_none());
    assert!(PageSize::new(MAX_PAGE_SIZE + 1).is_none());
    let bounded = handle
        .sessions_page(PageSize::new(MAX_PAGE_SIZE).unwrap(), None)
        .await
        .unwrap();
    assert_eq!(bounded.sessions, expected[..MAX_PAGE_SIZE]);
    assert!(bounded.next.is_some());

    let size = PageSize::new(50).unwrap();
    let first = handle.sessions_page(size, None).await.unwrap();
    assert_eq!(first.sessions, expected[..50]);
    let first_id = first.sessions[0].id.clone();
    let mut cursor = first.next;
    let mut actual = first.sessions;
    let new = handle
        .create_session("Arrived between pages")
        .await
        .unwrap();
    handle
        .rename_session(&first_id, "Updated between pages")
        .await
        .unwrap();
    for _ in 1..expected.len().div_ceil(size.get()) {
        let after = cursor
            .take()
            .expect("session listing cannot end before all expected rows");
        let page = handle.sessions_page(size, Some(after)).await.unwrap();
        assert!(!page.sessions.is_empty());
        assert!(page.sessions.len() <= size.get());
        cursor = page.next;
        actual.extend(page.sessions);
    }
    assert!(
        cursor.is_none(),
        "session listing must end without repeated cursors"
    );
    assert_eq!(actual, expected);
    assert!(!actual.iter().any(|row| row.id == new.id));
    let refreshed = handle.sessions_page(size, None).await.unwrap();
    assert!(refreshed.sessions.iter().any(|row| row.id == new.id));
    assert_eq!(
        refreshed
            .sessions
            .iter()
            .find(|row| row.id == first_id)
            .unwrap()
            .title,
        "Updated between pages"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cursors_cannot_cross_conversations_profiles_or_runtime_lifetimes() {
    let seed = |database: &Database| {
        for id in ["one", "two"] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
            for index in 0..3 {
                MessageRepo::new(database.clone())
                    .insert(&message(&format!("{id}-{index}"), id, "user", id, 10))
                    .unwrap();
            }
        }
    };
    let (_first_directory, first_paths) = fixture(seed);
    let (_second_directory, second_paths) = fixture(seed);
    let first = Runtime::open(first_paths.clone()).unwrap();
    let second = Runtime::open(second_paths).unwrap();
    let handle = first.handle();
    let size = PageSize::new(1).unwrap();
    let history = handle
        .history_page("one", size, None)
        .await
        .unwrap()
        .next
        .unwrap();
    let sessions = handle
        .sessions_page(size, None)
        .await
        .unwrap()
        .next
        .unwrap();
    assert!(matches!(
        handle
            .history_page("two", size, Some(history.clone()))
            .await,
        Err(SessionError::InvalidCursor)
    ));
    assert!(matches!(
        second
            .handle()
            .history_page("one", size, Some(history.clone()))
            .await,
        Err(SessionError::InvalidCursor)
    ));
    assert!(matches!(
        second
            .handle()
            .sessions_page(size, Some(sessions.clone()))
            .await,
        Err(SessionError::InvalidCursor)
    ));
    assert_eq!(second.handle().history("one").await.unwrap().len(), 3);
    first.shutdown().await.unwrap();
    drop(first);
    let reopened = Runtime::open(first_paths).unwrap();
    assert!(matches!(
        reopened
            .handle()
            .history_page("one", size, Some(history))
            .await,
        Err(SessionError::InvalidCursor)
    ));
    assert!(matches!(
        reopened.handle().sessions_page(size, Some(sessions)).await,
        Err(SessionError::InvalidCursor)
    ));
    reopened.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
}

#[tokio::test]
async fn forks_preserve_exact_message_prefixes_metadata_and_source_identity() {
    let (_directory, paths) = fixture(|database| {
        let sessions = SessionRepo::new(database.clone());
        sessions.create("source", "Snapshot").unwrap();
        sessions.update("source", None, Some(&json!({"characterId": "hero", "universeId": "u-1", "extension": {"keep": [2, 1]}}))).unwrap();
        sessions.create("foreign", "Foreign").unwrap();
        let messages = MessageRepo::new(database.clone());
        for (id, role, text, at) in [
            ("z-first", "user", "first 日本語\nline", 10),
            ("a-second", "assistant", "second", 10),
            ("m-third", "user", "third", 20),
            ("b-fourth", "tool", "fourth", 20),
        ] {
            messages
                .insert(&message(id, "source", role, text, at))
                .unwrap();
        }
        messages
            .insert(&message(
                "foreign-message",
                "foreign",
                "user",
                "not a source anchor",
                10,
            ))
            .unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let source = handle.session("source").await.unwrap().unwrap();
    let original = handle.history("source").await.unwrap();
    let prefix = handle
        .fork_session("source", ForkPoint::Prefix(2))
        .await
        .unwrap();
    let whole = handle.fork_session("source", ForkPoint::All).await.unwrap();
    let empty = handle
        .fork_session("source", ForkPoint::Prefix(0))
        .await
        .unwrap();
    let inclusive = handle
        .fork_session("source", ForkPoint::ThroughMessage("z-first".into()))
        .await
        .unwrap();
    for fork in [&prefix, &whole, &empty, &inclusive] {
        assert_ne!(fork.id, source.id);
        assert_eq!(fork.title, source.title);
        assert_eq!(fork.metadata, source.metadata);
    }
    assert_copied(
        &original[..2],
        &handle.history(&prefix.id).await.unwrap(),
        &prefix.id,
    );
    let whole_history = handle.history(&whole.id).await.unwrap();
    assert_copied(&original, &whole_history, &whole.id);
    assert!(handle.history(&empty.id).await.unwrap().is_empty());
    assert_copied(
        &original[..1],
        &handle.history(&inclusive.id).await.unwrap(),
        &inclusive.id,
    );
    assert_eq!(
        handle.activate_session(Some(&whole.id)).await.unwrap(),
        Some(whole.clone())
    );
    handle
        .rename_session(&prefix.id, "Independent fork")
        .await
        .unwrap();
    assert_eq!(
        handle.session("source").await.unwrap(),
        Some(source.clone())
    );
    assert_eq!(handle.history("source").await.unwrap(), original);
    let before = handle.sessions().await.unwrap();
    assert!(matches!(
        handle.fork_session("missing", ForkPoint::All).await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle
            .fork_session(
                "source",
                ForkPoint::ThroughMessage("foreign-message".into())
            )
            .await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(handle.sessions().await.unwrap(), before);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().session("source").await.unwrap(),
        Some(source)
    );
    assert_eq!(reopened.handle().history("source").await.unwrap(), original);
    assert_eq!(
        reopened.handle().history(&whole.id).await.unwrap(),
        whole_history
    );
    assert_eq!(
        reopened.handle().active_session().await.unwrap(),
        Some(whole)
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn fork_session_copies_message_order_metadata_and_isolates_source() {
    let (_directory, paths) = fixture(|database| {
        let sessions = SessionRepo::new(database.clone());
        sessions.create("src", "Source").unwrap();
        sessions
            .update(
                "src",
                None,
                Some(&json!({
                    "characterId": "hero",
                    "universeId": "u-fork",
                    "pinned": true
                })),
            )
            .unwrap();
        let messages = MessageRepo::new(database.clone());
        // Inserted out of order: the fork must copy the reviewed order
        // (created_at, then rowid), never the insertion order.
        for (id, role, content, at) in [
            ("late", "assistant", "three", 300),
            ("early", "user", "one", 100),
            ("mid", "assistant", "two", 200),
        ] {
            messages
                .insert(&message(id, "src", role, content, at))
                .unwrap();
        }
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let source = handle.session("src").await.unwrap().unwrap();
    let original = handle.history("src").await.unwrap();
    assert_eq!(
        original
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        vec!["one", "two", "three"]
    );

    let fork = handle.fork_session("src", ForkPoint::All).await.unwrap();
    assert_ne!(fork.id, source.id);
    let listed = handle.session(&fork.id).await.unwrap().expect("fork row");
    assert_eq!(listed.title, source.title, "fork inherits the source title");
    assert_eq!(
        listed.metadata, source.metadata,
        "fork copies the scope metadata verbatim"
    );

    let copied = handle.history(&fork.id).await.unwrap();
    assert_eq!(
        copied
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        vec!["one", "two", "three"],
        "copied messages keep the source order"
    );
    assert_copied(&original, &copied, &fork.id);

    // The fork is an independent session: renaming it leaves the source
    // session, its metadata and its messages untouched.
    handle
        .rename_session(&fork.id, "Fork of Source")
        .await
        .unwrap();
    assert_eq!(
        handle.session(&fork.id).await.unwrap().unwrap().title,
        "Fork of Source"
    );
    assert_eq!(handle.session("src").await.unwrap(), Some(source));
    assert_eq!(handle.history("src").await.unwrap(), original);
    assert_eq!(
        handle.session("src").await.unwrap().unwrap().metadata["characterId"],
        json!("hero")
    );

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fork_bounds_copy_the_exact_transcript_and_opaque_session_metadata() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let source = "sess-fork-edge";
    let document = br#"{"type":"session","session":{"id":"sess-fork-edge","title":"Edge Fork","created_at":1700000100000,"updated_at":1700000200000,"metadata":{}}}
{"type":"message","message":{"id":"e1","session_id":"sess-fork-edge","role":"user","content":"one","created_at":1700000201000,"metadata":{}}}
{"type":"message","message":{"id":"e2","session_id":"sess-fork-edge","role":"assistant","content":"two","created_at":1700000202000,"metadata":{}}}
"#;
    handle.import_session(document.to_vec()).await.unwrap();
    let original = handle.history(source).await.unwrap();
    assert_eq!(original.len(), 2);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let opaque =
        r#"{"characterId":"hero","universeId":"old","vendor":[{"uid":18446744073709551617}]}"#;
    db.execute(
        "update sessions set metadata = ?1 where id = ?2",
        [opaque, source],
    )
    .unwrap();
    let metadata = |id: &str| -> String {
        db.query_row("select metadata from sessions where id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    let before = handle.session(source).await.unwrap().unwrap();
    let mut events = handle.subscribe();
    assert_eq!(
        handle.set_session_character(source, "hero").await.unwrap(),
        before
    );
    assert!(matches!(
        handle.set_session_character(source, "other").await,
        Err(SessionError::UnsafeRewrite)
    ));
    assert!(matches!(
        handle.set_session_universe(source, "new").await,
        Err(SessionError::UnsafeRewrite)
    ));
    assert_eq!(changed(&mut events), 0);
    assert_eq!(handle.session(source).await.unwrap(), Some(before));
    assert_eq!(metadata(source), opaque);

    let mut forks = Vec::new();
    for (point, count) in [
        (ForkPoint::Prefix(0), 0),
        (ForkPoint::All, 2),
        (ForkPoint::Prefix(999), 2),
    ] {
        let fork = handle.fork_session(source, point).await.unwrap();
        assert_ne!(fork.id, source);
        assert_eq!(fork.title, "Edge Fork");
        assert_eq!(metadata(&fork.id), opaque);
        assert_copied(
            &original[..count],
            &handle.history(&fork.id).await.unwrap(),
            &fork.id,
        );
        forks.push(fork.id);
    }
    assert_eq!(handle.history(source).await.unwrap(), original);
    assert_eq!(metadata(source), opaque);
    for id in forks {
        assert!(handle.delete_session(&id).await.unwrap());
    }
    assert!(handle.delete_session(source).await.unwrap());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_fork_rolls_back_the_new_session_and_every_copied_message() {
    let (_directory, paths) = fixture(|database| {
        SessionRepo::new(database.clone())
            .create("source", "Keep source")
            .unwrap();
        for (id, role, at) in [("first", "user", 10), ("second", "assistant", 20)] {
            MessageRepo::new(database.clone())
                .insert(&message(id, "source", role, id, at))
                .unwrap();
        }
        database.with_connection(|connection| {
            connection.execute_batch("create trigger reject_fork_second before insert on messages when new.session_id != 'source' and new.role = 'assistant' begin select raise(abort, 'fixture rejects copied reply'); end;")?;
            Ok(())
        }).unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let before = handle.sessions().await.unwrap();
    let history = handle.history("source").await.unwrap();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.fork_session("source", ForkPoint::All).await,
        Err(SessionError::Runtime(anima_runtime::RuntimeError::Store))
    ));
    assert_eq!(handle.sessions().await.unwrap(), before);
    assert_eq!(handle.history("source").await.unwrap(), history);
    assert_eq!(changed(&mut events), 0);
    let retry = handle.create_session("Still usable").await.unwrap();
    assert_eq!(handle.session(&retry.id).await.unwrap(), Some(retry));
    assert_eq!(changed(&mut events), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn activation_heals_missing_choices_without_clobbering_settings_or_valid_selection() {
    let (_directory, paths) = fixture(|database| {
        for (id, count) in [("busy", 3), ("quiet", 1)] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
            for index in 0..count {
                MessageRepo::new(database.clone())
                    .insert(&message(&format!("{id}-{index}"), id, "user", id, index))
                    .unwrap();
            }
        }
        SettingsRepo::new(database.clone())
            .set(
                "settings/chat",
                &json!({"activeSessionId": "orphan", "sendMode": "ctrl-enter", "customFlag": true}),
            )
            .unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(handle.active_session().await.unwrap().is_none());
    assert_eq!(
        handle.activate_session(None).await.unwrap().unwrap().id,
        "busy"
    );
    assert_eq!(
        handle
            .activate_session(Some("quiet"))
            .await
            .unwrap()
            .unwrap()
            .id,
        "quiet"
    );
    assert!(matches!(
        handle.activate_session(Some("missing")).await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(
        handle.activate_session(None).await.unwrap().unwrap().id,
        "quiet"
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let saved: Value = SettingsRepo::new(database.clone())
        .get("settings/chat")
        .unwrap()
        .unwrap();
    assert_eq!(
        saved,
        json!({"activeSessionId": "quiet", "sendMode": "ctrl-enter", "customFlag": true})
    );
    drop(database);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened
            .handle()
            .active_session()
            .await
            .unwrap()
            .unwrap()
            .id,
        "quiet"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn blank_imported_ids_remain_listed_but_never_become_the_active_conversation() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let empty = br#"{"type":"session","session":{"id":"","title":"Id-less session","created_at":1,"updated_at":20,"metadata":{}}}
{"type":"message","message":{"id":"item","session_id":"","role":"user","content":"Not a draft","created_at":2,"metadata":{}}}
"#;
    handle.import_session(empty.to_vec()).await.unwrap();
    let spaces = br#"{"type":"session","session":{"id":"\t\u2003","title":"Spaces","created_at":1,"updated_at":30,"metadata":{}}}"#;
    handle.import_session(spaces.to_vec()).await.unwrap();
    let mut events = handle.subscribe();
    assert!(handle.activate_session(None).await.unwrap().is_none());
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    for id in ["", "\t\u{2003}"] {
        db.execute(
            "insert or replace into settings (key, value, updated_at) values ('settings/chat', ?1, 1)",
            [json!({"activeSessionId":id}).to_string()],
        )
        .unwrap();
        assert!(handle.active_session().await.unwrap().is_none());
        assert!(matches!(
            handle.activate_session(Some(id)).await,
            Err(SessionError::InvalidId)
        ));
        assert!(handle.activate_session(None).await.unwrap().is_none());
    }
    assert_eq!(changed(&mut events), 0);

    let padded = br#"{"type":"session","session":{"id":" A ","title":"Padded","created_at":1,"updated_at":10,"metadata":{}}}"#;
    handle.import_session(padded.to_vec()).await.unwrap();
    let recovered = handle.activate_session(None).await.unwrap().unwrap();
    assert_eq!(recovered.id, " A ");
    assert_eq!(handle.active_session().await.unwrap(), Some(recovered));
    let listed = handle.sessions().await.unwrap();
    for id in ["", "\t\u{2003}", " A "] {
        assert!(listed.iter().any(|session| session.id == id));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn activation_and_recovery_refuse_to_round_the_latest_chat_extensions() {
    let (_directory, paths) = fixture(|database| {
        for id in [" A ", "A"] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
        }
        MessageRepo::new(database.clone())
            .insert(&message("one", "A", "user", "Most populated", 1))
            .unwrap();
        let settings = SettingsRepo::new(database.clone());
        settings
            .set("settings/chat", &json!({"activeSessionId":" A "}))
            .unwrap();
        settings
            .set("settings/general", &json!({"language":"fr"}))
            .unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, " A ");
    let sessions = handle.sessions().await.unwrap();
    let history = handle.history("A").await.unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let raw = |key: &str| -> (String, i64) {
        db.query_row(
            "select value, updated_at from settings where key = ?1",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    let seed = |value: &str| {
        db.execute(
            "update settings set value = ?1, updated_at = 7 where key = 'settings/chat'",
            [value],
        )
        .unwrap();
    };
    let other = raw("settings/general");
    let chat = r#"{"activeSessionId":" A ","sendMode":"ctrl-enter","vendor":[{"uid":18446744073709551617}]}"#;
    seed(chat);
    let mut events = handle.subscribe();
    for choice in [Some(" A "), None] {
        assert_eq!(
            handle.activate_session(choice).await.unwrap().unwrap().id,
            " A "
        );
    }
    assert!(matches!(
        handle.activate_session(Some("A")).await,
        Err(SessionError::UnsafeRewrite)
    ));
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, " A ");
    assert_eq!(raw("settings/chat"), (chat.to_owned(), 7));
    assert_eq!(raw("settings/general"), other);

    let orphan = chat.replace(" A ", "missing");
    seed(&orphan);
    assert!(handle.active_session().await.unwrap().is_none());
    assert!(matches!(
        handle.activate_session(None).await,
        Err(SessionError::UnsafeRewrite)
    ));
    assert_eq!(raw("settings/chat"), (orphan, 7));
    assert_eq!(raw("settings/general"), other);
    assert_eq!(handle.sessions().await.unwrap(), sessions);
    assert_eq!(handle.history("A").await.unwrap(), history);
    assert_eq!(changed(&mut events), 0);

    let control = chat.replace("18446744073709551617", "18446744073709551615");
    for choice in [Some("A"), None] {
        if choice.is_some() {
            seed(&control);
        } else {
            seed(&control.replace(" A ", "missing"));
        }
        assert_eq!(
            handle.activate_session(choice).await.unwrap().unwrap().id,
            "A"
        );
        let saved: Value = serde_json::from_str(&raw("settings/chat").0).unwrap();
        assert_eq!(saved["activeSessionId"], "A");
        assert_eq!(saved["sendMode"], "ctrl-enter");
        assert_eq!(saved["vendor"][0]["uid"], u64::MAX);
        assert_eq!(changed(&mut events), 1);
    }
    assert_eq!(raw("settings/general"), other);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn character_assignment_returns_the_saved_target_and_reports_a_missing_session() {
    let (_directory, paths) = fixture(|database| {
        SessionRepo::new(database.clone())
            .create("sess-1", "First")
            .unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let saved = handle
        .set_session_character("sess-1", "char-9")
        .await
        .unwrap();
    assert_eq!(saved.id, "sess-1");
    assert_eq!(saved.metadata["characterId"], "char-9");
    assert_eq!(changed(&mut events), 1);
    let error = handle
        .set_session_character("sess-2", "char-10")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionError::NotFound));
    assert!(error.to_string().contains("no such session"));
    assert_eq!(changed(&mut events), 0);
    assert_eq!(handle.sessions().await.unwrap(), [saved]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retagging_preserves_unrelated_metadata_and_rejects_unknown_sessions() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut metadata = json!({
        "characterId":"char-orig", "universeId":"univ-orig", "extra":"keep",
        "vendor":{"uid":u64::MAX}
    });
    let session = handle
        .create_session_with_metadata("Retag Session", metadata.clone())
        .await
        .unwrap();
    let updated = handle
        .set_session_universe(&session.id, "univ-new")
        .await
        .unwrap();
    metadata["universeId"] = json!("univ-new");
    assert_eq!(updated.metadata, metadata);
    assert_eq!(handle.sessions().await.unwrap(), [updated]);
    let assigned = handle
        .set_session_character(&session.id, "char-new")
        .await
        .unwrap();
    metadata["characterId"] = json!("char-new");
    assert_eq!(assigned.metadata, metadata);
    assert!(matches!(
        handle.set_session_universe("nope", "univ-x").await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.set_session_character("nope", "char-x").await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(handle.sessions().await.unwrap(), [assigned]);
    assert!(handle.delete_session(&session.id).await.unwrap());
    runtime.shutdown().await.unwrap();
}

fn seed_scopes(database: &Database) {
    let sessions = SessionRepo::new(database.clone());
    sessions.create("moving", "Scoped").unwrap();
    sessions.update("moving", None, Some(&json!({"universeId": "u-old", "characterId": "hero", "pinned": true, "tags": ["a", "b"]}))).unwrap();
    sessions.create("unscoped", "No previous universe").unwrap();
    database
        .with_connection(|connection| {
            connection.execute(
                "update sessions set created_at = 1, updated_at = 1 where id = 'moving'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    MessageRepo::new(database.clone())
        .insert(&message(
            "original-message",
            "moving",
            "user",
            "Keep body and metadata",
            1,
        ))
        .unwrap();
    let journal = anima_store::JournalRepo::new(database.clone());
    let summaries = anima_store::SummaryRepo::new(database.clone());
    let chips = anima_store::EchoChipRepo::new(database.clone());
    for (suffix, universe) in [
        ("old", Some("u-old")),
        ("other", Some("u-other")),
        ("global", None),
    ] {
        journal
            .append_scoped(
                "note",
                &format!("{suffix} entry"),
                None,
                &anima_store::JournalScope {
                    character_id: Some("hero".into()),
                    universe_id: universe.map(str::to_owned),
                },
            )
            .unwrap();
        summaries
            .insert(&anima_store::StoredSummary {
                id: format!("sum-{suffix}"),
                day: "2026-12-01".into(),
                content: format!("{suffix} summary"),
                source_session_ids: vec!["moving".into()],
                token_estimate: 1,
                created_at: 1,
                character_id: Some("hero".into()),
                universe_id: universe.map(str::to_owned),
            })
            .unwrap();
        chips
            .insert_chip(&anima_store::StoredEchoChip {
                id: format!("chip-{suffix}"),
                character_id: "hero".into(),
                universe_id: universe.map(str::to_owned),
                chip_json: format!("{{\"source\":\"{suffix}\"}}"),
                created_at: 1,
            })
            .unwrap();
    }
}

fn assert_artifact_scopes(database: &Database, old_scope: &str) {
    let journal = anima_store::JournalRepo::new(database.clone())
        .list_recent(10)
        .unwrap();
    for (text, expected) in [
        ("old entry", Some(old_scope)),
        ("other entry", Some("u-other")),
        ("global entry", None),
    ] {
        let entry = journal.iter().find(|entry| entry.content == text).unwrap();
        assert_eq!(entry.universe_id.as_deref(), expected);
        assert_eq!(entry.created_at, entry.updated_at);
    }
    let summaries = anima_store::SummaryRepo::new(database.clone())
        .list_by_day("2026-12-01")
        .unwrap();
    let chips = anima_store::EchoChipRepo::new(database.clone())
        .list_by_character("hero")
        .unwrap();
    for (suffix, expected) in [
        ("old", Some(old_scope)),
        ("other", Some("u-other")),
        ("global", None),
    ] {
        assert_eq!(
            summaries
                .iter()
                .find(|row| row.id == format!("sum-{suffix}"))
                .unwrap()
                .universe_id
                .as_deref(),
            expected
        );
        assert_eq!(
            chips
                .iter()
                .find(|row| row.id == format!("chip-{suffix}"))
                .unwrap()
                .universe_id
                .as_deref(),
            expected
        );
    }
}

#[tokio::test]
async fn scope_changes_preserve_metadata_history_and_unrelated_artifact_scopes() {
    let (_directory, paths) = fixture(seed_scopes);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let history = handle.history("moving").await.unwrap();
    let assigned = handle
        .set_session_character("moving", "  char-9  ")
        .await
        .unwrap();
    assert_eq!(assigned.id, "moving");
    assert_eq!(
        assigned.metadata,
        json!({"universeId": "u-old", "characterId": "char-9", "pinned": true, "tags": ["a", "b"]})
    );
    let updated = handle
        .set_session_universe("moving", "  u-new  ")
        .await
        .unwrap();
    assert_eq!(updated.id, "moving");
    assert_eq!(updated.created_at, 1);
    assert!(updated.updated_at > 1);
    assert_eq!(
        updated.metadata,
        json!({"universeId": "u-new", "characterId": "char-9", "pinned": true, "tags": ["a", "b"]})
    );
    assert_eq!(handle.history("moving").await.unwrap(), history);
    handle
        .set_session_universe("unscoped", "u-fresh")
        .await
        .unwrap();
    handle
        .set_session_universe("moving", "u-new")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    assert_artifact_scopes(&database, "u-new");
    assert_eq!(
        MessageRepo::new(database.clone()).list("moving").unwrap(),
        history
    );
    assert_eq!(
        SessionRepo::new(database).get("moving").unwrap(),
        Some(updated)
    );
}

#[tokio::test]
async fn invalid_scope_and_corrupt_metadata_are_rejected_without_data_loss() {
    let (_directory, paths) = fixture(|database| {
        for (id, metadata) in [("valid", json!({"keep": "me"})), ("array", json!([]))] {
            let sessions = SessionRepo::new(database.clone());
            sessions.create(id, id).unwrap();
            sessions.update(id, None, Some(&metadata)).unwrap();
        }
        SessionRepo::new(database.clone())
            .create("corrupt", "Untouched")
            .unwrap();
        database
            .with_connection(|connection| {
                connection.execute(
                    "update sessions set metadata = '{not JSON' where id = 'corrupt'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let before = handle.session("valid").await.unwrap().unwrap();
    let mut events = handle.subscribe();
    for invalid in ["", "   ", &"x".repeat(129)] {
        assert!(matches!(
            handle.set_session_universe("valid", invalid).await,
            Err(SessionError::InvalidScope)
        ));
        assert!(matches!(
            handle.set_session_character("valid", invalid).await,
            Err(SessionError::InvalidScope)
        ));
    }
    assert!(matches!(
        handle.set_session_character("missing", "char-10").await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.set_session_universe("missing", "u").await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.set_session_universe("array", "u").await,
        Err(SessionError::InvalidMetadata)
    ));
    assert!(matches!(
        handle.set_session_character("array", "c").await,
        Err(SessionError::InvalidMetadata)
    ));
    assert!(handle.set_session_universe("corrupt", "u").await.is_err());
    assert!(handle
        .rename_session("corrupt", "Must not erase metadata")
        .await
        .is_err());
    assert_eq!(handle.session("valid").await.unwrap(), Some(before));
    assert_eq!(
        handle.session("array").await.unwrap().unwrap().metadata,
        json!([])
    );
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let raw: (String, String) = database
        .with_connection(|connection| {
            Ok(connection.query_row(
                "select title, metadata from sessions where id = 'corrupt'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(raw, ("Untouched".into(), "{not JSON".into()));
}

#[tokio::test]
async fn failed_universe_retag_rolls_back_session_and_all_artifact_changes() {
    let (_directory, paths) = fixture(|database| {
        seed_scopes(database);
        database.with_connection(|connection| {
            connection.execute_batch("create trigger reject_summary_retag before update of universe_id on summaries when old.id = 'sum-old' begin select raise(abort, 'fixture rejects retag'); end;")?;
            Ok(())
        }).unwrap();
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let before = handle.session("moving").await.unwrap();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.set_session_universe("moving", "u-new").await,
        Err(SessionError::Runtime(anima_runtime::RuntimeError::Store))
    ));
    assert_eq!(handle.session("moving").await.unwrap(), before);
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    assert_artifact_scopes(&database, "u-old");
}

#[tokio::test]
async fn message_deletion_scopes_exact_ids_invalidates_pages_and_survives_reopen() {
    let id = " thread ";
    let keep = message("item", id, "user", "same", i64::MAX - 1);
    let target = message(" item ", id, "user", "same", keep.created_at);
    let foreign = message("foreign", "thread", "user", "same", 10);
    let (_directory, paths) = fixture(|database| {
        for session in [id, "thread", "unrelated"] {
            SessionRepo::new(database.clone())
                .create(session, session)
                .unwrap();
        }
        for row in [&keep, &target, &foreign] {
            MessageRepo::new(database.clone()).insert(row).unwrap();
        }
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let revision = handle.history_revision(id).unwrap();
    let size = PageSize::new(1).unwrap();
    let page = handle.history_page(id, size, None).await.unwrap();
    let before = handle.export_session(id).await.unwrap();
    // Another session can change between review and confirmation.
    handle.delete_session("unrelated").await.unwrap();
    let mut events = handle.subscribe();
    for missing in ["absent", foreign.id.as_str()] {
        assert_eq!(
            handle.delete_message(id, missing, revision).await.unwrap(),
            None
        );
    }
    assert_eq!(handle.history_revision(id).unwrap(), revision);
    assert_eq!(handle.export_session(id).await.unwrap(), before);
    assert_eq!(changed(&mut events), 0);

    let saved = handle
        .delete_message(id, &target.id, revision)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(saved, revision);
    assert_eq!(handle.history_revision(id).unwrap(), saved);
    assert_eq!(changed(&mut events), 1);
    assert!(matches!(
        handle
            .history_page(id, size, Some(page.next.unwrap()))
            .await,
        Err(SessionError::InvalidCursor)
    ));
    let older = handle.import_session(before).await.unwrap();
    assert_eq!(older.status, anima_core::sessions::ImportStatus::Older);
    assert_eq!(older.revision, i64::MAX);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().history(id).await.unwrap(), [keep]);
    assert_eq!(
        reopened.handle().history("thread").await.unwrap(),
        [foreign]
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn message_deletion_rejects_review_of_replaced_history_even_with_the_same_ids() {
    let (_directory, paths) = fixture(|_| {});
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let document = |at: i64, content: &str| {
        let header = json!({"type":"session", "session":{
            "id":"s", "title":"Reviewed", "created_at":1, "updated_at":at, "metadata":{}
        }});
        let row = json!({"type":"message", "message":message("", "s", "user", content, 2)});
        format!("{header}\n{row}\n").into_bytes()
    };
    handle
        .import_session(document(3, "original"))
        .await
        .unwrap();
    let reviewed = handle.history_revision("s").unwrap();
    handle
        .import_session(document(4, "replacement"))
        .await
        .unwrap();
    let current = handle.history_revision("s").unwrap();
    let mut events = handle.subscribe();
    assert_eq!(
        handle.delete_message("s", "", reviewed).await.unwrap(),
        None
    );
    assert_eq!(handle.history_revision("s").unwrap(), current);
    assert_eq!(
        handle.history("s").await.unwrap(),
        [message("", "s", "user", "replacement", 2)]
    );
    assert_eq!(changed(&mut events), 0);
    // Even an empty imported message ID is a real key, not a missing choice.
    assert!(handle
        .delete_message("s", "", current)
        .await
        .unwrap()
        .is_some());
    assert!(handle.history("s").await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn message_deletion_rolls_back_when_the_session_revision_cannot_advance() {
    let (_directory, paths) = fixture(|database| {
        for (id, at) in [("rejected", 10), ("exhausted", i64::MAX)] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
            MessageRepo::new(database.clone())
                .insert(&message(id, id, "assistant", "keep", at))
                .unwrap();
        }
        database
            .with_connection(|connection| {
                connection.execute_batch(
                    "create trigger reject_touch before update of updated_at on sessions
                     when old.id = 'rejected' begin select raise(abort, 'fixture rejects touch'); end;",
                )?;
                Ok(())
            })
            .unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for id in ["rejected", "exhausted"] {
        let before = handle.export_session(id).await.unwrap();
        let revision = handle.history_revision(id).unwrap();
        assert!(matches!(
            handle.delete_message(id, id, revision).await,
            Err(SessionError::Runtime(anima_runtime::RuntimeError::Store))
        ));
        assert_eq!(handle.export_session(id).await.unwrap(), before);
        assert_eq!(handle.history_revision(id).unwrap(), revision);
    }
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deletion_cascades_only_the_requested_session_and_is_idempotent() {
    let (_directory, paths) = fixture(|database| {
        for id in ["drop-session", "keep-session"] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
        }
        for row in [
            message("drop-1", "drop-session", "user", "hello", 10),
            message("drop-2", "drop-session", "assistant", "hi", 10),
            message("keep-1", "keep-session", "user", "unrelated", 10),
        ] {
            MessageRepo::new(database.clone()).insert(&row).unwrap();
        }
    });
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let kept = handle.session("keep-session").await.unwrap().unwrap();
    let kept_history = handle.history("keep-session").await.unwrap();
    let dropped_history = handle.history("drop-session").await.unwrap();
    assert_eq!(
        dropped_history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["hello", "hi"]
    );
    let renamed = handle
        .rename_session("drop-session", "Renamed")
        .await
        .unwrap();
    assert_eq!(renamed.title, "Renamed");
    assert_eq!(handle.session("drop-session").await.unwrap(), Some(renamed));
    handle.activate_session(Some("drop-session")).await.unwrap();
    let mut events = handle.subscribe();
    assert!(handle.delete_session("drop-session").await.unwrap());
    assert!(handle.session("drop-session").await.unwrap().is_none());
    assert!(handle.history("drop-session").await.unwrap().is_empty());
    assert!(handle.active_session().await.unwrap().is_none());
    assert_eq!(handle.sessions().await.unwrap(), vec![kept.clone()]);
    assert_eq!(handle.history("keep-session").await.unwrap(), kept_history);
    assert_eq!(changed(&mut events), 1);
    assert!(!handle.delete_session("drop-session").await.unwrap());
    assert!(matches!(
        handle.delete_session("").await,
        Err(SessionError::InvalidId)
    ));
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().sessions().await.unwrap(), vec![kept]);
    assert!(reopened
        .handle()
        .history("drop-session")
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        reopened.handle().history("keep-session").await.unwrap(),
        kept_history
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_delete_keeps_both_sessions_and_messages_without_success_invalidation() {
    let (_directory, paths) = fixture(|database| {
        for id in ["protected", "survivor"] {
            SessionRepo::new(database.clone()).create(id, id).unwrap();
            MessageRepo::new(database.clone())
                .insert(&message(&format!("{id}-message"), id, "user", id, 1))
                .unwrap();
        }
        database.with_connection(|connection| {
            connection.execute_batch("create trigger reject_session_delete before delete on sessions when old.id = 'protected' begin select raise(abort, 'fixture rejects delete'); end;")?;
            Ok(())
        }).unwrap();
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let before = handle.sessions().await.unwrap();
    let protected = handle.history("protected").await.unwrap();
    let survivor = handle.history("survivor").await.unwrap();
    let mut events = handle.subscribe();
    assert!(handle.delete_session("protected").await.is_err());
    assert_eq!(handle.sessions().await.unwrap(), before);
    assert_eq!(handle.history("protected").await.unwrap(), protected);
    assert_eq!(handle.history("survivor").await.unwrap(), survivor);
    assert_eq!(changed(&mut events), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn automatic_titles_prefer_user_content_and_bound_unicode_without_changing_scope() {
    let (_directory, paths) = fixture(|database| {
        for (id, title) in [
            ("user", "Old title"),
            ("assistant", "Old reply title"),
            ("empty", "Keep custom title"),
        ] {
            SessionRepo::new(database.clone())
                .create(id, title)
                .unwrap();
        }
        SessionRepo::new(database.clone())
            .update(
                "user",
                None,
                Some(&json!({"universeId": "u1", "characterId": "hero"})),
            )
            .unwrap();
        for row in [
            message(
                "early-assistant",
                "user",
                "assistant",
                "do not prefer this",
                1,
            ),
            message(
                "first-user",
                "user",
                "user",
                &format!("  {}  ", "日本語🌌".repeat(12)),
                2,
            ),
            message(
                "assistant-only",
                "assistant",
                "assistant",
                "  hello world  ",
                1,
            ),
        ] {
            MessageRepo::new(database.clone()).insert(&row).unwrap();
        }
    });
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let history = handle.history("user").await.unwrap();
    let title = handle.auto_title_session("user").await.unwrap();
    assert_eq!(title.id, "user");
    assert_eq!(title.title, "日本語🌌".repeat(10));
    assert_eq!(
        title.metadata,
        json!({"universeId": "u1", "characterId": "hero"})
    );
    assert_eq!(handle.history("user").await.unwrap(), history);
    let assistant = handle.auto_title_session("assistant").await.unwrap();
    assert_eq!(assistant.id, "assistant");
    assert_eq!(assistant.title, "hello world");
    assert_eq!(handle.session("assistant").await.unwrap(), Some(assistant));
    assert_eq!(
        handle.auto_title_session("empty").await.unwrap().title,
        "Keep custom title"
    );
    assert!(matches!(
        handle.auto_title_session("missing").await,
        Err(SessionError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}
