// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

//! Chat composer attachment picker, MIME inference and malformed settings
//! contracts against the real Rune composer and typed `ChatSettings` owner.

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::ChatSettings;
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{Env, FileHandle, Key, KeyEvent, Runtime};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (1000.0, 700.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn field_value(tree: &Value, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(tree, key).and_then(walk).unwrap_or_default()
}

fn editor(tree: &Value) -> String {
    field_value(tree, "composer")
}

fn wait_for(rt: &mut Runtime<State>, predicate: impl Fn(&Value) -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        rt.frame(DT);
        if predicate(&rt.accessibility_json()) {
            return;
        }
        assert!(
            Instant::now() < end,
            "composer did not reach the expected visible state"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn type_text(rt: &mut Runtime<State>, value: &str) {
    for character in value.chars() {
        rt.key(KeyEvent::from(Key::Text(character.to_string())));
    }
    rt.frame(DT);
}

fn fixture() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    Runtime<State>,
    anima_runtime::RuntimeHandle,
    String,
) {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async {
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        Companion::open(paths).unwrap()
    });
    let handle = runtime.handle();
    let first = executor.block_on(async {
        let card = handle
            .create_card(
                "Mira",
                r#"{"name":"Mira","description":"A thoughtful companion"}"#.into(),
            )
            .await
            .unwrap();
        handle
            .create_session_with_metadata(
                "First conversation",
                serde_json::json!({"characterId":card.id}),
            )
            .await
            .unwrap()
            .id
    });
    let mut rt = test_app_with_runtime("floating", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.update(|state, _| state.open_session(first.clone()));
    wait_for(&mut rt, |tree| {
        node(tree, "composer").is_some() && node(tree, "chat-loading").is_none()
    });
    (directory, executor, rt, handle, first)
}

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    (directory, paths)
}

fn raw_seed(paths: &ProfilePaths, key: &str, value: &str) {
    drop(anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, 0)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = 0",
            rusqlite::params![key, value],
        )
        .unwrap();
}

fn stored_raw(paths: &ProfilePaths, key: &str) -> String {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn overflowing_timeout_values_fail_closed_and_never_rewrite_storage() {
    assert!(
        serde_json::from_str::<ChatSettings>(r#"{"streamIdleTimeoutMs":18446744073709551616}"#)
            .is_err()
    );
    let raw = r#"{"sendMode":"shift-enter","streamIdleTimeoutMs":18446744073709551616}"#;
    let (_directory, paths) = profile();
    raw_seed(&paths, "settings/chat", raw);
    let runtime = Companion::open(paths.clone()).unwrap();
    let read = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let read = runtime.handle().settings::<ChatSettings>().await;
        runtime.shutdown().await.unwrap();
        read
    });
    assert!(matches!(read, Err(SettingsError::Storage)));
    assert_eq!(stored_raw(&paths, "settings/chat"), raw);
}

#[test]
fn picked_images_infer_mime_by_case_insensitive_extension_before_sending() {
    let (_directory, executor, mut rt, handle, session) = fixture();
    for (index, (name, mime)) in [
        ("photo.gif", "image/gif"),
        ("PHOTO.JPG", "image/jpeg"),
        ("photo.jpeg", "image/jpeg"),
        ("photo.jpg", "image/jpeg"),
        ("PHOTO.PnG", "image/png"),
        ("photo.png", "image/png"),
        ("photo.webp", "image/webp"),
    ]
    .into_iter()
    .enumerate()
    {
        rt.click("chat-add");
        rt.click("chat-add-image");
        rt.resolve_file_dialog_handles(Some(vec![FileHandle::from_bytes(name, vec![1, 2, 3])]))
            .unwrap();
        wait_for(&mut rt, |tree| node(tree, "chat-image-0").is_some());
        rt.click("composer");
        type_text(&mut rt, "look");
        rt.click("send");
        wait_for(&mut rt, |tree| editor(tree).is_empty());
        wait_for(&mut rt, |tree| node(tree, "stop").is_none());
        let history = executor.block_on(handle.history(&session)).unwrap();
        let mut sent = history.iter().filter(|message| message.role == "user");
        let last = sent.nth(index).expect("new user turn");
        assert!(sent.next().is_none(), "duplicate send for {name}");
        assert!(!last.id.is_empty());
        assert_eq!(last.content, "look");
        let files = last.metadata["attachments"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["mimeType"], mime, "{name}");
        assert_eq!(files[0]["fileName"], name);
        assert_eq!(files[0]["data"], "AQID", "stored bytes for {name}");
        assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
    }
}

