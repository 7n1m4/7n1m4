// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::io::{self, Cursor, Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use anima_app::data::{
    Data, DocumentError, DocumentKind, ExportSource, ImportOperation, apply_import, prepare_import,
    read_document, save_export,
};
use anima_app::{Screen, State};
use anima_core::vault;
use anima_runtime::transfer::{
    ArchiveDomain, ArchiveSelection, ImportDecision, JSONL_MAX_BYTES, VAULT_MAX_BYTES,
};
use anima_runtime::{ProfilePaths, Runtime};
use rune::{FileHandle, FileHandleProvider, Key, KeyEvent};
use serde_json::json;

fn profile() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    (root, runtime)
}

fn snapshot(revision: i64, content: &str) -> Vec<u8> {
    session_snapshot("session-1", "Tea at dusk", "message-1", revision, content)
}

fn session_snapshot(id: &str, title: &str, key: &str, revision: i64, content: &str) -> Vec<u8> {
    let session = anima_store::StoredSession {
        id: id.into(),
        title: title.into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({}),
    };
    let message = anima_store::StoredMessage {
        id: key.into(),
        session_id: id.into(),
        role: "user".into(),
        content: content.into(),
        created_at: 2,
        metadata: json!({"extra":[true,null]}),
    };
    format!(
        "{{\"type\":\"session\",\"session\":{}}}\n{{\"type\":\"message\",\"message\":{}}}\n",
        serde_json::to_string(&session).unwrap(),
        serde_json::to_string(&message).unwrap(),
    )
    .into_bytes()
}

struct Document {
    bytes: Vec<u8>,
    advertised: Option<u64>,
    opens: Arc<AtomicUsize>,
    reads: Arc<AtomicUsize>,
    fail_after_prefix: bool,
    cancel: Option<ImportOperation>,
}

impl FileHandleProvider for Document {
    fn size(&self) -> Option<u64> {
        self.advertised
    }
    fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(DocumentReader {
            bytes: Cursor::new(self.bytes.clone()),
            reads: self.reads.clone(),
            fail_after_prefix: self.fail_after_prefix,
            read_once: false,
            cancel: self.cancel.clone(),
        }))
    }
}

struct DocumentReader {
    bytes: Cursor<Vec<u8>>,
    reads: Arc<AtomicUsize>,
    fail_after_prefix: bool,
    read_once: bool,
    cancel: Option<ImportOperation>,
}

impl Read for DocumentReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.fail_after_prefix && self.read_once {
            return Err(io::Error::other("private document-provider diagnostic"));
        }
        self.read_once = true;
        let count = self.bytes.read(out)?;
        self.reads.fetch_add(count, Ordering::SeqCst);
        if let Some(operation) = self.cancel.take() {
            operation.cancel();
        }
        Ok(count)
    }
}

fn document(
    bytes: Vec<u8>,
    advertised: Option<u64>,
) -> (FileHandle, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let opens = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    (
        FileHandle::from_provider(
            "backup.jsonl",
            Document {
                bytes,
                advertised,
                opens: opens.clone(),
                reads: reads.clone(),
                fail_after_prefix: false,
                cancel: None,
            },
        ),
        opens,
        reads,
    )
}

// Inspect the generated stored ZIP in place; never extract member paths.
fn stored_archive_members(bytes: &[u8]) -> std::collections::BTreeMap<&str, &[u8]> {
    vault::inspect_archive(bytes).unwrap();
    let mut members = std::collections::BTreeMap::new();
    let mut offset = 0;
    while bytes.get(offset..offset + 4) == Some(b"PK\x03\x04".as_slice()) {
        let word = |at| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
        assert_eq!(word(offset + 8), 0, "exported members must be stored");
        let length =
            u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
        let name_length = usize::from(word(offset + 26));
        let extra_length = usize::from(word(offset + 28));
        let name_start = offset + 30;
        let name = std::str::from_utf8(&bytes[name_start..name_start + name_length]).unwrap();
        let start = name_start + name_length + extra_length;
        let end = start + length;
        assert!(members.insert(name, &bytes[start..end]).is_none());
        offset = end;
    }
    assert_eq!(
        bytes.get(offset..offset + 4),
        Some(b"PK\x01\x02".as_slice())
    );
    members
}

fn exported_chat_archive() -> (tempfile::TempDir, rune::Runtime<State>, Vec<u8>, Vec<u8>) {
    let (root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut expected = session_snapshot(
        "archive-chat",
        "Archive conversation",
        "archive-user",
        17,
        "雪\nA question",
    );
    let answer = anima_store::StoredMessage {
        id: "archive-assistant".into(),
        session_id: "archive-chat".into(),
        role: "assistant".into(),
        content: "An exact answer ☕".into(),
        created_at: 3,
        metadata: json!({"reply":true}),
    };
    expected.extend_from_slice(
        format!(
            "{{\"type\":\"message\",\"message\":{}}}\n",
            serde_json::to_string(&answer).unwrap()
        )
        .as_bytes(),
    );
    executor
        .block_on(h.import_session(expected.clone()))
        .unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(
            "insert into providers (id,kind,config,enabled,updated_at,instance_id,label,is_primary)
             values ('archive-private-account','open-ai-compatible','{\"api_key\":\"archive-private-key\"}',1,1,'','Archive private account',0);",
        )?;
        Ok(())
    }).unwrap();
    drop(db);
    let mut ui = export_page(runtime);
    ui.click("data-domain-characters");
    ui.click("data-domain-memory");
    press_export(&mut ui, "data-export-vault");
    wait_for(&mut ui, "data-cancel-read");
    assert_eq!(
        ui.file_dialog().unwrap().1.file_name.as_deref(),
        Some("airi-vault-archive.zip")
    );
    let destination =
        FileHandle::from_bytes("airi-vault-archive.zip", b"previous document".to_vec());
    ui.resolve_file_dialog_handle(Some(destination.clone()))
        .unwrap();
    let receipt = wait_for(&mut ui, "The document was saved.");
    assert!(!receipt.contains("data-error") && !receipt.contains("data-busy"));
    let bytes = destination.read_bytes().unwrap();
    (root, ui, bytes, expected)
}

#[test]
fn vault_export_action_saves_selected_zip_contents_without_credentials() {
    let (_root, _ui, bytes, _) = exported_chat_archive();
    let members = stored_archive_members(&bytes);
    assert!(members.contains_key("manifest.json"));
    assert!(members.keys().all(|name| matches!(
        *name,
        "manifest.json" | "chats/sessions.json" | "chats/messages.json" | "settings/settings.json"
    )));
    let manifest: serde_json::Value = serde_json::from_slice(members["manifest.json"]).unwrap();
    assert_eq!(manifest["format"], "airi-vault");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["includes_secrets"], false);
    let sessions: Vec<anima_store::StoredSession> =
        serde_json::from_slice(members["chats/sessions.json"]).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        (
            &*sessions[0].id,
            &*sessions[0].title,
            sessions[0].updated_at
        ),
        ("archive-chat", "Archive conversation", 17)
    );
    let messages: Vec<anima_store::StoredMessage> =
        serde_json::from_slice(members["chats/messages.json"]).unwrap();
    let actual: Vec<_> = messages
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                m.session_id.as_str(),
                m.role.as_str(),
                m.content.as_str(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [
            ("archive-user", "archive-chat", "user", "雪\nA question"),
            (
                "archive-assistant",
                "archive-chat",
                "assistant",
                "An exact answer ☕"
            ),
        ]
    );
    for secret in [
        "archive-private-account",
        "archive-private-key",
        "Archive private account",
    ] {
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
    }
}

