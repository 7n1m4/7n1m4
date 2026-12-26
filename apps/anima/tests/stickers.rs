// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::io::{self, Cursor, Read};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use anima_app::{Screen, State};
use anima_runtime::stickers::{MAX_STICKER_BYTES, MAX_STICKER_SIDE, StickerPut};
use anima_runtime::{ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::{
    BackGestureEvent, Env, FileHandle, FileHandleProvider, Key, KeyEvent, Mods, Runtime,
    rune_json::Value,
};

const SIZE: (f32, f32) = (920., 1120.);
const DT: f64 = 1. / 60.;
type Ui = Runtime<State>;

fn png(color: u8) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([color, 40, 80, 255]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn sticker(id: &str, name: &str) -> StickerPut {
    StickerPut {
        id: id.into(),
        name: name.into(),
        data: png(42),
        mime_type: Some("image/png".into()),
        character_id: None,
        label: None,
        expected_updated_at: None,
    }
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|v| node(v, key))
}

fn has(rt: &Ui, key: &str) -> bool {
    node(&rt.accessibility_json(), key).is_some()
}

// A button owns its image's accessible name: the pixels are a rendered child,
// not a second accessibility node. Check the child and its actionable parent.
fn placed(rt: &Ui, instance: u64) -> bool {
    has(rt, &format!("sticker-placement-{instance}"))
        && rt.find(&format!("sticker-image-{instance}")).is_some()
}

fn shows(rt: &Ui, message: &str) -> bool {
    rt.accessibility_json().to_string().contains(message)
}

fn wait(rt: &mut Ui, ready: impl Fn(&Ui) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if ready(rt) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "sticker controls did not settle: {}",
            rt.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn settled(rt: &Ui) -> bool {
    !has(rt, "stickers-loading") && !has(rt, "stickers-working")
}

fn focus(rt: &mut Ui, key: &str) {
    assert!(has(rt, key), "missing sticker control: {key}");
    let key = key.to_owned();
    rt.update(move |_, tx| {
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    rt.frame(DT);
}

fn press(rt: &mut Ui, key: &str) {
    focus(rt, key);
    assert_eq!(
        rt.presented_focus_key(),
        Some(key),
        "keyboard activation must reach {key}"
    );
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
}

fn replace(rt: &mut Ui, key: &str, value: &str) {
    focus(rt, key);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Backspace));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Text(value.into())));
    rt.frame(DT);
}

fn hub(profile: Profile) -> Ui {
    let mut rt = anima_app::test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::default());
    wait(&mut rt, |rt| has(rt, "settings-route-stage-stickers"));
    rt
}

fn open(rt: &mut Ui) {
    press(rt, "settings-route-stage-stickers");
    wait(rt, |rt| settled(rt) && has(rt, "stickers-add"));
}

fn reopen(rt: &mut Ui, dir: &tempfile::TempDir) -> Profile {
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if let Ok(profile) = Profile::open(paths.clone()) {
            return profile;
        }
        assert!(Instant::now() < deadline, "quit did not release profile");
        std::thread::yield_now();
    }
}

fn shelf() -> (tempfile::TempDir, Ui, RuntimeHandle) {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(dir.path()).unwrap()).unwrap();
    let h = profile.handle();
    run(h.skip_onboarding()).unwrap();
    let mut rt = hub(profile);
    open(&mut rt);
    (dir, rt, h)
}

fn pick(rt: &mut Ui, key: &str, file: Option<FileHandle>) {
    press(rt, key);
    rt.resolve_file_dialog_handle(file).unwrap();
    wait(rt, settled);
}

fn add(rt: &mut Ui, file: &str, bytes: Vec<u8>) {
    pick(
        rt,
        "stickers-add",
        Some(FileHandle::from_bytes(file, bytes)),
    );
    assert!(has(rt, "sticker-draft-preview"));
}

fn saved(rt: &mut Ui, id: &str) {
    let thumbnail = format!("sticker-thumbnail-{id}");
    wait(rt, |rt| {
        settled(rt) && shows(rt, "Sticker saved.") && has(rt, &thumbnail)
    });
}