#[test]
fn picked_images_honor_explicit_uppercase_mime_override() {
    let (_directory, executor, mut rt, handle, session) = fixture();
    rt.click("chat-add");
    rt.click("chat-add-image");
    rt.resolve_file_dialog_handles(Some(vec![
        FileHandle::from_bytes("x.JPG", vec![1, 2, 3]).with_mime("IMAGE/JPEG"),
    ]))
    .unwrap();
    wait_for(&mut rt, |tree| node(tree, "chat-image-0").is_some());
    rt.click("composer");
    type_text(&mut rt, "look");
    rt.click("send");
    wait_for(&mut rt, |tree| editor(tree).is_empty());
    let history = executor.block_on(handle.history(&session)).unwrap();
    let sent = history
        .iter()
        .find(|message| message.role == "user")
        .unwrap();
    assert!(!sent.id.is_empty());
    assert_eq!(sent.metadata["attachments"][0]["mimeType"], "image/jpeg");
    assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
}

#[test]
fn rejected_picked_images_keep_the_draft_and_existing_selection() {
    let (_directory, executor, mut rt, runtime, session) = fixture();
    let prior_notice = "Images could not be added. Use PNG, JPEG, WebP or GIF up to 128 KiB each and 384 KiB total.";
    for (index, batch) in [
        vec![FileHandle::from_bytes("noext", vec![1, 2, 3])],
        vec![FileHandle::from_bytes("x.png", vec![1, 2, 3]).with_mime("image/bmp")],
        vec![
            FileHandle::from_bytes("valid-prefix.png", vec![5, 6, 7]),
            FileHandle::from_bytes("misleading.png", b"hello".to_vec())
                .with_mime("application/pdf"),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        rt.click("composer");
        type_text(&mut rt, "keep me");
        rt.click("chat-add");
        rt.click("chat-add-image");
        rt.resolve_file_dialog_handles(Some(vec![FileHandle::from_bytes(
            "kept.png",
            vec![1, 2, 3, 4],
        )]))
        .unwrap();
        wait_for(&mut rt, |tree| node(tree, "chat-image-0").is_some());
        rt.click("chat-add");
        rt.click("chat-add-image");
        rt.resolve_file_dialog_handles(Some(batch)).unwrap();
        wait_for(&mut rt, |tree| node(tree, "chat-draft-error").is_some());
        let tree = rt.accessibility_json();
        assert_eq!(editor(&tree), "keep me");
        assert!(node(&tree, "chat-image-0").is_some());
        assert!(node(&tree, "chat-image-1").is_none());
        assert_eq!(
            node(&tree, "chat-draft-error").unwrap()["name"],
            format!("! {prior_notice}")
        );
        assert_eq!(
            executor.block_on(runtime.history(&session)).unwrap().len(),
            index,
            "a rejected selection must not submit anything"
        );
        rt.update(|_, tx| tx.focus("composer", true));
        rt.click("composer");
        rt.key(KeyEvent::from(Key::Backspace));
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert_eq!(editor(&tree), "keep m");
        assert!(node(&tree, "chat-draft-error").is_none());
        type_text(&mut rt, "e");
        rt.click("send");
        wait_for(&mut rt, |tree| {
            editor(tree).is_empty() && node(tree, "chat-draft-error").is_none()
        });
        wait_for(&mut rt, |tree| node(tree, "stop").is_none());
        let history = executor.block_on(runtime.history(&session)).unwrap();
        let mut sent = history.iter().filter(|message| message.role == "user");
        let last = sent.nth(index).expect("new user turn");
        assert!(sent.next().is_none(), "duplicate send after rejection");
        assert_eq!(last.content, "keep me");
        let files = last.metadata["attachments"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["fileName"], "kept.png");
        assert_eq!(files[0]["data"], "AQIDBA==");
        assert!(node(&rt.accessibility_json(), "chat-image-0").is_none());
    }
}
