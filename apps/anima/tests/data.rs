// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::io::{self, Cursor, Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use anima_app::data::{
    Data, DocumentError, DocumentKind, ExportSource, ImportOperation, apply_import, prepare_import,
    read_document, save_export,
};
use anima_core::vault;
use anima_runtime::transfer::{
    ArchiveDomain, ArchiveSelection, ImportDecision, JSONL_MAX_BYTES, VAULT_MAX_BYTES,
};
use anima_runtime::{ProfilePaths, Runtime};
use rune::{FileHandle, FileHandleProvider};
use serde_json::json;

fn profile() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    (root, runtime)
}

fn snapshot(revision: i64, content: &str) -> Vec<u8> {
    let session = anima_store::StoredSession {
        id: "session-1".into(),
        title: "Tea at dusk".into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({}),
    };
    let message = anima_store::StoredMessage {
        id: "message-1".into(),
        session_id: "session-1".into(),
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
}

#[test]
fn leaving_data_discards_late_picker_and_review_but_keeps_confirmed_import() {
    use anima_app::{Screen, State};
    use std::time::{Duration, Instant};

    fn wait_for(ui: &mut rune::Runtime<State>, marker: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            if ui.accessibility_json().to_string().contains(marker) {
                return;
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

#[tokio::test]
async fn empty_unsupported_partial_and_failed_reads_offer_no_import() {
    let (_root, runtime) = profile();
    let mut data = Data::default();
    for (name, bytes, advertised, fail_after_prefix) in [
        ("backup.jsonl", Vec::new(), Some(0), false),
        ("backup.txt", snapshot(7, "hello"), None, false),
        ("backup.jsonl", snapshot(7, "hello"), Some(100_000), false),
        ("backup.jsonl", snapshot(7, "hello"), None, true),
    ] {
        let operation = data.begin_import().unwrap();
        let file = FileHandle::from_provider(
            name,
            Document {
                bytes,
                advertised,
                opens: Arc::default(),
                reads: Arc::default(),
                fail_after_prefix,
                cancel: None,
            },
        );
        let result =
            prepare_import(&runtime.handle(), file, DocumentKind::Session, &operation).await;
        assert!(data.finish_import(&operation, result));
        assert!(data.confirm_import().is_none());
        let error = data.error().expect("a safe actionable failure");
        assert!(!error.contains("private document-provider diagnostic"));
        assert!(!error.contains("hello"));
    }
    assert!(runtime.handle().sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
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