#[test]
fn pathless_image_is_reviewed_before_save_then_renamed_previewed_and_reopened() {
    let (dir, mut rt, h) = shelf();
    assert!(shows(&rt, "No stickers yet.") && !has(&rt, "sticker-place-my-wave"));
    let bytes = png(106);
    add(&mut rt, "My Wave!.PNG", bytes.clone());
    assert!(run(h.list_stickers()).unwrap().is_empty());
    press(&mut rt, "sticker-save");
    saved(&mut rt, "my-wave");
    assert!(shows(&rt, "My Wave!.PNG"));
    assert!(shows(&rt, &format!("my-wave · {} bytes", bytes.len())));
    press(&mut rt, "sticker-preview-my-wave");
    assert!(has(&rt, "sticker-preview-image"));
    press(&mut rt, "sticker-preview-close");
    assert!(!has(&rt, "sticker-preview-image"));
    press(&mut rt, "sticker-edit-my-wave");
    replace(&mut rt, "sticker-name", "  Friendly wave  ");
    replace(&mut rt, "sticker-label", "  Greetings  ");
    press(&mut rt, "sticker-save");
    saved(&mut rt, "my-wave");
    assert!(shows(&rt, "Friendly wave") && !shows(&rt, "My Wave!.PNG"));
    rt.request_quit(rune::QuitReason::User);
    let reopened = reopen(&mut rt, &dir);
    let row = run(reopened.handle().get_sticker("my-wave"))
        .unwrap()
        .unwrap();
    assert_eq!(row.data, bytes);
    assert_eq!(row.name, "Friendly wave");
    assert_eq!(row.label.as_deref(), Some("Greetings"));
    assert_eq!(row.mime_type.as_deref(), Some("image/png"));
    assert_eq!(row.character_id, None);
    let mut fresh = hub(reopened);
    open(&mut fresh);
    wait(&mut fresh, |rt| has(rt, "sticker-thumbnail-my-wave"));
    assert!(shows(&fresh, "Greetings") && shows(&fresh, "Friendly wave"));
    press(&mut fresh, "sticker-delete-my-wave");
    press(&mut fresh, "sticker-delete-confirm");
    wait(&mut fresh, |rt| {
        settled(rt) && has(rt, "stickers-empty") && shows(rt, "Sticker deleted.")
    });
    assert!(
        run(fresh.state.runtime_handle().unwrap().get_sticker("my-wave"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cancelling_picker_and_replacement_preserves_edits_and_the_original_image() {
    let (_dir, mut rt, h) = shelf();
    pick(&mut rt, "stickers-add", None);
    assert!(has(&rt, "stickers-empty") && shows(&rt, "cancelled"));
    assert!(run(h.list_stickers()).unwrap().is_empty());
    add(&mut rt, "!!!.png", png(1));
    press(&mut rt, "sticker-save");
    saved(&mut rt, "sticker");
    add(&mut rt, "wave.png", png(2));
    replace(&mut rt, "sticker-id", "  custom-id  ");
    replace(&mut rt, "sticker-name", "  Custom Name  ");
    pick(&mut rt, "sticker-choose-image", None);
    assert!(shows(&rt, "Custom Name") && has(&rt, "sticker-draft-preview"));
    press(&mut rt, "sticker-save");
    saved(&mut rt, "custom-id");
    let first = run(h.get_sticker("custom-id")).unwrap().unwrap();
    assert_eq!(first.data, png(2));
    assert_eq!(first.name, "Custom Name");
    add(&mut rt, "custom-id.png", png(3));
    press(&mut rt, "sticker-save");
    assert!(shows(&rt, "Custom Name") && has(&rt, "sticker-replace-confirm"));
    press(&mut rt, "sticker-confirm-cancel");
    assert_eq!(run(h.get_sticker("custom-id")).unwrap().unwrap(), first);
    assert!(has(&rt, "sticker-draft-preview"));
    press(&mut rt, "sticker-save");
    press(&mut rt, "sticker-replace-confirm");
    saved(&mut rt, "custom-id");
    assert!(shows(&rt, "custom-id.png") && !shows(&rt, "Custom Name"));
    assert_eq!(
        run(h.get_sticker("custom-id")).unwrap().unwrap().data,
        png(3)
    );
    assert_eq!(run(h.list_stickers()).unwrap().len(), 2);
    assert!(rt.duplicate_keys().is_empty());
}

#[test]
fn confirmed_delete_prunes_only_that_assets_placements_and_back_cancels_confirmation() {
    let (_dir, mut rt, h) = shelf();
    run(h.put_sticker(sticker("nod", "Nod"))).unwrap();
    run(h.put_sticker(sticker("wave", "Wave"))).unwrap();
    wait(&mut rt, |rt| {
        settled(rt) && has(rt, "sticker-thumbnail-wave") && has(rt, "sticker-thumbnail-nod")
    });
    assert!(!has(&rt, "stickers-empty"));
    for (n, id) in [(1, "nod"), (2, "wave")] {
        assert!(shows(&rt, &format!("{id} · {} bytes", png(42).len())));
        press(&mut rt, &format!("sticker-place-{id}"));
        wait(&mut rt, |rt| {
            rt.state.screen == Screen::Stage && placed(rt, n)
        });
        rt.click("stage-more");
        press(&mut rt, "stage-stickers");
        wait(&mut rt, |rt| {
            settled(rt) && has(rt, "sticker-thumbnail-wave")
        });
    }
    press(&mut rt, "sticker-delete-wave");
    assert!(shows(&rt, "cannot be undone") && shows(&rt, "Wave"));
    assert_eq!(rt.presented_focus_key(), Some("sticker-confirm-cancel"));
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(has(&rt, "sticker-row-wave") && !has(&rt, "sticker-delete-confirm"));
    assert_eq!(rt.presented_focus_key(), Some("sticker-delete-wave"));
    assert!(run(h.get_sticker("wave")).unwrap().is_some());
    press(&mut rt, "sticker-delete-wave");
    press(&mut rt, "sticker-delete-confirm");
    wait(&mut rt, |rt| settled(rt) && shows(rt, "Sticker deleted."));
    assert!(!has(&rt, "sticker-row-wave") && has(&rt, "sticker-row-nod"));
    assert!(run(h.get_sticker("wave")).unwrap().is_none());
    assert_eq!(run(h.get_sticker("nod")).unwrap().unwrap().data, png(42));
    rt.update(|s, _| s.navigate(Screen::Stage));
    wait(&mut rt, |rt| placed(rt, 1));
    assert!(!has(&rt, "sticker-placement-2") && rt.find("sticker-image-2").is_none());
}

#[test]
fn same_id_external_replacement_retires_delete_consent_and_visible_pixels() {
    let (_dir, mut rt, h) = shelf();
    let old = run(h.put_sticker(sticker("wave", "First image"))).unwrap();
    wait(&mut rt, |rt| {
        settled(rt) && has(rt, "sticker-thumbnail-wave")
    });
    press(&mut rt, "sticker-place-wave");
    wait(&mut rt, |rt| placed(rt, 1));
    rt.click("stage-more");
    press(&mut rt, "stage-stickers");
    wait(&mut rt, |rt| settled(rt) && has(rt, "sticker-delete-wave"));
    press(&mut rt, "sticker-delete-wave");
    assert!(has(&rt, "sticker-delete-confirm"));
    let mut second = sticker("wave", "Another image");
    second.expected_updated_at = Some(old.updated_at);
    second.data = png(204);
    run(h.put_sticker(second)).unwrap();
    wait(&mut rt, |rt| {
        settled(rt) && shows(rt, "Another image") && has(rt, "sticker-thumbnail-wave")
    });
    assert!(!has(&rt, "sticker-delete-confirm") && has(&rt, "stickers-error"));
    assert_eq!(run(h.get_sticker("wave")).unwrap().unwrap().data, png(204));
    rt.update(|s, _| s.navigate(Screen::Stage));
    wait(&mut rt, |rt| has(rt, "stage-more"));
    assert!(!has(&rt, "sticker-placement-1") && rt.find("sticker-image-1").is_none());
}

struct Unreadable;
impl FileHandleProvider for Unreadable {
    fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Err(io::Error::other("private /home/secret provider failure"))
    }
}

struct SizedDocument {
    advertised: Option<u64>,
    bytes: Vec<u8>,
    read: Arc<AtomicUsize>,
}
impl FileHandleProvider for SizedDocument {
    fn size(&self) -> Option<u64> {
        self.advertised
    }
    fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        struct Counter(Cursor<Vec<u8>>, Arc<AtomicUsize>);
        impl Read for Counter {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }
        Ok(Box::new(Counter(
            Cursor::new(self.bytes.clone()),
            self.read.clone(),
        )))
    }
}

#[test]
fn changed_empty_spoofed_corrupt_and_oversized_documents_never_replace_a_draft() {
    let (_dir, mut rt, h) = shelf();
    add(&mut rt, "original.png", png(38));
    let read = Arc::new(AtomicUsize::new(0));
    let valid = png(16);
    let mut wide = Cursor::new(Vec::new());
    image::RgbaImage::new(MAX_STICKER_SIDE + 1, 1)
        .write_to(&mut wide, image::ImageFormat::Png)
        .unwrap();
    let rejected_before_read = Arc::new(AtomicUsize::new(0));
    pick(
        &mut rt,
        "sticker-choose-image",
        Some(FileHandle::from_bytes("/private/secret/blank.png", vec![])),
    );
    assert_eq!(
        node(&rt.accessibility_json(), "stickers-error")
            .and_then(|alert| alert.get("name"))
            .and_then(Value::as_str),
        Some("The selected image is empty. Nothing was saved.")
    );
    assert!(has(&rt, "sticker-draft-preview") && shows(&rt, "original.png"));
    assert!(!shows(&rt, "secret") && run(h.list_stickers()).unwrap().is_empty());
    for file in [
        FileHandle::from_provider("secret.png", Unreadable),
        FileHandle::from_bytes("secret.png", wide.into_inner()),
        FileHandle::from_provider(
            "secret.png",
            SizedDocument {
                advertised: Some(MAX_STICKER_BYTES as u64 + 1),
                bytes: valid.clone(),
                read: rejected_before_read.clone(),
            },
        ),
        FileHandle::from_bytes("secret.png", vec![1, 2, 3]),
        FileHandle::from_bytes("secret.jpg", valid.clone()),
        FileHandle::from_bytes("secret.png", valid.clone()).with_mime("image/gif"),
        FileHandle::from_provider(
            "secret.png",
            SizedDocument {
                advertised: Some(valid.len() as u64 + 1),
                bytes: valid,
                read: Arc::default(),
            },
        ),
        FileHandle::from_provider(
            "secret.png",
            SizedDocument {
                advertised: None,
                bytes: vec![1; MAX_STICKER_BYTES + 256],
                read: read.clone(),
            },
        ),
    ] {
        pick(&mut rt, "sticker-choose-image", Some(file));
        assert!(has(&rt, "stickers-error") && has(&rt, "sticker-draft-preview"));
        assert!(!shows(&rt, "secret") && shows(&rt, "original.png"));
        assert!(run(h.list_stickers()).unwrap().is_empty());
    }
    assert_eq!(rejected_before_read.load(Ordering::Relaxed), 0);
    assert_eq!(read.load(Ordering::Relaxed), MAX_STICKER_BYTES + 1);
    press(&mut rt, "sticker-save");
    saved(&mut rt, "original");
    assert_eq!(
        run(h.get_sticker("original")).unwrap().unwrap().data,
        png(38)
    );
}

#[test]
fn leaving_and_reopening_discards_a_late_document_answer() {
    let (_dir, mut rt, h) = shelf();
    press(&mut rt, "stickers-add");
    rt.update(|s, _| {
        s.navigate(Screen::Stage);
        s.navigate(Screen::Settings);
    });
    rt.frame(DT);
    open(&mut rt);
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes("late.png", png(30))))
        .unwrap();
    rt.frame(DT);
    assert!(has(&rt, "stickers-empty") && !has(&rt, "stickers-working"));
    add(&mut rt, "wanted.png", png(80));
    press(&mut rt, "sticker-save");
    saved(&mut rt, "wanted");
    assert!(run(h.get_sticker("late")).unwrap().is_none());
    assert_eq!(run(h.get_sticker("wanted")).unwrap().unwrap().data, png(80));
}

