// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::CardsSettings;
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

const LONG: &str =
    "The same conversation title that is much too long to fit in either conversation picker";
const UNTITLED: &str = "Untitled conversation";
const IDS: [&str; 4] = [
    "matching-prefix-甲-matching-suffix",
    "matching-prefix-乙-matching-suffix",
    "padded",
    " padded ",
];

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

#[track_caller]
fn until(ui: &mut Runtime<State>, ready: impl Fn(&Value) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        ui.frame(1.0 / 60.0);
        if ready(&ui.accessibility_json()) {
            return;
        }
        assert!(Instant::now() < deadline, "conversation did not settle");
        std::thread::yield_now();
    }
}

fn opened(ui: &mut Runtime<State>, i: usize, draft: &str) {
    let history = format!("chat-history-{}", IDS[i]);
    let message = format!("Transcript number {i}");
    until(ui, |tree| {
        node(tree, "mobile-contacts").is_none()
            && node(tree, &history).is_some_and(|log| log.to_string().contains(&message))
            && node(tree, "composer")
                .and_then(|n| n.get("value"))
                .and_then(Value::as_str)
                == Some(draft)
    });
}

fn labels(
    ui: &mut Runtime<State>,
    keys: &[String; 4],
    titles: [&str; 4],
    size: (f32, f32),
) -> [String; 4] {
    ui.settle_all();
    ui.frame(0.0);
    let tree = ui.accessibility_json();
    let elements = ui.elements();
    let visible = || elements.iter().filter(|el| !el.exiting && !el.flying);
    std::array::from_fn(|i| {
        let key = keys[i].as_str();
        let button = visible().find(|el| el.key.as_deref() == Some(key)).unwrap();
        let [x, y, w, h] = button.rect;
        assert!(x >= -0.5 && y >= -0.5 && x + w <= size.0 + 0.5 && y + h <= size.1 + 0.5);
        let mut lines =
            visible().filter(|el| el.path.starts_with(&button.path) && el.text.is_some());
        let title = lines.next().expect("visible title");
        let secondary = lines.next().expect("separate visible conversation label");
        assert_eq!(title.text.as_deref(), Some(titles[i]));
        let [tx, ty, tw, th] = title.rect;
        let [sx, sy, sw, sh] = secondary.rect;
        assert!(tw > 0.0 && th > 0.0 && tx >= x - 0.5 && tx + tw <= x + w + 0.5);
        assert!(sw > 0.0 && sh > 0.0 && sx >= x - 0.5 && sx + sw <= x + w + 0.5);
        assert!(ty >= y - 0.5 && ty + th <= sy + 0.5 && sy + sh <= y + h + 0.5);
        let label = secondary.text.as_deref().unwrap();
        assert!(!label.trim().is_empty());
        let name = node(&tree, key)
            .unwrap()
            .get("name")
            .unwrap()
            .as_str()
            .unwrap();
        assert!(name.contains(titles[i]) && name.contains(label));
        label.to_owned()
    })
}

fn exercise(scene: &str, size: (f32, f32), prefix: &str) -> [String; 4] {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let profile = Companion::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    let card = executor.block_on(async {
        handle.skip_onboarding().await.unwrap();
        let card = handle
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        let active = card.id.clone();
        handle
            .update::<CardsSettings>(move |s| s.active_card_id = active)
            .await
            .unwrap();
        for (i, (id, title)) in IDS.into_iter().zip([LONG, LONG, "", "  "]).enumerate() {
            let header = json!({"type":"session", "session":{
                "id":id, "title":title, "created_at":1, "updated_at":1,
                "metadata":{"characterId":card.id}
            }});
            let message = json!({"type":"message", "message":{
                "id":format!("message-{i}"), "session_id":id, "role":"user",
                "content":format!("Transcript number {i}"), "created_at":1, "metadata":{}
            }});
            handle
                .import_session(format!("{header}\n{message}\n").into_bytes())
                .await
                .unwrap();
            if i != 2 {
                handle.set_draft(id, format!("Draft {i}")).await.unwrap();
            }
        }
        handle.activate_session(Some(IDS[3])).await.unwrap();
        card.id
    });
    let mut ui = test_app_with_runtime(scene, size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    let keys = IDS.map(|id| format!("{prefix}{id}"));
    let picker = |ui: &mut Runtime<State>| {
        if scene == "phone" {
            ui.click("mobile-contacts-open");
        }
        until(ui, |tree| node(tree, &keys[0]).is_some());
    };
    opened(&mut ui, 3, "Draft 3");
    picker(&mut ui);
    let titles = [LONG, LONG, UNTITLED, UNTITLED];
    let original = labels(&mut ui, &keys, titles, size);
    for (i, label) in original.iter().enumerate() {
        assert!(
            !original[..i].contains(label),
            "duplicate conversation label"
        );
    }

    let extra = executor
        .block_on(handle.create_session_with_metadata(LONG, json!({"characterId":card})))
        .unwrap();
    let extra_key = format!("{prefix}{}", extra.id);
    until(&mut ui, |tree| node(tree, &extra_key).is_some());
    assert_eq!(labels(&mut ui, &keys, titles, size), original);
    assert!(executor.block_on(handle.delete_session(&extra.id)).unwrap());
    until(&mut ui, |tree| node(tree, &extra_key).is_none());
    assert_eq!(labels(&mut ui, &keys, titles, size), original);

    ui.click(&keys[2]);
    opened(&mut ui, 2, "");
    ui.click("composer");
    ui.key(KeyEvent::from(Key::Text("Draft 2".into())));
    opened(&mut ui, 2, "Draft 2");
    executor
        .block_on(handle.rename_session(IDS[2], LONG))
        .unwrap();
    picker(&mut ui);
    until(&mut ui, |tree| {
        node(tree, &keys[2]).is_some_and(|row| row.to_string().contains(LONG))
    });
    let renamed = [LONG, LONG, LONG, UNTITLED];
    assert_eq!(labels(&mut ui, &keys, renamed, size), original);
    if scene == "phone" {
        ui.click("mobile-overlay-close");
    }
    opened(&mut ui, 2, "Draft 2");
    for i in [0, 1, 3, 2] {
        picker(&mut ui);
        assert_eq!(labels(&mut ui, &keys, renamed, size), original);
        ui.click(&keys[i]);
        opened(&mut ui, i, &format!("Draft {i}"));
    }
    original
}

#[test]
fn classic_and_narrow_contacts_keep_duplicate_conversations_distinct_across_rename() {
    let classic = exercise("legacy", (1100.0, 840.0), "chat-session-");
    let phone = exercise("phone", (320.0, 844.0), "mobile-session-");
    assert_eq!(classic, phone);
}