#[test]
fn vault_import_action_reviews_then_restores_exact_session_and_messages_once() {
    let (_source_root, _source_ui, archive, expected) = exported_chat_archive();
    let (destination_root, runtime) = profile();
    let database = ProfilePaths::preview(destination_root.path())
        .unwrap()
        .data
        .join("airi.sqlite");
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut ui = export_page(runtime);
    let mut canonical = expected.clone();
    for confirm in [false, true, true] {
        ui.click("data-import-vault");
        wait_for(&mut ui, "data-cancel-read");
        ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("archive.zip", archive.clone())))
            .unwrap();
        let review = wait_for(&mut ui, "data-confirm-import");
        assert!(review.contains("1 sessions · 2 messages"));
        assert!(!review.contains("An exact answer") && !review.contains("Archive conversation"));
        let before = executor.block_on(h.sessions()).unwrap();
        if !confirm {
            assert!(before.is_empty());
            ui.click("data-cancel-import");
            wait_for(&mut ui, "Cancelled; nothing was changed.");
            assert!(executor.block_on(h.sessions()).unwrap().is_empty());
            assert!(ui.state.data.review().is_none());
            continue;
        }
        ui.click("data-confirm-import");
        let receipt = wait_for(
            &mut ui,
            if before.is_empty() {
                "1 sessions inserted, 0 kept; 2 messages inserted, 0 kept"
            } else {
                "0 sessions inserted, 1 kept; 0 messages inserted, 2 kept"
            },
        );
        assert!(!receipt.contains("data-error") && !receipt.contains("data-confirm-import"));
        let replay = !before.is_empty();
        let sessions = executor.block_on(h.sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "archive-chat");
        assert_eq!(
            sessions[0].title,
            if replay {
                "Locally kept"
            } else {
                "Archive conversation"
            }
        );
        let history = executor.block_on(h.history("archive-chat")).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|m| (m.id.as_str(), m.role.as_str(), m.content.as_str()))
                .collect::<Vec<_>>(),
            [
                ("archive-user", "user", "雪\nA question"),
                (
                    "archive-assistant",
                    "assistant",
                    if replay {
                        "Locally edited answer"
                    } else {
                        "An exact answer ☕"
                    }
                ),
            ]
        );
        assert_eq!(
            executor.block_on(h.export_session("archive-chat")).unwrap(),
            canonical
        );
        if !replay {
            let db = anima_store::Database::open(&database).unwrap();
            db.with_connection(|conn| {
                conn.execute_batch(
                    "update sessions set title = 'Locally kept' where id = 'archive-chat';
                     update messages set content = 'Locally edited answer' where id = 'archive-assistant';",
                )?;
                Ok(())
            }).unwrap();
            canonical = executor.block_on(h.export_session("archive-chat")).unwrap();
        }
    }
}

#[test]
fn held_import_cannot_confirm_a_replacement_document() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut ui = export_page(runtime);
    let first = session_snapshot("review-a", "Review A", "turn-a", 7, "first document");
    let second = session_snapshot("review-b", "Review B", "turn-b", 7, "other document");
    ui.click("data-import-session");
    wait_for(&mut ui, "data-cancel-read");
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("backup.jsonl", first)))
        .unwrap();
    wait_for(&mut ui, "data-confirm-import");
    let (x, y) = ui.find("data-confirm-import").unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(1. / 60.);
    assert!(
        ui.pressing(),
        "the original import decision must really be held"
    );
    for key in ["data-cancel-import", "data-import-session"] {
        ui.update(|_, tx| tx.focus(key.to_owned(), true));
        ui.frame(1. / 60.);
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(1. / 60.);
    }
    wait_for(&mut ui, "data-cancel-read");
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("backup.jsonl", second.clone())))
        .unwrap();
    wait_for(&mut ui, "data-confirm-import");
    assert_eq!(
        ui.find("data-confirm-import"),
        Some((x, y)),
        "same-visible reviews must occupy the original action position"
    );
    // Retiring the old action path may safely disarm its press. In either case,
    // releasing at the old position must not authorize the replacement review.
    let held_after_replacement = ui.pressing();
    assert!(ui.state.data.review().is_some());
    assert!(executor.block_on(h.sessions()).unwrap().is_empty());
    ui.pointer_up(x, y);
    ui.frame(1. / 60.);
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.state.data.review().is_none()
        && ui.state.data.feedback().is_none()
        && ui.state.data.error().is_none()
        && Instant::now() < deadline
    {
        ui.frame(1. / 60.);
        std::thread::yield_now();
    }
    let review = ui.state.data.review();
    let feedback = ui.state.data.feedback().map(str::to_owned);
    let error = ui.state.data.error().map(str::to_owned);
    let session_ids: Vec<_> = executor
        .block_on(h.sessions())
        .unwrap()
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert!(
        review.is_some() && session_ids.is_empty(),
        "old consent changed replacement: held={held_after_replacement}, review={review:?}, feedback={feedback:?}, error={error:?}, session_ids={session_ids:?}"
    );
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("Imported session")
    );
    ui.click("data-confirm-import");
    wait_for(&mut ui, "Imported session (revision 7)");
    let sessions = executor.block_on(h.sessions()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "review-b");
    assert_eq!(
        executor.block_on(h.export_session("review-b")).unwrap(),
        second
    );
    assert!(ui.state.data.review().is_none());
}

#[test]
fn data_page_shows_local_session_and_memory_totals_without_provider_details() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(
            "insert into sessions (id,title,created_at,updated_at) values
             ('a','Morning tea',1,3),('b','Afternoon walk',1,2),('c','Evening plans',1,1);
             with recursive n(i) as (values (1) union all select i+1 from n where i<15)
             insert into messages (id,session_id,role,content,created_at)
             select 'm'||i,'a','user','private message',i from n;
             insert into summaries (id,day,content,created_at) values
             ('one','2026-12-01','first',1),('two','2026-12-02','second',2);
             with recursive n(i) as (values (1) union all select i+1 from n where i<7)
             insert into journal_entries (id,kind,content,created_at,updated_at)
             select 'j'||i,'note','private journal',i,i from n;
             insert into providers (id,kind,config,enabled,updated_at,instance_id,label,is_primary)
             values ('private-provider','open-ai-compatible','{\"api_key\":\"private-marker\"}',1,1,'','Private account',1);",
        )?;
        Ok(())
    }).unwrap();
    drop(db);
    let runtime = Runtime::open(paths).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let h = runtime.handle();
    executor
        .block_on(h.create_card("Rose", r#"{"name":"Rose"}"#.into()))
        .unwrap();
    let size = (960., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let tree = loop {
        ui.frame(1. / 60.);
        let tree = ui.accessibility_json().to_string();
        if tree.contains("Vault available") && tree.contains("Morning tea") {
            break tree;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local totals and session did not become available"
        );
        std::thread::yield_now();
    };
    for expected in [
        "Chat sessions: 3",
        "Messages: 15",
        "Summaries: 2",
        "Journal entries: 7",
        "Exports never include provider credentials",
    ] {
        assert!(
            tree.contains(expected),
            "missing data-page information: {expected}"
        );
    }
    for private in [
        "private-provider",
        "private-marker",
        "Private account",
        "private journal",
        "private message",
    ] {
        assert!(
            !tree.contains(private),
            "storage totals must not include private row content"
        );
    }
    assert!(!tree.contains("data-domain-providers"));
    for domain in ["characters", "chats", "memory"] {
        assert!(tree.contains(&format!("data-domain-{domain}")));
    }
    press_export(&mut ui, "data-export-vault");
    wait_for(&mut ui, "data-cancel-read");
    assert_eq!(
        ui.file_dialog().unwrap().1.file_name.as_deref(),
        Some("airi-vault-archive.zip")
    );
    let destination = FileHandle::from_bytes("vault.zip", Vec::new());
    ui.resolve_file_dialog_handle(Some(destination.clone()))
        .unwrap();
    let saved = wait_for(&mut ui, "The document was saved.");
    assert!(!saved.contains("data-error"));
    let bytes = destination.read_bytes().unwrap();
    for private in ["private-provider", "private-marker", "Private account"] {
        assert!(
            !bytes
                .windows(private.len())
                .any(|chunk| chunk == private.as_bytes())
        );
    }
    let inspection = executor.block_on(h.inspect_vault(bytes)).unwrap();
    let report = inspection.report();
    assert!(!report.includes_secrets);
    assert_eq!((report.session_count, report.message_count), (3, 15));
    assert!(
        report
            .domains
            .iter()
            .any(|row| row["id"] == "characters" && row["entries"] == 1)
    );
    assert!(
        report
            .domains
            .iter()
            .any(|row| row["id"] == "memory/journal_entries.json" && row["entries"] == 7)
    );
    assert!(!report.domains.iter().any(|row| row["id"] == "providers"));
}

fn wait_for(ui: &mut rune::Runtime<State>, marker: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(1. / 60.);
        let tree = ui.accessibility_json().to_string();
        if tree.contains(marker) {
            return tree;
        }
        assert!(Instant::now() < deadline, "Data did not show {marker}");
        std::thread::yield_now();
    }
}

fn revisit(ui: &mut rune::Runtime<State>) {
    ui.update(|s, _| s.navigate(Screen::About));
    ui.frame(1. / 60.);
    assert_eq!(ui.state.screen, Screen::About);
    ui.update(|s, _| s.navigate(Screen::Data));
    ui.frame(1. / 60.);
    assert_eq!(ui.state.screen, Screen::Data);
}

#[test]
fn leaving_data_discards_late_picker_and_review_but_keeps_confirmed_import() {
    let (_root, runtime) = profile();
    let handle = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let size = (960., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    wait_for(&mut ui, "data-import-session");

    // The callback still belongs to this window even after returning to Data.
    ui.click("data-import-session");
    wait_for(&mut ui, "data-cancel-read");
    revisit(&mut ui);
    let (late, opens, _) = document(snapshot(9, "stale picker"), None);
    ui.resolve_file_dialog_handle(Some(late)).unwrap();
    wait_for(&mut ui, "data-import-session");
    assert_eq!(opens.load(Ordering::SeqCst), 0);
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("data-confirm-import")
    );

    let confirmed = snapshot(3, "confirmed import");
    for (bytes, confirm) in [
        (snapshot(8, "abandoned review"), false),
        (confirmed.clone(), true),
    ] {
        ui.click("data-import-session");
        ui.frame(1. / 60.);
        ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("backup.jsonl", bytes)))
            .unwrap();
        wait_for(&mut ui, "data-confirm-import");
        assert!(executor.block_on(handle.sessions()).unwrap().is_empty());
        if confirm {
            ui.click("data-confirm-import");
        }
        revisit(&mut ui);
        wait_for(&mut ui, "data-import-session");
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("data-confirm-import")
        );
    }
    wait_for(&mut ui, "Imported session");
    assert_eq!(
        executor
            .block_on(handle.export_session("session-1"))
            .unwrap(),
        confirmed
    );
}