#[test]
fn malformed_legacy_image_keeps_metadata_and_can_be_deleted_but_not_placed() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    {
        let repo = anima_store::StickerRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        repo.put("wave", "Wave", &[0; 42], None, None, None)
            .unwrap();
        repo.put("nod", "Nod", &[0; 7], None, None, None).unwrap();
        repo.put("damaged", "Damaged", &[1, 2, 3], None, None, None)
            .unwrap();
        repo.put("", "Bad row", &[1], None, None, None).unwrap();
        repo.put("missing-name", "", &[1], None, None, None)
            .unwrap();
        repo.put("ok", "Okay", &png(14), None, None, None).unwrap();
    }
    let mut rt = hub(Profile::open(paths).unwrap());
    open(&mut rt);
    wait(&mut rt, |rt| {
        has(rt, "sticker-thumbnail-ok")
            && has(rt, "sticker-unavailable-wave")
            && has(rt, "sticker-unavailable-damaged")
    });
    assert!(!shows(&rt, "Bad row") && !has(&rt, "sticker-row-missing-name") && shows(&rt, "Okay"));
    assert!(shows(&rt, "Wave") && shows(&rt, "wave · 42 bytes"));
    assert!(shows(&rt, "Nod") && shows(&rt, "nod · 7 bytes"));
    assert!(!has(&rt, "sticker-place-wave") && !has(&rt, "stickers-empty"));
    press(&mut rt, "sticker-preview-damaged");
    assert!(shows(&rt, "Preview unavailable") && !has(&rt, "sticker-preview-image"));
    press(&mut rt, "sticker-preview-close");
    press(&mut rt, "sticker-delete-wave");
    press(&mut rt, "sticker-delete-confirm");
    wait(&mut rt, |rt| settled(rt) && !has(rt, "sticker-row-wave"));
    assert!(has(&rt, "sticker-thumbnail-ok"));
}

