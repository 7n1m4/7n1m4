// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::CardsSettings;
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

#[path = "support/capture.rs"]
mod capture;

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
    pump(ui, "conversation", |ui| ready(&ui.accessibility_json()));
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

    let unnamed = open_label(&ui, &keys[2], UNTITLED);
    ui.click(&format!("chat-rename-open-{}", IDS[2]));
    until(&mut ui, |tree| node(tree, TITLE).is_some());
    type_title(&mut ui, "Temporary title");
    assert_editor_identity(&mut ui, &unnamed);
    ui.click(CANCEL);
    until(&mut ui, |tree| node(tree, &keys[2]).is_some());
    assert_eq!(open_label(&ui, &keys[2], UNTITLED), unnamed);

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

const TITLE: &str = "chat-rename-title";
const SAVE: &str = "chat-rename-save";
const CANCEL: &str = "chat-rename-cancel";
const DT: f64 = 1. / 60.;

fn type_title(ui: &mut Runtime<State>, text: &str) {
    ui.key(Key::Text(text.into()).into());
    ui.frame(DT);
}

fn review_title(ui: &mut Runtime<State>, current: &str, replacement: &str) {
    until(ui, |tree| node(tree, TITLE).is_some());
    ui.settle_all();
    ui.frame(0.);
    let elements = ui.elements();
    let field = elements
        .iter()
        .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(TITLE))
        .unwrap();
    assert!(elements.iter().any(|e| {
        e.focused
            && !e.exiting
            && !e.flying
            && e.path
                .strip_prefix(field.path.as_str())
                .is_some_and(|tail| tail.starts_with('/'))
            && e.edit_range == Some([0, current.len()])
    }));
    assert!(
        node(&ui.accessibility_json(), TITLE)
            .unwrap()
            .to_string()
            .contains(current)
    );
    type_title(ui, replacement);
}

fn open_label(ui: &Runtime<State>, key: &str, title: &str) -> String {
    let tree = ui.accessibility_json();
    let label = node(&tree, key)
        .unwrap()
        .get("name")
        .unwrap()
        .as_str()
        .unwrap();
    let (original, identity) = label.rsplit_once(", ").unwrap();
    assert_eq!(original, title);
    assert!(!identity.is_empty());
    assert!(
        ui.elements()
            .iter()
            .any(|e| !e.exiting && !e.flying && e.text.as_deref() == Some(identity))
    );
    label.to_owned()
}

fn assert_editor_identity(ui: &mut Runtime<State>, original: &str) {
    ui.settle_all();
    ui.frame(0.);
    let tree = ui.accessibility_json();
    let editor = node(&tree, "chat-rename-editor").unwrap();
    assert_eq!(editor.get("name").and_then(Value::as_str), Some(original));
    let (_, identity) = original.rsplit_once(", ").unwrap();
    let elements = ui.elements();
    let group = elements
        .iter()
        .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some("chat-rename-editor"))
        .unwrap();
    assert!(
        elements.iter().any(|e| {
            !e.exiting
                && !e.flying
                && e.path.starts_with(&group.path)
                && e.text.as_deref() == Some(identity)
                && e.visible[2] > 0.
                && e.visible[3] > 0.
        }),
        "missing visible identity {identity}"
    );
}