fn export_page(runtime: Runtime) -> rune::Runtime<State> {
    let size = (960., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    wait_for(&mut ui, "data-import-session");
    ui
}

fn press_export(ui: &mut rune::Runtime<State>, key: &str) {
    ui.update(|_, tx| {
        tx.scroll_into_view(key.to_owned());
        tx.focus(key.to_owned(), true);
    });
    ui.frame(1. / 60.);
    ui.key(KeyEvent::from(Key::Enter));
}

fn choose_export(ui: &mut rune::Runtime<State>, id: &str, suggested: &str) {
    let key = format!("data-export-session-{id}");
    let tree = wait_for(ui, &key);
    assert!(tree.contains(&format!("Session ID: {id}")));
    press_export(ui, &key);
    let busy = wait_for(ui, "data-cancel-read");
    assert!(!busy.contains(&key));
    assert!(!busy.contains("data-status"));
    assert!(!busy.contains("data-error"));
    assert!(ui.file_dialog_handles());
    let options = ui.file_dialog().unwrap().1;
    assert_eq!(options.file_name.as_deref(), Some(suggested));
    assert!(!options.add_to_recent);
}

#[test]
fn export_writes_the_chosen_turn_not_the_active_same_title_session() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let chosen = session_snapshot("s1", "To export", "turn", 7, "Exportable turn");
    executor.block_on(h.import_session(chosen.clone())).unwrap();
    let other = session_snapshot("vault", "To export", "other", 8, "Not the chosen turn");
    executor.block_on(h.import_session(other.clone())).unwrap();
    executor
        .block_on(h.activate_session(Some("vault")))
        .unwrap();
    let mut ui = export_page(runtime);
    let destination = tempfile::tempdir().unwrap();
    let file = destination.path().join("anima-session-s1.jsonl");
    choose_export(&mut ui, "s1", "anima-session-s1.jsonl");
    assert!(!file.exists());
    ui.resolve_file_dialog_handle(Some(FileHandle::from_path(&file)))
        .unwrap();
    let tree = wait_for(&mut ui, "Exported session s1 to anima-session-s1.jsonl.");
    assert_eq!(std::fs::read(&file).unwrap(), chosen);
    assert!(!tree.contains("data-busy"));
    assert!(tree.contains("data-export-session-vault"));
    assert!(tree.contains("data-export-vault"));
    assert!(!tree.contains(destination.path().to_str().unwrap()));
    assert_eq!(
        executor.block_on(h.active_session()).unwrap().unwrap().id,
        "vault"
    );
    assert_eq!(executor.block_on(h.export_session("vault")).unwrap(), other);
}

#[test]
fn valid_header_only_session_saves_once_with_the_suggested_name() {
    let (_root, runtime) = profile();
    let header = anima_store::StoredSession {
        id: "s1".into(),
        title: "First session".into(),
        created_at: 1,
        updated_at: 3,
        metadata: json!({}),
    };
    let bytes = format!(
        "{{\"type\":\"session\",\"session\":{}}}\n",
        serde_json::to_string(&header).unwrap()
    )
    .into_bytes();
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor
        .block_on(runtime.handle().import_session(bytes.clone()))
        .unwrap();
    let mut ui = export_page(runtime);
    let name = "anima-session-s1.jsonl";
    choose_export(&mut ui, "s1", name);
    let target = gated_save(name);
    target.release.send(true).unwrap();
    ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
    let tree = wait_for(&mut ui, "Exported session s1 to anima-session-s1.jsonl.");
    assert!(tree.contains("First session"));
    assert!(!tree.contains("data-busy"));
    assert_eq!(target.opens.try_iter().count(), 1);
    assert_eq!(target.output.read_bytes().unwrap(), bytes);
}

#[test]
fn only_the_suggested_filename_changes_for_unsafe_session_ids() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let rows = [
        (
            "a/b c:d*e",
            "Slashy session",
            "anima-session-a-b-c-d-e.jsonl",
        ),
        ("s.1_2-3", "Dotted session", "anima-session-s.1_2-3.jsonl"),
        ("///", "Slashes session", "anima-session--.jsonl"),
        ("vault", "Not an archive", "anima-session-vault.jsonl"),
    ];
    for (id, title, _) in rows {
        executor
            .block_on(h.import_session(session_snapshot(id, title, id, 7, title)))
            .unwrap();
    }
    let mut ui = export_page(runtime);
    for (id, title, suggested) in rows {
        choose_export(&mut ui, id, suggested);
        let destination = FileHandle::from_bytes("saved.jsonl", vec![]);
        ui.resolve_file_dialog_handle(Some(destination.clone()))
            .unwrap();
        let tree = wait_for(&mut ui, &format!("Exported session {id} to saved.jsonl."));
        assert!(!tree.contains("data-busy"));
        assert_eq!(
            destination.read_bytes().unwrap(),
            session_snapshot(id, title, id, 7, title)
        );
    }
}

#[test]
fn blank_session_id_cannot_export_the_active_conversation() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor
        .block_on(h.import_session(session_snapshot(
            "",
            "Id-less session",
            "empty",
            6,
            "bad id",
        )))
        .unwrap();
    let active = snapshot(7, "Do not export by default");
    executor.block_on(h.import_session(active.clone())).unwrap();
    executor
        .block_on(h.activate_session(Some("session-1")))
        .unwrap();
    let mut ui = export_page(runtime);
    press_export(&mut ui, "data-export-session-");
    let tree = wait_for(&mut ui, "Choose an existing session to export.");
    assert!(ui.file_dialog().is_none());
    assert!(tree.contains("Id-less session"));
    assert!(!tree.contains("data-status"));
    assert!(!tree.contains("data-busy"));
    assert_eq!(
        executor.block_on(h.export_session("session-1")).unwrap(),
        active
    );
}

fn first_session() -> (tempfile::TempDir, rune::Runtime<State>, Vec<u8>) {
    let (root, runtime) = profile();
    let bytes = session_snapshot("s1", "First session", "m1", 7, "private turn");
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(runtime.handle().import_session(bytes.clone()))
        .unwrap();
    (root, export_page(runtime), bytes)
}