#[test]
fn failed_delete_and_save_hide_storage_details_and_preserve_the_saved_image() {
    let (dir, mut rt, h) = shelf();
    run(h.put_sticker(sticker("keep", "Keep"))).unwrap();
    wait(&mut rt, |rt| {
        settled(rt) && has(rt, "sticker-thumbnail-keep")
    });
    let db = rusqlite::Connection::open(
        ProfilePaths::preview(dir.path())
            .unwrap()
            .data
            .join("airi.sqlite"),
    )
    .unwrap();
    db.execute_batch("CREATE TRIGGER reject_sticker BEFORE DELETE ON stickers BEGIN SELECT raise(ABORT, '/home/secret'); END;
                      CREATE TRIGGER reject_new BEFORE INSERT ON stickers BEGIN SELECT raise(ABORT, 'secret-abc123'); END;").unwrap();
    press(&mut rt, "sticker-delete-keep");
    press(&mut rt, "sticker-delete-confirm");
    wait(&mut rt, |rt| settled(rt) && has(rt, "stickers-error"));
    assert_eq!(
        node(&rt.accessibility_json(), "stickers-error")
            .and_then(|alert| alert.get("name"))
            .and_then(Value::as_str),
        Some("Check access to the local profile and try again.")
    );
    assert!(has(&rt, "sticker-row-keep") && !shows(&rt, "secret"));
    add(&mut rt, "new.png", png(90));
    press(&mut rt, "sticker-save");
    wait(&mut rt, |rt| settled(rt) && has(rt, "stickers-error"));
    assert!(has(&rt, "sticker-draft-preview") && !shows(&rt, "secret"));
    assert_eq!(run(h.get_sticker("keep")).unwrap().unwrap().data, png(42));
    assert!(run(h.get_sticker("new")).unwrap().is_none());
    db.execute_batch("DROP TRIGGER reject_new;").unwrap();
    press(&mut rt, "sticker-save");
    saved(&mut rt, "new");
}

#[test]
fn unavailable_list_is_not_an_empty_library_and_refresh_reads_changed_storage() {
    let (dir, mut rt, _h) = shelf();
    let db = rusqlite::Connection::open(
        ProfilePaths::preview(dir.path())
            .unwrap()
            .data
            .join("airi.sqlite"),
    )
    .unwrap();
    // Simulate an independently unavailable table; no app event will initiate these refreshes.
    db.execute_batch("ALTER TABLE stickers RENAME TO private_secret")
        .unwrap();
    press(&mut rt, "stickers-refresh");
    wait(&mut rt, |rt| settled(rt) && has(rt, "stickers-error"));
    assert!(!shows(&rt, "private_secret") && !has(&rt, "stickers-empty"));
    db.execute_batch("ALTER TABLE private_secret RENAME TO stickers")
        .unwrap();
    db.execute("INSERT INTO stickers(id,name,data,created_at,updated_at) VALUES('new','Visible now',?1,1,1)", [png(55)]).unwrap();
    press(&mut rt, "stickers-refresh");
    wait(&mut rt, |rt| {
        settled(rt) && has(rt, "sticker-thumbnail-new")
    });
    assert!(shows(&rt, "Visible now") && !has(&rt, "stickers-error"));
    db.execute("DELETE FROM stickers WHERE id='new'", [])
        .unwrap();
    press(&mut rt, "stickers-refresh");
    wait(&mut rt, |rt| settled(rt) && has(rt, "stickers-empty"));
    assert!(!has(&rt, "sticker-row-new"));
}

#[test]
fn missing_at_confirmation_is_not_reported_as_deletion_success() {
    let (dir, mut rt, h) = shelf();
    run(h.put_sticker(sticker("wave", "Wave"))).unwrap();
    wait(&mut rt, |rt| {
        settled(rt) && has(rt, "sticker-thumbnail-wave")
    });
    press(&mut rt, "sticker-delete-wave");
    let db = rusqlite::Connection::open(
        ProfilePaths::preview(dir.path())
            .unwrap()
            .data
            .join("airi.sqlite"),
    )
    .unwrap();
    db.execute("DELETE FROM stickers WHERE id='wave'", [])
        .unwrap();
    press(&mut rt, "sticker-delete-confirm");
    wait(&mut rt, |rt| settled(rt) && shows(rt, "already gone"));
    assert!(has(&rt, "stickers-empty") && !shows(&rt, "Sticker deleted."));
}

#[test]
fn back_and_quit_wait_for_the_confirmed_image_write() {
    let (dir, mut rt, h) = shelf();
    add(&mut rt, "kept.png", png(87));
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let writer = executor.spawn(async move {
        h.update::<anima_core::settings::ChatSettings>(move |_| {
            entered.send(()).unwrap();
            let _ = resume.recv_timeout(Duration::from_secs(5));
        })
        .await
        .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    press(&mut rt, "sticker-save");
    wait(&mut rt, |rt| {
        has(rt, "stickers-working") && shows(rt, "Saving sticker")
    });
    for key in [
        "sticker-save",
        "sticker-choose-image",
        "sticker-id-field",
        "sticker-name-field",
    ] {
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(key) && el.disabled),
            "{key} must be locked while saving"
        );
    }
    focus(&mut rt, "sticker-name");
    rt.key(KeyEvent::from(Key::Text("late change".into())));
    rt.frame(DT);
    assert!(!shows(&rt, "late change") && shows(&rt, "kept.png"));
    press(&mut rt, "settings-back");
    assert!(has(&rt, "settings-route-stage-stickers"));
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(
        rt.state.runtime_handle().is_some(),
        "a confirmed sticker write must drain before shutdown"
    );
    release.send(()).unwrap();
    executor.block_on(writer).unwrap();
    let profile = reopen(&mut rt, &dir);
    let row = run(profile.handle().get_sticker("kept")).unwrap().unwrap();
    assert_eq!(row.data, png(87));
    assert_eq!(row.name, "kept.png");
    run(profile.shutdown()).unwrap();
}

#[test]
fn cancelling_an_in_flight_read_retires_its_review_even_after_the_reader_returns() {
    struct Held {
        started: std::sync::mpsc::Sender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl FileHandleProvider for Held {
        fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
            self.started.send(()).map_err(io::Error::other)?;
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .map_err(io::Error::other)?;
            Ok(Box::new(Cursor::new(png(90))))
        }
    }
    let (_dir, mut rt, h) = shelf();
    let (started, reading) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    press(&mut rt, "stickers-add");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "late.png",
        Held {
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(has(&rt, "stickers-working"));
    press(&mut rt, "settings-back");
    assert!(has(&rt, "stickers-cancelling"));
    release.send(()).unwrap();
    wait(&mut rt, |rt| settled(rt) && !has(rt, "stickers-cancelling"));
    assert!(!has(&rt, "sticker-draft-preview") && !shows(&rt, "late.png"));
    assert!(run(h.list_stickers()).unwrap().is_empty());
    add(&mut rt, "timely.png", png(91));
    assert!(shows(&rt, "timely.png"));
}

#[test]
fn small_screen_can_reach_older_thumbnail_pages_and_place_the_selected_sticker() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let profile = Profile::open(paths).unwrap();
    let h = profile.handle();
    run(async {
        h.skip_onboarding().await.unwrap();
        for i in 0..=8 {
            h.put_sticker(sticker(&format!("entry-{i}"), &format!("Picture {i}")))
                .await
                .unwrap();
        }
    });
    let mut rt = hub(profile);
    rt.set_viewport((360., 760.), 1.0);
    rt.frame(DT);
    open(&mut rt);
    wait(&mut rt, |rt| has(rt, "sticker-thumbnail-entry-8"));
    assert!(!has(&rt, "sticker-row-entry-0"));
    press(&mut rt, "stickers-next");
    wait(&mut rt, |rt| has(rt, "sticker-thumbnail-entry-0"));
    assert!(has(&rt, "stickers-prev") && !has(&rt, "stickers-next"));
    press(&mut rt, "sticker-place-entry-0");
    wait(&mut rt, |rt| {
        rt.state.screen == Screen::Stage && placed(rt, 1)
    });
    assert!(shows(&rt, "Edit Picture 0 sticker") && !shows(&rt, "Picture 8"));
}

#[test]
fn linked_stickers_stay_bound_and_an_external_rename_does_not_retarget_the_editor() {
    use anima_core::settings::CardsSettings;
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(dir.path()).unwrap()).unwrap();
    let h = profile.handle();
    let (first, other) = run(async {
        h.skip_onboarding().await.unwrap();
        let first = h
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap()
            .id;
        let other = h
            .create_card("Nod", r#"{"name":"Nod"}"#.into())
            .await
            .unwrap()
            .id;
        let active = first.clone();
        h.update::<CardsSettings>(move |cards| cards.active_card_id = active)
            .await
            .unwrap();
        (first, other)
    });
    let mut rt = hub(profile);
    open(&mut rt);
    add(&mut rt, "wave.png", png(26));
    press(&mut rt, "sticker-link");
    assert!(shows(&rt, "Linked to Mira"));
    press(&mut rt, "sticker-save");
    saved(&mut rt, "wave");
    let row = run(h.get_sticker("wave")).unwrap().unwrap();
    assert_eq!(row.character_id.as_deref(), Some(first.as_str()));
    press(&mut rt, "sticker-edit-wave");
    replace(&mut rt, "sticker-name", "My unsaved name");
    run(h.rename_sticker("wave", row.updated_at, "Newer name".into(), None)).unwrap();
    wait(&mut rt, |rt| settled(rt) && has(rt, "stickers-error"));
    assert!(shows(&rt, "My unsaved name"));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("sticker-save") && e.disabled)
    );
    press(&mut rt, "sticker-edit-cancel");
    wait(&mut rt, |rt| {
        has(rt, "sticker-place-wave") && shows(rt, "Newer name")
    });
    run(h.update::<CardsSettings>(move |cards| cards.active_card_id = other)).unwrap();
    wait(&mut rt, |rt| settled(rt) && shows(rt, "Switch to Mira"));
    assert!(!has(&rt, "sticker-place-wave"));
    let current = run(h.get_sticker("wave")).unwrap().unwrap();
    assert_eq!(current.character_id.as_deref(), Some(first.as_str()));
    assert_eq!(current.name, "Newer name");
    assert_eq!(current.data, row.data);
}