fn rename_inactive(phone: bool) {
    let (scene, size, prefix, capture_name) = if phone {
        ("phone", (320., 844.), "mobile-session-", "cs1-phone")
    } else {
        ("legacy", (1100., 840.), "chat-session-", "cs1-classic")
    };
    let root = tempfile::tempdir().unwrap();
    let profile = Companion::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (a, b) = executor.block_on(async {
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
        for (i, id) in IDS[..2].iter().enumerate() {
            let header = json!({"type":"session", "session":{
                "id":id, "title":"Harbor", "created_at":1, "updated_at":i + 1,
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
        }
        handle.activate_session(Some(IDS[0])).await.unwrap();
        (
            handle.session(IDS[0]).await.unwrap().unwrap(),
            handle.session(IDS[1]).await.unwrap().unwrap(),
        )
    });
    let mut ui = test_app_with_runtime(scene, size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    let open = format!("{prefix}{}", b.id);
    let rename = format!("chat-rename-open-{}", b.id);
    let stored = || {
        executor
            .block_on(handle.session(&b.id))
            .unwrap()
            .unwrap()
            .title
    };
    let returned = |ui: &mut Runtime<State>, title: &str| {
        until(ui, |tree| {
            node(tree, TITLE).is_none()
                && node(tree, &open).is_some_and(|row| row.to_string().contains(title))
        });
        ui.frame(DT);
        assert_eq!(ui.presented_focus_key(), Some(open.as_str()));
        assert_eq!(stored(), title);
        assert_eq!(
            executor
                .block_on(handle.active_session())
                .unwrap()
                .unwrap()
                .id,
            a.id
        );
    };
    opened(&mut ui, 0, "");
    ui.click("composer");
    ui.key(Key::Text("Unsent from A".into()).into());
    ui.frame(DT);
    if phone {
        ui.set_safe_area([44., 0., 34., 0.]);
        ui.frame(DT);
        ui.click("mobile-contacts-open");
    }
    until(&mut ui, |tree| node(tree, &rename).is_some());
    let original = open_label(&ui, &open, "Harbor");
    ui.click(&rename);
    review_title(&mut ui, "Harbor", "Project notes");
    if phone {
        ui.set_keyboard_inset(300.);
    }
    ui.frame(DT);
    assert_editor_identity(&mut ui, &original);
    if phone {
        for key in [TITLE, SAVE, CANCEL] {
            let [x, y, w, h] = ui
                .elements()
                .iter()
                .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
                .unwrap()
                .rect;
            assert!(
                x >= -0.5 && y >= 43.5 && x + w <= 320.5 && y + h <= 544.5,
                "{key}"
            );
            assert!(w >= 48. && h >= 48. && ui.find(key).is_some(), "{key}");
        }
    }
    capture::save(
        &mut ui,
        "ANIMA_CS_CAPTURE_DIR",
        "chat-rename-editor",
        capture_name,
    );
    ui.click(SAVE);
    returned(&mut ui, "Project notes");
    if phone {
        ui.set_keyboard_inset(0.);
        ui.frame(DT);
    }
    ui.click(&rename);
    review_title(&mut ui, "Project notes", "   ");
    ui.key(Key::Enter.into());
    until(&mut ui, |tree| {
        node(tree, "chat-rename-error").is_some() && node(tree, TITLE).is_some()
    });
    ui.click(CANCEL);
    returned(&mut ui, "Project notes");
    ui.click(&rename);
    review_title(&mut ui, "Project notes", "Do not keep");
    ui.key(if phone { Key::BrowserBack } else { Key::Escape }.into());
    returned(&mut ui, "Project notes");

    ui.click(&rename);
    review_title(&mut ui, "Project notes", "Obsolete draft");
    executor
        .block_on(handle.rename_session(&b.id, "External title"))
        .unwrap();
    ui.key(Key::Enter.into());
    until(&mut ui, |tree| {
        node(tree, "chat-rename-error").is_some() && node(tree, TITLE).is_none()
    });
    assert_eq!(stored(), "External title");
    ui.click(&rename);
    review_title(&mut ui, "External title", "Recovered");
    ui.key(Key::Enter.into());
    returned(&mut ui, "Recovered");

    if !phone {
        ui.click(&rename);
        review_title(&mut ui, "Recovered", "Discarded");
        let (x, y) = ui.find(SAVE).unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.frame(DT);
        assert!(ui.pressing());
        let activate = |ui: &mut Runtime<State>, key: String| {
            ui.update(move |_, tx| {
                tx.focus(key, true);
            });
            ui.frame(DT);
            ui.key(Key::Enter.into());
            ui.frame(DT);
        };
        activate(&mut ui, CANCEL.into());
        returned(&mut ui, "Recovered");
        activate(&mut ui, rename.clone());
        review_title(&mut ui, "Recovered", "Deliberate");
        assert_eq!(ui.find(SAVE), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(DT);
        let tree = ui.accessibility_json();
        assert!(node(&tree, TITLE).is_some() && node(&tree, "chat-rename-saving").is_none());
        assert_eq!(stored(), "Recovered");
        ui.click(SAVE);
        returned(&mut ui, "Deliberate");
    } else {
        ui.click("mobile-overlay-close");
    }
    opened(&mut ui, 0, "Unsent from A");
    assert_eq!(
        executor
            .block_on(handle.session(&a.id))
            .unwrap()
            .unwrap()
            .title,
        "Harbor"
    );
}

#[test]
fn classic_renames_inactive_conversations_without_reusing_held_save() {
    rename_inactive(false);
}

#[test]
fn contacts_renames_inactive_conversations_above_the_keyboard() {
    rename_inactive(true);
}

fn chat_host<T>(
    ui: &mut Runtime<State>,
    detached: bool,
    action: impl FnOnce(&mut Runtime<State>) -> T,
) -> T {
    if detached {
        ui.with_window("conversation", action)
            .expect("detached chat was lost")
    } else {
        action(ui)
    }
}

fn pump(ui: &mut Runtime<State>, stage: &str, ready: impl Fn(&mut Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        ui.frame(DT);
        if ready(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "rename did not settle: {stage}");
        std::thread::yield_now();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RenameHost {
    Attached,
    LastDetached,
    VisibleCompanion,
}

fn rename_during_close(host: RenameHost, retry: bool) {
    use anima_runtime::settings::{
        ChatWindowMode, ChatWindowPlacement, ChatWindowSettings, SettingsError,
    };
    use std::sync::mpsc;

    let detached = host != RenameHost::Attached;
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Companion::open(paths.clone()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (active, target) = executor.block_on(async {
        let handle = profile.handle();
        handle.skip_onboarding().await.unwrap();
        let card = handle
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        let metadata = json!({"characterId":card.id});
        let a = handle
            .create_session_with_metadata("Harbor", metadata.clone())
            .await
            .unwrap();
        let b = handle
            .create_session_with_metadata("Harbor", metadata)
            .await
            .unwrap();
        handle.activate_session(Some(&a.id)).await.unwrap();
        handle
            .set_draft(&a.id, "Unsent at close".into())
            .await
            .unwrap();
        if detached {
            handle
                .update::<CardsSettings>(move |s| s.active_card_id = card.id)
                .await
                .unwrap();
            handle
                .update::<anima_core::settings::ControlStripSettings>(|s| s.chat_open = true)
                .await
                .unwrap();
            handle
                .update::<ChatWindowSettings>(|w| {
                    w.mode = ChatWindowMode::Legacy;
                    w.placement = ChatWindowPlacement::Free;
                    w.legacy_sessions_collapsed = false;
                })
                .await
                .unwrap();
        }
        (a.id, b.id)
    });
    let size = (1100., 840.);
    let mut ui = if detached {
        executor.block_on(profile.shutdown()).unwrap();
        anima_app::preview_app(root.path().to_owned())
            .unwrap()
            .headless_runtime_with_on_ready(size, Env::new(true, 1.))
    } else {
        test_app_with_runtime("legacy", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.))
    };
    if detached {
        pump(&mut ui, "Free Classic startup", |ui| {
            ui.shared_window_keys().contains(&"conversation")
        });
    }
    let rename = format!("chat-rename-open-{target}");
    let open = format!("chat-session-{target}");
    let draft = |tree: &Value| {
        node(tree, "composer")
            .and_then(|c| c.get("value"))
            .and_then(Value::as_str)
            == Some("Unsent at close")
    };
    let wait_chat =
        |ui: &mut Runtime<State>, stage: &str, ready: &dyn Fn(&Runtime<State>, &Value) -> bool| {
            pump(ui, stage, |ui| {
                chat_host(ui, detached, |chat| {
                    if detached {
                        chat.frame(DT);
                    }
                    ready(chat, &chat.accessibility_json())
                })
            });
        };
    wait_chat(&mut ui, "active draft and inactive Rename", &|_, tree| {
        draft(tree) && node(tree, &rename).is_some()
    });
    let original = chat_host(&mut ui, detached, |chat| open_label(chat, &open, "Harbor"));
    if host == RenameHost::LastDetached {
        assert_eq!(ui.request_close(), rune::CloseResponse::Defer);
        ui.frame(DT);
    }
    chat_host(&mut ui, detached, |chat| {
        let elements = chat.elements();
        let button = elements
            .iter()
            .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(rename.as_str()))
            .unwrap_or_else(|| panic!("missing live Rename button {rename}"));
        assert!(
            !button.disabled && !button.inert && button.visible[2] > 0. && button.visible[3] > 0.,
            "{rename} not actionable: disabled={}, inert={}, visible={:?}",
            button.disabled,
            button.inert,
            button.visible
        );
        chat.click(&rename);
    });
    wait_chat(&mut ui, "inline editor", &|_, tree| {
        node(tree, TITLE).is_some()
    });
    chat_host(&mut ui, detached, |chat| {
        review_title(chat, "Harbor", "Safe passage");
        assert_editor_identity(chat, &original);
    });

    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_rename BEFORE UPDATE OF title ON sessions
         WHEN NEW.title = 'Safe passage' BEGIN SELECT RAISE(ABORT,'rename rejected'); END;",
    )
    .unwrap();
    // Rune dispatches Enter on the next frame. Hold the profile writer until
    // close sees the submitted rename, then reject the gate without saving settings.
    let writer = ui.state.runtime_handle().unwrap();
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, blocked) = mpsc::sync_channel(1);
    let timeout = Duration::from_secs(8);
    let barrier = executor.spawn(async move {
        let result = writer
            .update_favorites_checked(move |_| {
                entered.send(()).unwrap();
                blocked.recv_timeout(timeout).expect("writer not released");
                Err(SettingsError::Invalid)
            })
            .await;
        assert!(matches!(result, Err(SettingsError::Invalid)));
    });
    ready.recv_timeout(timeout).expect("writer not acquired");
    chat_host(&mut ui, detached, |chat| {
        chat.key(Key::Enter.into());
        chat.frame(DT);
        assert_editor_identity(chat, &original);
        assert!(
            chat.elements().iter().any(|el| {
                !el.exiting
                    && !el.flying
                    && el.key.as_deref() == Some("chat-rename-saving")
                    && el.visible[2] > 0.
                    && el.visible[3] > 0.
            }),
            "expected a visible saving status for {original} before close"
        );
    });
    let companion_visible = |ui: &Runtime<State>| {
        ui.elements().iter().any(|el| {
            !el.exiting
                && !el.flying
                && el.key.as_deref() == Some("stage-backdrop")
                && el.visible[2] > 0.
                && el.visible[3] > 0.
        })
    };
    match host {
        RenameHost::Attached => assert_eq!(
            ui.request_quit(rune::QuitReason::User),
            rune::QuitResponse::Defer
        ),
        RenameHost::LastDetached => assert!(!ui.request_close_window("conversation")),
        RenameHost::VisibleCompanion => assert!(companion_visible(&ui)),
    }
    release.send(()).unwrap();
    executor.block_on(barrier).unwrap();
    let failed = |tree: &Value| {
        node(tree, "chat-rename-error").is_some_and(|error| {
            error
                .to_string()
                .contains("Could not rename this conversation. Try again.")
        }) && node(tree, TITLE).is_some_and(|n| n.to_string().contains("Safe passage"))
            && node(tree, "chat-rename-saving").is_none()
            && draft(tree)
    };
    wait_chat(&mut ui, "failed write restored with draft", &|_, tree| {
        failed(tree)
    });
    chat_host(&mut ui, detached, |chat| {
        assert_editor_identity(chat, &original)
    });
    if host == RenameHost::VisibleCompanion {
        for key in [Key::Escape, Key::BrowserBack] {
            ui.key(key.into());
            ui.frame(DT);
            assert!(companion_visible(&ui));
            chat_host(&mut ui, detached, |chat| {
                chat.frame(DT);
                assert!(
                    failed(&chat.accessibility_json()),
                    "primary Back discarded the detached draft"
                );
                assert_editor_identity(chat, &original);
            });
        }
    }
    executor.block_on(async {
        let handle = ui.state.runtime_handle().unwrap();
        assert_eq!(
            handle.session(&target).await.unwrap().unwrap().title,
            "Harbor"
        );
        assert_eq!(handle.active_session().await.unwrap().unwrap().id, active);
    });
    db.execute_batch("DROP TRIGGER reject_rename").unwrap();
    drop(db);
    let expected = if retry { "Safe passage" } else { "Harbor" };
    chat_host(&mut ui, detached, |chat| {
        chat.click(if retry { SAVE } else { CANCEL })
    });
    wait_chat(
        &mut ui,
        "recovered title and Open row focus",
        &|chat, tree| {
            node(tree, TITLE).is_none()
                && node(tree, &open).is_some_and(|row| row.to_string().contains(expected))
                && chat.presented_focus_key() == Some(open.as_str())
                && draft(tree)
        },
    );

    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert_eq!(
        ui.request_quit(rune::QuitReason::User),
        rune::QuitResponse::Defer
    );
    pump(&mut ui, "profile ownership release", |ui| {
        assert!(node(&ui.accessibility_json(), "retry-close").is_none());
        if ui.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
        }
    });
    drop(ownership);
    let reopened = Companion::open(paths).unwrap();
    drop(ui);
    executor.block_on(async {
        let handle = reopened.handle();
        assert_eq!(
            handle.session(&target).await.unwrap().unwrap().title,
            expected
        );
        assert_eq!(handle.active_session().await.unwrap().unwrap().id, active);
        assert_eq!(handle.draft(&active).await.unwrap(), "Unsent at close");
    });
}
#[test]
fn failed_rename_at_quit_retains_the_draft_for_a_persisted_retry() {
    rename_during_close(RenameHost::Attached, true);
}

#[test]
fn cancelling_failed_rename_allows_quit_without_replaying_the_write() {
    rename_during_close(RenameHost::Attached, false);
}

#[test]
fn detached_classic_recovers_failed_last_close_and_refocuses_its_renamed_row() {
    rename_during_close(RenameHost::LastDetached, true);
}

#[test]
fn primary_escape_and_back_preserve_failed_detached_rename_until_child_retry() {
    rename_during_close(RenameHost::VisibleCompanion, true);
}