#[test]
fn cancelled_import_pickers_name_the_document_without_review_or_changes() {
    let (_root, mut ui, original) = first_session();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (button, kind) in [
        ("data-import-session", "Session"),
        ("data-import-vault", "Archive"),
    ] {
        ui.click(button);
        wait_for(&mut ui, "data-cancel-read");
        ui.resolve_file_dialog_handle(None).unwrap();
        let tree = wait_for(
            &mut ui,
            &format!("{kind} import cancelled. No file was selected."),
        );
        assert!(tree.contains("First session"));
        assert!(!tree.contains("data-error") && !tree.contains("data-import-review"));
        assert!(!tree.contains("data-busy") && !tree.contains("Imported "));
        assert_eq!(executor.block_on(h.export_session("s1")).unwrap(), original);
    }

    // A host reply after explicit cancellation no longer owns the receipt.
    ui.click("data-import-session");
    wait_for(&mut ui, "data-cancel-read");
    ui.click("data-cancel-read");
    wait_for(&mut ui, "Cancelled; nothing was changed.");
    ui.resolve_file_dialog_handle(None).unwrap();
    ui.frame(1. / 60.);
    assert_eq!(
        ui.state.data.feedback(),
        Some("Cancelled; nothing was changed.")
    );
}

#[test]
fn retry_after_cancelled_export_reads_fresh_revision() {
    let (_root, mut ui, _) = first_session();
    let h = ui.state.runtime_handle().unwrap();
    let suggestion = "anima-session-s1.jsonl";
    choose_export(&mut ui, "s1", suggestion);
    ui.resolve_file_dialog_handle(None).unwrap();
    let cancelled = wait_for(&mut ui, "Export cancelled: session s1 was not saved.");
    assert!(!cancelled.contains("Exported session"));

    choose_export(&mut ui, "s1", suggestion);
    let revised = session_snapshot("s1", "First session", "m1", 8, "revised while choosing");
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(h.import_session(revised.clone()))
        .unwrap();
    let target = gated_save("saved.jsonl");
    target.release.send(true).unwrap();
    ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
    let tree = wait_for(&mut ui, "Exported session s1 to saved.jsonl.");
    assert!(!tree.contains("data-error") && !tree.contains("Export cancelled"));
    assert_eq!(target.opens.try_iter().count(), 1);
    assert_eq!(target.output.read_bytes().unwrap(), revised);
}

#[test]
fn vault_export_cancellation_and_failed_retries_do_not_report_a_backup() {
    let (_root, mut ui, _) = first_session();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    press_export(&mut ui, "data-export-vault");
    wait_for(&mut ui, "data-cancel-read");
    ui.resolve_file_dialog_handle(None).unwrap();
    let tree = wait_for(&mut ui, "Archive export cancelled. No backup was saved.");
    assert!(!tree.contains("Exported ") && !tree.contains("data-error"));

    // Collection must fail before a provider can truncate an existing destination.
    executor
        .block_on(h.import_session(snapshot(7, &"x".repeat(VAULT_MAX_BYTES))))
        .unwrap();
    press_export(&mut ui, "data-export-vault");
    wait_for(&mut ui, "data-cancel-read");
    let target = gated_save("vault.zip");
    target.release.send(true).unwrap();
    ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
    let tree = wait_for(&mut ui, "780288 byte transfer limit");
    assert!(tree.contains("data-error"));
    assert!(!tree.contains("Exported ") && !tree.contains("data-status"));
    assert!(target.opens.try_recv().is_err());
    assert_eq!(target.output.read_bytes().unwrap(), b"original");

    // A small enough replacement can reach a writer which then refuses the save.
    executor
        .block_on(h.import_session(snapshot(8, "private archive content")))
        .unwrap();
    press_export(&mut ui, "data-export-vault");
    wait_for(&mut ui, "data-cancel-read");
    let target = gated_save("vault.zip");
    target.release.send(false).unwrap();
    ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
    let tree = wait_for(&mut ui, "The document may be incomplete");
    assert!(tree.contains("data-error"));
    assert!(!tree.contains("Exported ") && !tree.contains("data-status"));
    assert!(!tree.contains("private archive content") && !tree.contains("private provider detail"));
    assert_eq!(target.opens.try_iter().count(), 1);
    assert_eq!(target.output.read_bytes().unwrap(), b"original");
}

#[test]
fn picker_cancellation_and_late_answers_cannot_save_or_replace_new_feedback() {
    let (_root, mut ui, bytes) = first_session();
    let suggestion = "anima-session-s1.jsonl";
    let cancelled = "Export cancelled: session s1 was not saved.";
    choose_export(&mut ui, "s1", suggestion);
    ui.resolve_file_dialog_handle(None).unwrap();
    let tree = wait_for(&mut ui, cancelled);
    assert!(tree.contains("First session"));
    assert!(!tree.contains("Exported session"));
    assert!(!tree.contains("data-busy"));

    choose_export(&mut ui, "s1", suggestion);
    let late = FileHandle::from_bytes("abandoned.jsonl", b"untouched".to_vec());
    ui.resolve_file_dialog_handle(Some(late.clone())).unwrap();
    revisit(&mut ui);
    assert_eq!(ui.state.data.feedback(), Some(cancelled));

    // A still-open host picker refuses a second request. Its eventual callback
    // may neither start a write nor clear the newer refusal.
    choose_export(&mut ui, "s1", suggestion);
    revisit(&mut ui);
    press_export(&mut ui, "data-export-session-s1");
    let refused = "The save picker could not open. Nothing was exported.";
    wait_for(&mut ui, refused);
    ui.resolve_file_dialog_handle(Some(late.clone())).unwrap();
    assert!(wait_for(&mut ui, refused).contains("First session"));
    assert_eq!(ui.state.data.error(), Some(refused));

    choose_export(&mut ui, "s1", suggestion);
    let saved = FileHandle::from_bytes("content://private/dir?token=secret", vec![]);
    ui.resolve_file_dialog_handle(Some(saved.clone())).unwrap();
    let tree = wait_for(&mut ui, "Exported session s1.");
    assert!(!tree.contains("secret"));
    assert!(!tree.contains("data-error"));
    assert_eq!(saved.read_bytes().unwrap(), bytes);
    assert_eq!(late.read_bytes().unwrap(), b"untouched");
}

struct GatedDestination {
    destination: FileHandle,
    opened: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<bool>>,
}

impl FileHandleProvider for GatedDestination {
    fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        self.opened.send(()).map_err(io::Error::other)?;
        if !self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "disk full: private provider detail",
            ));
        }
        self.destination.writer()
    }
}

struct SaveProbe {
    handle: FileHandle,
    output: FileHandle,
    opens: mpsc::Receiver<()>,
    release: mpsc::Sender<bool>,
}

fn gated_save(name: &str) -> SaveProbe {
    let output = FileHandle::from_bytes(name, b"original".to_vec());
    let (opened, opens) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let handle = FileHandle::from_provider(
        name,
        GatedDestination {
            destination: output.clone(),
            opened,
            release: Mutex::new(gate),
        },
    );
    SaveProbe {
        handle,
        output,
        opens,
        release,
    }
}

#[test]
fn pending_export_recovers_from_full_disk_and_reports_only_a_completed_retry() {
    let (_root, mut ui, bytes) = first_session();
    for success in [false, true] {
        let target = gated_save("saved.jsonl");
        choose_export(&mut ui, "s1", "anima-session-s1.jsonl");
        ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
        let tree = wait_for(&mut ui, "Finishing your confirmed transfer");
        target.opens.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(tree.contains("data-busy"));
        assert!(!tree.contains("First session"));
        assert!(!tree.contains("data-status"));
        assert_eq!(target.output.read_bytes().unwrap(), b"original");
        target.release.send(success).unwrap();
        let tree = wait_for(&mut ui, "First session");
        assert!(target.opens.try_recv().is_err());
        assert!(!tree.contains("data-busy"));
        assert!(!tree.contains("private provider detail"));
        if success {
            assert!(tree.contains("Exported session s1 to saved.jsonl."));
            assert!(!tree.contains("data-error"));
            assert_eq!(target.output.read_bytes().unwrap(), bytes);
        } else {
            assert!(tree.contains("Could not save the export"));
            assert!(!tree.contains("Exported session"));
            assert_eq!(target.output.read_bytes().unwrap(), b"original");
        }
    }
}

#[test]
fn confirmed_export_drains_once_across_navigation_and_quit() {
    let (_root, mut ui, bytes) = first_session();
    let target = gated_save("saved.jsonl");
    choose_export(&mut ui, "s1", "anima-session-s1.jsonl");
    ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
    ui.frame(1. / 60.);
    target.opens.recv_timeout(Duration::from_secs(5)).unwrap();
    ui.update(|s, _| s.navigate(Screen::About));
    ui.request_quit(rune::QuitReason::User);
    ui.frame(1. / 60.);
    assert!(ui.state.runtime_handle().is_some());
    assert_eq!(target.output.read_bytes().unwrap(), b"original");
    target.release.send(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.state.runtime_handle().is_some() {
        ui.frame(1. / 60.);
        assert!(
            Instant::now() < deadline,
            "quit did not drain the chosen export"
        );
        std::thread::yield_now();
    }
    assert_eq!(target.output.read_bytes().unwrap(), bytes);
    assert!(target.opens.try_recv().is_err());
}

#[test]
fn unusable_session_rows_never_open_a_writer_and_a_repaired_retry_saves_once() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    // The typed exporter always emits a header or fails. Exercise empty,
    // whitespace-only and malformed stored JSON before it can return a prefix.
    for (metadata, invalid_text) in [("", false), ("  \n\t ", false), ("{", false), ("{}", true)] {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
        db.with_connection(|conn| {
            conn.execute_batch("insert into sessions(id,title,created_at,updated_at) values('s1','First session',1,3)")?;
            conn.execute(
                "insert into messages(id,session_id,role,content,created_at,metadata)
                 values('m1','s1','user',case when ?1 then cast(x'ff' as text) else 'private turn' end,2,?2)",
                anima_store::params![invalid_text, metadata],
            )?;
            Ok(())
        }).unwrap();
        drop(db);
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        let mut ui = export_page(runtime);
        let target = gated_save("saved.jsonl");
        choose_export(&mut ui, "s1", "anima-session-s1.jsonl");
        ui.resolve_file_dialog_handle(Some(target.handle.clone()))
            .unwrap();
        let tree = wait_for(
            &mut ui,
            "Could not read the selected session. Nothing was saved.",
        );
        assert!(tree.contains("First session"));
        assert!(!tree.contains("data-busy"));
        assert!(!tree.contains("data-status"));
        assert!(!tree.contains("private turn"));
        assert!(target.opens.try_recv().is_err());
        assert_eq!(target.output.read_bytes().unwrap(), b"original");

        let bytes = session_snapshot("s1", "First session", "m1", 4, "restored turn");
        executor
            .block_on(handle.import_session(bytes.clone()))
            .unwrap();
        choose_export(&mut ui, "s1", "anima-session-s1.jsonl");
        target.release.send(true).unwrap();
        ui.resolve_file_dialog_handle(Some(target.handle)).unwrap();
        let tree = wait_for(&mut ui, "Exported session s1 to saved.jsonl.");
        assert!(!tree.contains("data-error"));
        assert_eq!(target.opens.try_iter().count(), 1);
        assert_eq!(target.output.read_bytes().unwrap(), bytes);
    }
}

fn choose_scrub(ui: &mut rune::Runtime<anima_app::State>, choice: &str) -> rune::ElementInfo {
    ui.frame(0.);
    ui.update(|_, tx| tx.scroll_into_view("data-scrub-history"));
    ui.frame(0.);
    ui.settle_all();
    ui.click("data-scrub-history");
    ui.frame(1. / 60.);
    let warning = ui.accessibility_json().to_string();
    assert!(warning.contains("Chat cannot display these links"));
    assert!(warning.contains("not the image files"));
    assert!(warning.contains("does not overwrite existing messages"));
    assert!(!warning.contains("Backup: "));
    ui.click(choice);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        ui.frame(1. / 60.);
        if let Some(receipt) = ui.elements().into_iter().find(|element| {
            !element.exiting && matches!(element.key.as_deref(), Some("data-status" | "data-error"))
        }) {
            return receipt;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing scrub receipt"
        );
        std::thread::yield_now();
    }
}

#[test]
fn confirmed_scrub_displays_the_recoverable_zip_only_for_the_backup_decision() {
    // An unbroken directory name still has to fit a narrow receipt.
    let root = tempfile::Builder::new()
        .prefix(&"x".repeat(80))
        .tempdir()
        .unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle();
    let original = snapshot(7, &format!("data:image/png;base64,{}", "A".repeat(128)));
    executor
        .block_on(handle.import_session(original.clone()))
        .unwrap();
    let size = (420., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    let receipt = choose_scrub(&mut ui, "data-scrub-backup");
    assert_eq!(receipt.key.as_deref(), Some("data-status"));
    let directory = paths.data.join("scrub-backups");
    let mut files = std::fs::read_dir(&directory).unwrap();
    let archive = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    let text = receipt.text.as_deref().unwrap();
    assert!(text.ends_with(&format!(" Backup: {}", archive.display())));
    assert!(!text.contains("base64"));
    let [width, height] = receipt.text_size.unwrap();
    assert!(
        !receipt.text_cut && width <= receipt.visible[2] + 1. && height <= receipt.visible[3] + 1.
    );
    assert!(
        executor.block_on(handle.history("session-1")).unwrap()[0]
            .content
            .starts_with("![image](airi-asset://")
    );

    // Restore into an empty profile: an import intentionally keeps existing messages.
    let (_restore_root, restore) = profile();
    let destination = restore.handle();
    let inspection = executor
        .block_on(destination.inspect_vault_file(archive))
        .unwrap();
    assert!(!inspection.report().includes_secrets);
    executor
        .block_on(destination.apply_vault(inspection, ImportDecision::Confirm))
        .unwrap()
        .unwrap();
    assert_eq!(
        executor
            .block_on(destination.export_session("session-1"))
            .unwrap(),
        original
    );
    executor.block_on(restore.shutdown()).unwrap();

    // A second decision must neither reuse the previous receipt nor silently cancel.
    let fresh = snapshot(8, &format!("new data:image/png;base64,{}", "B".repeat(128)));
    executor.block_on(handle.import_session(fresh)).unwrap();
    let without = choose_scrub(&mut ui, "data-scrub-no-backup");
    assert_eq!(without.key.as_deref(), Some("data-status"));
    assert!(!without.text.as_deref().unwrap().contains("Backup: "));
    assert!(
        executor.block_on(handle.history("session-1")).unwrap()[0]
            .content
            .starts_with("new ![image](airi-asset://")
    );
    assert_eq!(std::fs::read_dir(directory).unwrap().count(), 1);
}

#[test]
fn cancelling_after_the_scrub_warning_preserves_inline_images() {
    let (root, runtime) = profile();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle();
    let original = snapshot(7, &format!("data:image/png;base64,{}", "A".repeat(128)));
    executor
        .block_on(handle.import_session(original.clone()))
        .unwrap();
    let size = (960., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    let receipt = choose_scrub(&mut ui, "data-cancel-scrub");
    let text = receipt.text.as_deref().unwrap();
    assert!(text.contains("Cancelled; nothing was changed"));
    assert!(!text.contains("Backup: "));
    assert_eq!(
        executor
            .block_on(handle.export_session("session-1"))
            .unwrap(),
        original
    );
    assert!(!root.path().join("data/scrubbed").exists());
    assert!(!root.path().join("data/scrub-backups").exists());
}

#[test]
fn failed_scrub_shows_saved_backup_location_without_claiming_success() {
    let root = tempfile::Builder::new()
        .prefix("line\u{2028}break")
        .tempdir()
        .unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch("create trigger reject_scrub before insert on scrub_runs begin select raise(abort, 'private SQL diagnostic'); end;")?;
        Ok(())
    }).unwrap();
    drop(db);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = snapshot(7, &format!("data:image/png;base64,{}", "A".repeat(128)));
    executor
        .block_on(handle.import_session(original.clone()))
        .unwrap();
    let size = (960., 1200.);
    let mut ui = anima_app::test_app_with_runtime("data", size, runtime)
        .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
    let directory = paths.data.join("scrub-backups");
    std::fs::write(&directory, b"not a directory").unwrap();
    let failed = choose_scrub(&mut ui, "data-scrub-backup");
    assert_eq!(failed.key.as_deref(), Some("data-error"));
    let error = failed.text.as_deref().unwrap();
    assert!(error.contains("Could not scrub session media"));
    assert!(!error.contains("saved") && !error.contains("Backup: "));
    assert_eq!(
        executor
            .block_on(handle.export_session("session-1"))
            .unwrap(),
        original
    );

    // The retry can save the ZIP but the trigger rejects the later rewrite.
    std::fs::remove_file(&directory).unwrap();
    let failed = choose_scrub(&mut ui, "data-scrub-backup");
    assert_eq!(failed.key.as_deref(), Some("data-error"));
    let error = failed.text.as_deref().unwrap();
    let archive = std::fs::read_dir(directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let location = archive.to_string_lossy().replace('\u{2028}', "\\u{2028}");
    assert!(error.contains("Could not scrub session media"));
    assert!(error.contains("pre-scrub backup was saved"));
    assert!(error.ends_with(&format!(" Backup: {location}")));
    let tree = ui.accessibility_json().to_string();
    assert!(!tree.contains("private SQL diagnostic"));
    assert!(!tree.contains("Scrubbed "));
    assert_eq!(
        executor
            .block_on(handle.export_session("session-1"))
            .unwrap(),
        original
    );
}

#[tokio::test]
async fn native_documents_keep_exact_utf8_and_accept_unknown_length_without_a_path() {
    let input = snapshot(7, "雪\ncafé \"quoted\" \\ end");
    for advertised in [Some(input.len() as u64), None] {
        let (file, _, _) = document(input.clone(), advertised);
        assert!(file.path().is_none());
        let operation = Data::default().begin_import().unwrap();
        assert_eq!(
            read_document(file, DocumentKind::Session, &operation)
                .await
                .unwrap(),
            input
        );
    }
}

#[test]
fn unknown_length_vault_picker_reviews_valid_bytes_and_stops_at_limit_plus_one() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut ui = export_page(runtime);
    let pick = |ui: &mut rune::Runtime<State>, bytes| {
        let reads = Arc::new(AtomicUsize::new(0));
        let file = FileHandle::from_provider(
            "private-source.zip",
            Document {
                bytes,
                advertised: None,
                opens: Arc::default(),
                reads: reads.clone(),
                fail_after_prefix: false,
                cancel: None,
            },
        );
        assert!(file.path().is_none() && file.size().is_none());
        ui.click("data-import-vault");
        wait_for(ui, "data-cancel-read");
        ui.resolve_file_dialog_handle(Some(file)).unwrap();
        reads
    };
    let archive = vault::zip_stored(&[
        ("manifest.json", br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["chats","characters"]}"#),
        ("chats/sessions.json", br#"[{"id":"incoming","title":"private-title","created_at":1,"updated_at":7,"metadata":{}}]"#),
        ("chats/messages.json", br#"[{"id":"m1","session_id":"incoming","role":"user","content":"private-turn","created_at":2,"metadata":{}}]"#),
        ("characters/manifest.json", br#"["private-name"]"#),
    ])
    .unwrap();
    let length = archive.len();
    let reads = pick(&mut ui, archive);
    let review = wait_for(&mut ui, "data-confirm-import");
    assert_eq!(reads.load(Ordering::SeqCst), length);
    assert!(review.contains("1 sessions · 1 messages") && review.contains("Companions listed: 1"));
    assert!(!review.contains("private-") && !review.contains("data-error"));
    assert!(executor.block_on(h.sessions()).unwrap().is_empty());
    ui.click("data-cancel-import");
    wait_for(&mut ui, "data-import-vault");

    // Leave a real tail: reading to EOF and then checking the size must fail this assertion.
    let mut oversized = b"private-content".to_vec();
    oversized.resize(VAULT_MAX_BYTES + 32_768, b'x');
    let reads = pick(&mut ui, oversized);
    let error = wait_for(&mut ui, "data-error");
    assert_eq!(reads.load(Ordering::SeqCst), VAULT_MAX_BYTES + 1);
    assert!(error.contains("780288 byte import limit") && error.contains("nothing was imported"));
    assert!(!error.contains("private-") && !error.contains("data-status"));
    assert!(!error.contains("data-confirm-import") && ui.state.data.review().is_none());
    assert!(executor.block_on(h.sessions()).unwrap().is_empty());
}

#[tokio::test]
async fn advertised_limits_reject_before_open_and_actual_reads_stop_at_limit_plus_one() {
    for (kind, name, limit) in [
        (DocumentKind::Session, "backup.jsonl", JSONL_MAX_BYTES),
        (DocumentKind::Vault, "vault.zip", VAULT_MAX_BYTES),
    ] {
        let operation = Data::default().begin_import().unwrap();
        let opens = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(AtomicUsize::new(0));
        let oversized = FileHandle::from_provider(
            name,
            Document {
                bytes: Vec::new(),
                advertised: Some(limit as u64 + 1),
                opens: opens.clone(),
                reads: reads.clone(),
                fail_after_prefix: false,
                cancel: None,
            },
        );
        assert!(matches!(
            read_document(oversized, kind, &operation).await,
            Err(DocumentError::TooLarge { .. })
        ));
        assert_eq!(opens.load(Ordering::SeqCst), 0);
        let growing = FileHandle::from_provider(
            name,
            Document {
                bytes: vec![b'x'; limit + 40_000],
                advertised: Some(10),
                opens,
                reads: reads.clone(),
                fail_after_prefix: false,
                cancel: None,
            },
        );
        assert!(matches!(
            read_document(growing, kind, &operation).await,
            Err(DocumentError::TooLarge { .. })
        ));
        assert_eq!(reads.load(Ordering::SeqCst), limit + 1);
        let exact = FileHandle::from_bytes(name, vec![b'x'; limit]);
        assert_eq!(
            read_document(exact, kind, &operation).await.unwrap().len(),
            limit
        );
    }
}

#[test]
fn empty_unsupported_partial_and_failed_reads_offer_no_import() {
    let (_root, runtime) = profile();
    let h = runtime.handle();
    let mut ui = export_page(runtime);
    let empty = "empty; nothing was imported";
    let too_large = "780288 byte import limit";
    let other_format = vault::zip_stored(&[(
        "manifest.json",
        br#"{"format":"anima-vault-zip","version":1,"includes_secrets":false,"domains":[],"note":"private-manifest"}"#,
    )])
    .unwrap();
    for (name, bytes, advertised, fail_after_prefix, expected, expected_opens) in [
        ("backup.jsonl", Vec::new(), Some(0), false, empty, 0),
        (
            "backup.jsonl",
            snapshot(7, "hello"),
            Some(0),
            false,
            empty,
            0,
        ),
        (
            "backup.txt",
            snapshot(7, "hello"),
            None,
            false,
            "Choose a JSONL",
            0,
        ),
        (
            "backup.jsonl",
            snapshot(7, "hello"),
            Some(100_000),
            false,
            "only partly read",
            1,
        ),
        (
            "backup.jsonl",
            snapshot(7, "hello"),
            None,
            true,
            "Could not read",
            1,
        ),
        (
            "backup.jsonl",
            vec![0xff, 0xfe, 0x41],
            None,
            false,
            "not valid UTF-8",
            1,
        ),
        ("vault.zip", b"abc".to_vec(), Some(0), false, empty, 0),
        (
            "vault.zip",
            b"abc".to_vec(),
            Some(780289),
            false,
            too_large,
            0,
        ),
        ("vault.zip", Vec::new(), Some(5), false, empty, 1),
        (
            "vault.zip",
            vec![0; VAULT_MAX_BYTES + 1],
            Some(10),
            false,
            too_large,
            1,
        ),
        (
            "vault.zip",
            other_format,
            None,
            false,
            "is not an airi-vault archive",
            1,
        ),
        (
            "vault.zip",
            b"not a real vault archive at all".to_vec(),
            None,
            false,
            "Invalid vault archive",
            1,
        ),
    ] {
        let opens = Arc::new(AtomicUsize::new(0));
        let file = FileHandle::from_provider(
            name,
            Document {
                bytes,
                advertised,
                opens: opens.clone(),
                reads: Arc::default(),
                fail_after_prefix,
                cancel: None,
            },
        );
        ui.click(if name == "vault.zip" {
            "data-import-vault"
        } else {
            "data-import-session"
        });
        wait_for(&mut ui, "data-cancel-read");
        ui.resolve_file_dialog_handle(Some(file)).unwrap();
        let tree = wait_for(&mut ui, "data-error");
        assert!(tree.contains(expected), "missing {expected} for {name}");
        assert_eq!(opens.load(Ordering::SeqCst), expected_opens);
        assert!(!tree.contains("private document-provider diagnostic") && !tree.contains("hello"));
        assert!(!tree.contains("anima-vault-zip") && !tree.contains("private-manifest"));
        assert!(!tree.contains("not a real vault archive at all"));
        assert!(ui.state.data.review().is_none());
        assert!(!tree.contains("data-status") && !tree.contains("data-confirm-import"));
        assert!(ui.state.data.confirm_import().is_none());
    }
    assert!(
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(h.sessions())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn cancellation_discards_partial_reads_and_late_inspections_cannot_replace_new_review() {
    let (_root, runtime) = profile();
    let mut data = Data::default();
    let cancelled = data.begin_import().unwrap();
    let file = FileHandle::from_provider(
        "backup.jsonl",
        Document {
            bytes: snapshot(7, "cancelled"),
            advertised: None,
            opens: Arc::default(),
            reads: Arc::default(),
            fail_after_prefix: false,
            cancel: Some(cancelled.clone()),
        },
    );
    assert!(matches!(
        read_document(file, DocumentKind::Session, &cancelled).await,
        Err(DocumentError::Cancelled)
    ));
    data.cancel();
    let next = data.begin_import().unwrap();
    let pending = prepare_import(
        &runtime.handle(),
        FileHandle::from_bytes("backup.jsonl", snapshot(8, "next")),
        DocumentKind::Session,
        &next,
    )
    .await;
    assert!(data.finish_import(&next, pending));
    assert!(!data.finish_import(&cancelled, Err(DocumentError::Read)));
    assert!(data.review().is_some());
    assert!(data.error().is_none());
    data.cancel();
    assert!(data.confirm_import().is_none());
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_review_is_read_only_hides_names_and_confirms_the_original_bytes_once() {
    let (_root, runtime) = profile();
    let session = json!({"id":"archive-session","title":"Original","created_at":1,"updated_at":7,"metadata":{}});
    let manifest = serde_json::to_vec(&json!({"format":"airi-vault","version":1,"created_at":1700000000000i64,"includes_secrets":false,"domains":["chats","characters"],"counts":{}})).unwrap();
    let sessions = serde_json::to_vec(&[session]).unwrap();
    let archive = vault::zip_stored(&[
        ("manifest.json", &manifest),
        ("chats/sessions.json", &sessions),
        ("chats/messages.json", b"[]"),
        ("characters/manifest.json", br#"["private companion name"]"#),
    ])
    .unwrap();
    let selected = FileHandle::from_bytes("vault.zip", archive);
    let mut data = Data::default();
    let operation = data.begin_import().unwrap();
    let pending = prepare_import(
        &runtime.handle(),
        selected.clone(),
        DocumentKind::Vault,
        &operation,
    )
    .await;
    assert!(data.finish_import(&operation, pending));
    let review = data.review().unwrap();
    assert!(review.contains("1 sessions"));
    assert!(review.contains("1700000000000"));
    assert!(!review.contains("private companion name"));
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    data.cancel();
    assert!(data.confirm_import().is_none());
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    let operation = data.begin_import().unwrap();
    let pending = prepare_import(
        &runtime.handle(),
        selected.clone(),
        DocumentKind::Vault,
        &operation,
    )
    .await;
    data.finish_import(&operation, pending);
    selected
        .write_bytes(b"different bytes after inspection")
        .unwrap();
    let (operation, pending) = data.confirm_import().unwrap();
    assert!(data.confirm_import().is_none());
    let result = apply_import(&runtime.handle(), pending).await;
    assert!(data.finish_apply(&operation, result));
    assert_eq!(
        runtime.handle().sessions().await.unwrap()[0].title,
        "Original"
    );
    assert!(data.feedback().unwrap().contains("Not applied: Characters"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn review_discloses_memory_and_settings_and_distinguishes_unrestored_card_files() {
    let (_root, runtime) = profile();
    let archive = vault::zip_stored(&[
        ("manifest.json", br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["memory","characters"]}"#),
        ("memory/summaries.json", br#"[{"id":"sum","day":"2026-12-01","content":"private summary","source_session_ids":[],"token_estimate":2,"created_at":1}]"#),
        ("memory/journal_entries.json", br#"[{"id":"note","kind":"note","content":"private journal","created_at":2,"updated_at":2}]"#),
        ("memory/memory_embeddings.json", br#"[{"id":"embedding","kind":"journal","content":"private embedding","vector":[0.25],"created_at":2}]"#),
        ("memory/echo_chips.json", br#"[{"id":"chip","character_id":"hero","chip_json":"{}","created_at":3}]"#),
        ("settings/settings.json", br#"[{"key":"settings/general","value":{"language":"fr"}}]"#),
        ("characters/manifest.json", br#"["private file","private card"]"#),
        ("characters/cards/one.json", br#"{"name":"private file"}"#),
        ("characters/sqlite_cards.json", br#"[{"id":"hero","name":"private card","document":"{\"name\":\"private card\"}","created_at":1,"updated_at":1}]"#),
    ]).unwrap();
    let mut data = Data::default();
    let operation = data.begin_import().unwrap();
    let result = prepare_import(
        &runtime.handle(),
        FileHandle::from_bytes("review.zip", archive),
        DocumentKind::Vault,
        &operation,
    )
    .await;
    data.finish_import(&operation, result);
    let review = data.review().unwrap();
    for count in [
        "Summaries: 1",
        "Journal entries: 1",
        "Memory embeddings: 1",
        "Echo chips: 1",
        "Settings: 1",
        "Characters: 2",
        "Companions listed: 2",
    ] {
        assert!(review.contains(count), "review must disclose {count}");
    }
    assert!(!review.contains("private"));
    assert!(runtime.handle().cards().await.unwrap().is_empty());
    let (operation, pending) = data.confirm_import().unwrap();
    data.finish_apply(&operation, apply_import(&runtime.handle(), pending).await);
    let feedback = data.feedback().unwrap();
    assert!(feedback.contains("Not applied: Character files"));
    assert!(!feedback.contains("private"));
    let cards = runtime.handle().cards().await.unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].id, "hero");
    let status = runtime.handle().vault_status().await.unwrap();
    assert_eq!((status.rows.summaries, status.rows.journal_entries), (1, 1));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn secret_or_malformed_vault_never_offers_confirmation_or_claims_success() {
    let (_root, runtime) = profile();
    for bytes in [
        b"not a zip".to_vec(),
        vault::zip_stored(&[("manifest.json", br#"{"format":"airi-vault","version":1,"includes_secrets":true,"domains":[]}"#)]).unwrap(),
        vault::zip_stored(&[
            ("manifest.json", br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["chats"]}"#),
            ("providers/providers.json", br#"[{"api_key":"never-echo-this"}]"#),
        ]).unwrap(),
    ] {
        let mut data = Data::default();
        let operation = data.begin_import().unwrap();
        let result = prepare_import(&runtime.handle(), FileHandle::from_bytes("vault.zip", bytes), DocumentKind::Vault, &operation).await;
        data.finish_import(&operation, result);
        assert!(data.confirm_import().is_none());
        assert!(data.feedback().is_none());
        assert!(!data.error().unwrap().contains("never-echo-this"));
    }
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn confirmed_archive_failure_rolls_back_and_is_never_presented_as_imported() {
    let (_root, runtime) = profile();
    let manifest =
        br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["chats"]}"#;
    let sessions = serde_json::to_vec(&[json!({"id":"incoming","title":"private title","created_at":1,"updated_at":7,"metadata":{}})]).unwrap();
    let messages = serde_json::to_vec(&[anima_store::StoredMessage {
        id: "orphan".into(),
        session_id: "missing-session".into(),
        role: "user".into(),
        content: "private payload".into(),
        created_at: 1,
        metadata: json!({}),
    }])
    .unwrap();
    let bytes = vault::zip_stored(&[
        ("manifest.json", manifest),
        ("chats/sessions.json", &sessions),
        ("chats/messages.json", &messages),
    ])
    .unwrap();
    let mut data = Data::default();
    let operation = data.begin_import().unwrap();
    let pending = prepare_import(
        &runtime.handle(),
        FileHandle::from_bytes("vault.zip", bytes),
        DocumentKind::Vault,
        &operation,
    )
    .await;
    data.finish_import(&operation, pending);
    let (operation, pending) = data
        .confirm_import()
        .expect("inspection itself never inserts the orphan");
    data.finish_apply(&operation, apply_import(&runtime.handle(), pending).await);
    assert!(data.feedback().is_none());
    assert!(!data.error().unwrap().contains("private"));
    assert!(!data.error().unwrap().contains("FOREIGN KEY"));
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_confirmation_preserves_bytes_and_reports_duplicate_older_and_conflict_honestly() {
    let (_root, runtime) = profile();
    let mut data = Data::default();
    for (index, (revision, text, expected)) in [
        (7, "雪\ncafé", "Imported session"),
        (7, "雪\ncafé", "not applied (duplicate"),
        (6, "older", "not applied (older"),
        (7, "different", "not applied (conflict"),
    ]
    .into_iter()
    .enumerate()
    {
        let operation = data.begin_import().unwrap();
        let result = prepare_import(
            &runtime.handle(),
            FileHandle::from_bytes("backup.jsonl", snapshot(revision, text)),
            DocumentKind::Session,
            &operation,
        )
        .await;
        data.finish_import(&operation, result);
        if index == 0 {
            assert!(runtime.handle().sessions().await.unwrap().is_empty());
        }
        let (operation, pending) = data.confirm_import().unwrap();
        let result = apply_import(&runtime.handle(), pending).await;
        data.finish_apply(&operation, result);
        let feedback = data.feedback().unwrap();
        assert!(feedback.contains(expected));
        assert!(feedback.contains("revision 7"));
    }
    assert_eq!(
        runtime.handle().export_session("session-1").await.unwrap(),
        snapshot(7, "雪\ncafé")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_saves_preserve_binary_bytes_and_selection_and_retry_uses_fresh_session() {
    let (_root, runtime) = profile();
    runtime
        .handle()
        .import_session(snapshot(7, "first"))
        .await
        .unwrap();
    let session = FileHandle::from_bytes("airi-session-tea.jsonl", b"old longer contents".to_vec());
    save_export(
        &runtime.handle(),
        session.clone(),
        ExportSource::Session("session-1".into()),
    )
    .await
    .unwrap();
    assert_eq!(session.read_bytes().unwrap(), snapshot(7, "first"));
    runtime
        .handle()
        .import_session(snapshot(8, "雪\ncafé"))
        .await
        .unwrap();
    save_export(
        &runtime.handle(),
        session.clone(),
        ExportSource::Session("session-1".into()),
    )
    .await
    .unwrap();
    assert_eq!(session.read_bytes().unwrap(), snapshot(8, "雪\ncafé"));
    let mut selection = ArchiveSelection::default();
    selection.set(ArchiveDomain::Characters, false);
    selection.set(ArchiveDomain::Memory, false);
    let output = FileHandle::from_bytes("airi-vault-archive.zip", Vec::new());
    let saved = save_export(
        &runtime.handle(),
        output.clone(),
        ExportSource::Vault(selection),
    )
    .await
    .unwrap();
    let bytes = output.read_bytes().unwrap();
    assert_eq!(bytes.len(), saved);
    let inspected = runtime.handle().inspect_vault(bytes.clone()).await.unwrap();
    assert_eq!(inspected.bytes(), bytes);
    assert_eq!(inspected.report().session_count, 1);
    assert!(
        inspected
            .report()
            .domains
            .iter()
            .all(|domain| domain["id"] == "chats")
    );
    for domain in [
        ArchiveDomain::Chats,
        ArchiveDomain::Characters,
        ArchiveDomain::Memory,
    ] {
        selection.set(domain, false);
    }
    let error = save_export(
        &runtime.handle(),
        output.clone(),
        ExportSource::Vault(selection),
    )
    .await
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Select at least one vault domain")
    );
    assert_eq!(
        output.read_bytes().unwrap(),
        bytes,
        "a failed collection must not truncate the document"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn toggled_export_selection_preserves_order_and_actual_archive_contents() {
    let (_root, runtime) = profile();
    runtime
        .handle()
        .import_session(snapshot(7, "selected conversation"))
        .await
        .unwrap();
    let mut data = Data::default();
    let document = FileHandle::from_bytes("vault.zip", Vec::new());
    save_export(
        &runtime.handle(),
        document.clone(),
        ExportSource::Vault(data.selection()),
    )
    .await
    .unwrap();
    let default_export = runtime
        .handle()
        .inspect_vault(document.read_bytes().unwrap())
        .await
        .unwrap();
    let defaults: Vec<_> = default_export
        .report()
        .domains
        .iter()
        .map(|domain| domain["id"].as_str().unwrap())
        .collect();
    assert!(defaults.contains(&"chats"));
    assert!(
        defaults.iter().any(|id| id.starts_with("memory/")),
        "memory stores report per component"
    );
    for domain in [ArchiveDomain::Memory, ArchiveDomain::Characters] {
        data.set_selected(domain, false);
        data.set_selected(domain, true);
    }
    assert_eq!(
        data.selection().domains(),
        [
            ArchiveDomain::Characters,
            ArchiveDomain::Chats,
            ArchiveDomain::Memory
        ]
    );
    save_export(
        &runtime.handle(),
        document.clone(),
        ExportSource::Vault(data.selection()),
    )
    .await
    .unwrap();
    let inspected = runtime
        .handle()
        .inspect_vault(document.read_bytes().unwrap())
        .await
        .unwrap();
    assert_eq!(inspected.report().session_count, 1);
    let included: Vec<_> = inspected
        .report()
        .domains
        .iter()
        .map(|domain| domain["id"].as_str().unwrap())
        .collect();
    assert!(included.contains(&"chats"));
    assert!(included.iter().any(|id| id.starts_with("memory/")));
    data.set_selected(ArchiveDomain::Characters, false);
    data.set_selected(ArchiveDomain::Memory, false);
    save_export(
        &runtime.handle(),
        document.clone(),
        ExportSource::Vault(data.selection()),
    )
    .await
    .unwrap();
    let inspected = runtime
        .handle()
        .inspect_vault(document.read_bytes().unwrap())
        .await
        .unwrap();
    assert_eq!(
        inspected
            .report()
            .domains
            .iter()
            .map(|domain| domain["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["chats"]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_session_fails_after_confirmation_without_changing_the_existing_conversation() {
    let (_root, runtime) = profile();
    runtime
        .handle()
        .import_session(snapshot(7, "keep this conversation"))
        .await
        .unwrap();
    let mut data = Data::default();
    let operation = data.begin_import().unwrap();
    let pending = prepare_import(
        &runtime.handle(),
        FileHandle::from_bytes("bad.jsonl", b"not json".to_vec()),
        DocumentKind::Session,
        &operation,
    )
    .await;
    data.finish_import(&operation, pending);
    let (operation, pending) = data.confirm_import().unwrap();
    data.finish_apply(&operation, apply_import(&runtime.handle(), pending).await);
    assert!(data.feedback().is_none());
    assert!(data.error().unwrap().contains("no session was changed"));
    assert_eq!(
        runtime.handle().export_session("session-1").await.unwrap(),
        snapshot(7, "keep this conversation")
    );
    runtime.shutdown().await.unwrap();
}

struct FailedSave;
impl FileHandleProvider for FailedSave {
    fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(Cursor::new(Vec::<u8>::new())))
    }
    fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Err(io::Error::other("private permission detail"))
    }
}

#[tokio::test]
async fn native_write_failure_is_safe_and_not_a_success() {
    let (_root, runtime) = profile();
    runtime
        .handle()
        .import_session(snapshot(7, "not for an error message"))
        .await
        .unwrap();
    let result = save_export(
        &runtime.handle(),
        FileHandle::from_provider("backup.jsonl", FailedSave),
        ExportSource::Session("session-1".into()),
    )
    .await;
    assert!(matches!(result, Err(DocumentError::Save)));
    let message = result.unwrap_err().to_string();
    assert!(!message.contains("private permission detail"));
    assert!(!message.contains("not for an error message"));
    runtime.shutdown().await.unwrap();
}
