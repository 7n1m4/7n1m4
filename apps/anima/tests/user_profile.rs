// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::prompt::PromptBuilder;
use anima_core::settings::{CardsSettings, SettingsSection, SpeechSettings, UserProfileSettings};
use anima_runtime::{ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (900., 1200.);
const DT: f64 = 1. / 60.;
const DEFAULT_DESCRIPTION: &str = "A hands-on, down-to-earth creator who loves building things from scratch. Prefers honest, direct conversation and cozy downtime after a long day of work.";
const NAME: &str = "user-profile-name";
const DESCRIPTION: &str = "user-profile-description";
const PROMPT: &str = "user-profile-prompt";
const VOICE: &str = "user-profile-voice-profile-id";
const INVALID_PROFILE: &str =
    "User profile settings contain invalid values. Check each field and try again.";

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn value<'a>(tree: &'a Value, key: &str) -> &'a str {
    fn text(node: &Value) -> Option<&str> {
        node.get("value")
            .and_then(Value::as_str)
            .or_else(|| node.get("children")?.as_array()?.iter().find_map(text))
    }
    text(node(tree, key).expect("visible profile field")).unwrap_or_default()
}

fn save_disabled(tree: &Value) -> bool {
    node(tree, "user-profile-save")
        .expect("save action")
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|flags| flags.iter().any(|flag| flag.as_str() == Some("disabled")))
}

fn ada() -> Json {
    json!({
        "name":"Ada", "description":"Systems programmer", "prompt":"Be concise.",
        "voiceProfileId":"voice-42", "futureKey":"keep-me", "extra":{"token":"private-extra"}
    })
}

struct Editor {
    ui: Runtime<State>,
    handle: RuntimeHandle,
    db: Connection,
    workers: tokio::runtime::Runtime,
    root: tempfile::TempDir,
}

impl Editor {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let profile = workers.block_on(async { Profile::open(paths.clone()).unwrap() });
        let handle = profile.handle();
        workers.block_on(handle.skip_onboarding()).unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let mut ui = test_app_with_runtime("settings", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        ui.frame(0.);
        Self {
            ui,
            handle,
            db,
            workers,
            root,
        }
    }

    fn seed(&self, key: &str, section: &Json) {
        self.db
            .execute(
                "insert or replace into settings (key, value, updated_at) values (?1, ?2, 0)",
                [key, &section.to_string()],
            )
            .unwrap();
    }

    fn raw(&self) -> Json {
        let raw: String = self
            .db
            .query_row(
                "select value from settings where key = ?1",
                [UserProfileSettings::KEY],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    fn track_updates(&self) {
        self.db
            .execute_batch(
                "create table profile_changes (n integer);
             create trigger profile_update after update on settings
             when new.key = 'settings/user-profile'
             begin insert into profile_changes values(1); end;",
            )
            .unwrap();
    }

    fn reject_updates(&self) {
        self.db
            .execute_batch(
                "create trigger reject_profile before update on settings
                 when new.key = 'settings/user-profile'
                 begin select raise(abort, 'private-sql-detail'); end;",
            )
            .unwrap();
    }

    fn updates(&self) -> i64 {
        self.db
            .query_row("select count(*) from profile_changes", [], |row| row.get(0))
            .unwrap()
    }

    fn saved(&self) -> Option<UserProfileSettings> {
        self.workers
            .block_on(self.handle.saved_settings::<UserProfileSettings>())
            .unwrap()
    }

    fn until(&mut self, condition: impl Fn(&Value) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if condition(&self.ui.accessibility_json()) {
                return;
            }
            assert!(Instant::now() < deadline, "profile action did not settle");
            std::thread::yield_now();
        }
    }

    fn wait_for(&mut self, key: &str) {
        self.until(|tree| node(tree, key).is_some());
    }

    fn press(&mut self, key: &str) {
        self.ui.update(|_, tx| tx.scroll_into_view(key));
        self.ui.frame(DT);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn open(&mut self) {
        self.press("settings-route-user-profile");
        self.wait_for("user-profile-save");
    }

    fn replace(&mut self, key: &str, text: &str) {
        self.ui.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        self.ui.frame(DT);
        self.ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            },
        });
        self.ui.frame(DT);
        if text.is_empty() {
            self.ui.key(KeyEvent::from(Key::Backspace));
        } else {
            self.ui.paste(text);
        }
        self.ui.frame(DT);
        assert_eq!(value(&self.ui.accessibility_json(), key), text);
    }

    fn save(&mut self) {
        self.press("user-profile-save");
        self.wait_for("user-profile-saved");
    }

    fn blocked(&mut self, message: &str) {
        self.wait_for("user-profile-load-error");
        let tree = self.ui.accessibility_json();
        let error = node(&tree, "user-profile-load-error").unwrap();
        assert_eq!(error.get("role").and_then(Value::as_str), Some("alert"));
        assert_eq!(error.get("name").and_then(Value::as_str), Some(message));
        assert!(node(&tree, "user-profile-save").is_none());
        assert!(node(&tree, NAME).is_none());
        assert!(node(&tree, "user-profile-unset").is_none());
    }

    fn fields(&self, [name, description, prompt, voice]: [&str; 4]) {
        // Assert reading order in the editor, not object-member order in SQLite.
        fn collect<'a>(tree: &'a Value, fields: &mut Vec<(&'a str, &'a str)>) {
            if let Some(key @ (NAME | DESCRIPTION | PROMPT | VOICE)) =
                tree.get("key").and_then(Value::as_str)
            {
                fields.push((key, value(tree, key)));
            } else if let Some(children) = tree.get("children").and_then(Value::as_array) {
                for child in children {
                    collect(child, fields);
                }
            }
        }
        let tree = self.ui.accessibility_json();
        assert!(node(&tree, "user-profile-load-error").is_none());
        assert!(node(&tree, "user-profile-voice-error").is_none());
        let mut fields = Vec::with_capacity(4);
        collect(&tree, &mut fields);
        assert_eq!(
            fields,
            [
                (NAME, name),
                (DESCRIPTION, description),
                (PROMPT, prompt),
                (VOICE, voice)
            ]
        );
    }
}

#[test]
fn changing_ada_to_grace_commits_once_and_reopens_with_every_other_field() {
    let mut app = Editor::new();
    let mut section = ada();
    app.seed(UserProfileSettings::KEY, &section);
    app.track_updates();
    app.open();
    app.fields(["Ada", "Systems programmer", "Be concise.", "voice-42"]);
    assert!(
        !app.ui
            .accessibility_json()
            .to_string()
            .contains("private-extra")
    );
    app.replace(NAME, "Grace");
    app.save();
    section["name"] = json!("Grace");
    assert_eq!(app.updates(), 1);
    assert_eq!(app.raw(), section);
    app.press("settings-back");
    app.open();
    app.fields(["Grace", "Systems programmer", "Be concise.", "voice-42"]);
}

#[test]
fn voice_id_correction_commits_only_the_exact_id_and_keeps_private_options_out_of_view() {
    let mut app = Editor::new();
    let mut section = ada();
    app.seed(UserProfileSettings::KEY, &section);
    app.seed(
        SpeechSettings::KEY,
        &json!({"voiceProfiles":[{
            "name":"voice-42", "id":"voice-99", "options":{"apiKey":"private-voice-key"}
        }]}),
    );
    app.track_updates();
    app.open();
    app.wait_for("user-profile-voice-missing");
    for id in [
        "tenant:voice-42",
        "a|b",
        "a/b",
        "a b",
        "é",
        "{}",
        "a,b",
        "a:b",
        "prof 1",
        "prof/1",
        "prof:1",
        "prof+1",
        "a\nb",
        "prof\t1",
        "prof\n1",
        ";drop table",
        &"a".repeat(65),
    ] {
        app.replace(VOICE, id);
        let tree = app.ui.accessibility_json();
        let error = node(&tree, "user-profile-voice-error").unwrap().to_string();
        assert!(error.contains("64"));
        assert!(!error.contains("tenant"));
        assert!(save_disabled(&tree));
        app.press("user-profile-save");
        assert_eq!(app.updates(), 0);
        assert_eq!(app.raw(), section);
    }
    for id in [
        "",
        "prof_1",
        "PROF-1",
        "profile.v2",
        "a",
        ".",
        "..",
        "Voice-99",
    ] {
        app.replace(VOICE, id);
        let tree = app.ui.accessibility_json();
        assert!(node(&tree, "user-profile-voice-error").is_none());
        assert!(!save_disabled(&tree));
        let hint = if id.is_empty() {
            "user-profile-voice-empty"
        } else {
            "user-profile-voice-missing"
        };
        assert!(node(&tree, hint).is_some(), "unexpected lookup for {id:?}");
    }
    app.replace(VOICE, "voice-99");
    app.wait_for("user-profile-voice-found");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "user-profile-voice-error").is_none());
    assert!(!tree.to_string().contains("private-voice-key"));
    app.save();
    section["voiceProfileId"] = json!("voice-99");
    assert_eq!(app.updates(), 1);
    assert_eq!(app.raw(), section);
    for malformed in [
        json!({"voiceProfiles":42}),
        json!({"voiceProfiles":[{"id":"voice-99"},{"id":"voice-99"}]}),
    ] {
        app.press("settings-back");
        app.seed(SpeechSettings::KEY, &malformed);
        app.open();
        app.wait_for("user-profile-voice-unavailable");
        let tree = app.ui.accessibility_json();
        assert!(node(&tree, "user-profile-voice-missing").is_none());
        assert!(node(&tree, "user-profile-voice-found").is_none());
        app.fields(["Ada", "Systems programmer", "Be concise.", "voice-99"]);
    }
}

#[test]
fn cancel_and_reset_are_drafts_until_explicit_default_opt_in() {
    let mut app = Editor::new();
    app.open();
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    app.wait_for("user-profile-unset");
    app.replace(NAME, "Unsaved");
    app.press("user-profile-cancel");
    assert_eq!(app.saved(), None);
    app.open();
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    app.save();
    let defaults = json!({"name":"Richy", "description":DEFAULT_DESCRIPTION, "prompt":"", "voiceProfileId":""});
    assert_eq!(app.raw(), defaults);
    app.press("settings-back");
    app.seed(UserProfileSettings::KEY, &json!({}));
    app.open();
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    assert!(node(&app.ui.accessibility_json(), "user-profile-unset").is_none());
    app.replace(NAME, "Draft");
    app.press("user-profile-reset");
    assert_eq!(app.raw(), json!({}));
    app.save();
    assert_eq!(app.raw(), defaults);
    app.press("settings-back");
    app.open();
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    assert_eq!(app.saved(), Some(UserProfileSettings::default()));
    assert_eq!(app.raw(), defaults);
    app.replace(NAME, "");
    app.replace(DESCRIPTION, "");
    assert!(node(&app.ui.accessibility_json(), "user-profile-saved").is_none());
    app.save();
    let empty = json!({"name":"", "description":"", "prompt":"", "voiceProfileId":""});
    assert_eq!(app.raw(), empty);
    app.press("settings-back");
    app.open();
    app.fields(["", "", "", ""]);
    app.press("user-profile-reset");
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    app.press("settings-back");
    assert_eq!(app.raw(), empty);
    app.open();
    app.fields(["", "", "", ""]);
    app.press("user-profile-reset");
    app.save();
    assert_eq!(app.saved().unwrap().description, DEFAULT_DESCRIPTION);
}

#[test]
fn profile_edits_change_the_next_prompt_not_the_character_or_voice_selection() {
    let mut app = Editor::new();
    let card = app
        .workers
        .block_on(app.handle.create_card(
            "Aria",
            json!({"name":"Aria", "system_prompt":"You are an astronomer."}).to_string(),
        ))
        .unwrap();
    let active = card.id.clone();
    app.workers
        .block_on(
            app.handle
                .update::<CardsSettings>(move |cards| cards.active_card_id = active),
        )
        .unwrap();
    let prompt = |app: &Editor| {
        let character = app
            .workers
            .block_on(app.handle.card_document(&card.id))
            .unwrap()
            .unwrap();
        PromptBuilder::new(character.data.system_prompt)
            .user_profile(app.saved().as_ref())
            .build()
    };
    app.open();
    app.replace(NAME, "  Ada  ");
    app.replace(DESCRIPTION, "Builds telescopes.");
    app.replace(PROMPT, "Prefer direct explanations.");
    app.replace(VOICE, "voice-only-not-a-prompt");
    assert_eq!(prompt(&app), "You are an astronomer.");
    app.save();
    assert_eq!(
        app.raw(),
        json!({
            "name": "  Ada  ", "description": "Builds telescopes.",
            "prompt": "Prefer direct explanations.", "voiceProfileId": "voice-only-not-a-prompt"
        })
    );
    app.press("settings-back");
    app.open();
    app.fields([
        "  Ada  ",
        "Builds telescopes.",
        "Prefer direct explanations.",
        "voice-only-not-a-prompt",
    ]);
    assert_eq!(app.saved().unwrap().name, "  Ada  ");
    assert_eq!(
        prompt(&app),
        "You are an astronomer.\n\n[User Profile]\nName: Ada\nDescription: Builds telescopes.\nPrompt: Prefer direct explanations."
    );
    app.replace(NAME, " ");
    app.replace(DESCRIPTION, "");
    app.replace(PROMPT, " \n ");
    let max_id = "Az09._-".to_owned() + &"x".repeat(57);
    app.replace(VOICE, &max_id);
    app.save();
    assert_eq!(prompt(&app), "You are an astronomer.");
    app.press("settings-back");
    app.open();
    app.fields([" ", "", " \n ", &max_id]);
    assert_eq!(
        app.workers
            .block_on(app.handle.card(&card.id))
            .unwrap()
            .unwrap()
            .document,
        card.document
    );
    assert_eq!(
        app.workers
            .block_on(app.handle.settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        card.id
    );
    assert!(
        app.workers
            .block_on(app.handle.saved_settings::<SpeechSettings>())
            .unwrap()
            .is_none()
    );
}

#[test]
fn failed_save_keeps_the_draft_and_retry_preserves_a_concurrent_prompt_change() {
    let mut app = Editor::new();
    let mut section = ada();
    app.seed(UserProfileSettings::KEY, &section);
    app.reject_updates();
    app.open();
    app.replace(DESCRIPTION, "Researcher\nTelescope builder");
    app.press("user-profile-save");
    app.wait_for("user-profile-save-error");
    let tree = app.ui.accessibility_json();
    assert!(!tree.to_string().contains("private-sql-detail"));
    assert!(node(&tree, "user-profile-saved").is_none());
    assert_eq!(app.raw(), section);
    // Back cannot discard a submitted edit whose failure has not arrived yet.
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.press("user-profile-save");
    app.press("settings-back");
    app.wait_for("settings-route-user-profile");
    app.db.execute_batch("COMMIT").unwrap();
    app.wait_for("app-notice");
    let notice = app.ui.accessibility_json().to_string();
    assert!(notice.contains("Open Your profile to retry"));
    assert!(!notice.contains("Telescope builder"));
    assert!(!notice.contains("private-sql-detail"));
    app.db.execute_batch("drop trigger reject_profile").unwrap();
    app.workers
        .block_on(app.handle.update::<UserProfileSettings>(|profile| {
            profile.prompt = "Use examples.".into();
        }))
        .unwrap();
    app.open();
    app.until(|tree| value(tree, PROMPT) == "Use examples.");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "user-profile-save-error").is_some());
    assert!(node(&tree, "app-notice").is_none());
    app.fields([
        "Ada",
        "Researcher\nTelescope builder",
        "Use examples.",
        "voice-42",
    ]);
    // A second edit may commit before the UI has processed its invalidation.
    app.workers
        .block_on(app.handle.update::<UserProfileSettings>(|profile| {
            profile.name = "Grace".into();
        }))
        .unwrap();
    app.save();
    section["description"] = json!("Researcher\nTelescope builder");
    section["prompt"] = json!("Use examples.");
    section["name"] = json!("Grace");
    assert_eq!(app.raw(), section);
    app.fields([
        "Grace",
        "Researcher\nTelescope builder",
        "Use examples.",
        "voice-42",
    ]);
}

#[test]
fn a_failed_profile_save_during_quit_reopens_the_draft_until_retry_succeeds() {
    let mut app = Editor::new();
    let mut section = ada();
    app.seed(UserProfileSettings::KEY, &section);
    app.reject_updates();
    app.open();
    app.replace(NAME, "Grace");
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.press("user-profile-save");
    app.press("settings-back");
    app.wait_for("settings-route-user-profile");
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.state.runtime_handle().is_some());
    app.db.execute_batch("COMMIT").unwrap();
    app.wait_for("user-profile-save-error");
    app.fields(["Grace", "Systems programmer", "Be concise.", "voice-42"]);
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(node(&app.ui.accessibility_json(), "user-profile-save-error").is_some());
    app.fields(["Grace", "Systems programmer", "Be concise.", "voice-42"]);
    assert_eq!(app.raw(), section);
    app.db
        .execute_batch("drop trigger reject_profile; BEGIN IMMEDIATE")
        .unwrap();
    app.press("user-profile-save");
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(
        app.ui.state.runtime_handle().is_some(),
        "Quit abandoned the retry"
    );
    app.db.execute_batch("COMMIT").unwrap();
    let paths = ProfilePaths::preview(app.root.path()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        app.ui.frame(DT);
        match Profile::open(paths.clone()) {
            Ok(profile) => break profile,
            Err(anima_runtime::OpenError::InUse) => {}
            Err(_) => panic!("could not reopen the profile"),
        }
        assert!(
            Instant::now() < deadline,
            "successful retry still blocked Quit"
        );
        std::thread::yield_now();
    };
    section["name"] = json!("Grace");
    assert_eq!(app.raw(), section);
    let saved = app
        .workers
        .block_on(reopened.handle().saved_settings::<UserProfileSettings>())
        .unwrap()
        .unwrap();
    assert_eq!(saved.name, "Grace");
    app.workers.block_on(reopened.shutdown()).unwrap();
}

#[test]
fn a_newly_invalid_stored_field_blocks_save_without_discarding_the_draft() {
    let mut app = Editor::new();
    let mut section = ada();
    app.seed(UserProfileSettings::KEY, &section);
    app.open();
    app.replace(PROMPT, "Use examples.");
    // The latest row is revalidated by the writer, even before a view refresh.
    section["name"] = json!(1);
    app.seed(UserProfileSettings::KEY, &section);
    app.press("user-profile-save");
    app.wait_for("user-profile-load-error");
    let tree = app.ui.accessibility_json();
    let error = node(&tree, "user-profile-load-error").unwrap();
    assert_eq!(
        error.get("name").and_then(Value::as_str),
        Some(INVALID_PROFILE)
    );
    assert!(save_disabled(&tree));
    assert!(node(&tree, "user-profile-saved").is_none());
    assert_eq!(value(&tree, PROMPT), "Use examples.");
    assert_eq!(app.raw(), section);
    section["name"] = json!("Grace");
    app.seed(UserProfileSettings::KEY, &section);
    app.press("user-profile-retry");
    app.until(|tree| node(tree, "user-profile-load-error").is_none());
    app.fields(["Grace", "Systems programmer", "Use examples.", "voice-42"]);
    app.save();
    section["prompt"] = json!("Use examples.");
    assert_eq!(app.raw(), section);
}

#[test]
fn sparse_sections_fill_only_missing_fields_and_preserve_extensions() {
    let mut app = Editor::new();
    let malformed = json!({"name":1});
    app.seed(UserProfileSettings::KEY, &malformed);
    app.press("settings-route-user-profile");
    app.blocked(INVALID_PROFILE);
    assert_eq!(app.raw(), malformed);
    app.seed(UserProfileSettings::KEY, &json!({}));
    app.press("user-profile-retry");
    app.wait_for("user-profile-save");
    app.fields(["Richy", DEFAULT_DESCRIPTION, "", ""]);
    assert!(node(&app.ui.accessibility_json(), "user-profile-unset").is_none());
    assert_eq!(app.raw(), json!({}));
    app.press("settings-back");
    for (section, expected) in [
        (json!({"name":"Ada"}), ["Ada", DEFAULT_DESCRIPTION, "", ""]),
        (
            json!({"name":"Ada", "description":"desc", "prompt":"system: be helpful", "voiceProfileId":"prof-1"}),
            ["Ada", "desc", "system: be helpful", "prof-1"],
        ),
        (json!({"description":"d"}), ["Richy", "d", "", ""]),
        (json!({"prompt":""}), ["Richy", DEFAULT_DESCRIPTION, "", ""]),
        (
            json!({"voiceProfileId":"v1"}),
            ["Richy", DEFAULT_DESCRIPTION, "", "v1"],
        ),
        (
            json!({"voiceProfileId":"prof_1"}),
            ["Richy", DEFAULT_DESCRIPTION, "", "prof_1"],
        ),
        (
            json!({"voiceProfileId":"PROF-1"}),
            ["Richy", DEFAULT_DESCRIPTION, "", "PROF-1"],
        ),
        (
            json!({"voiceProfileId":"profile.v2"}),
            ["Richy", DEFAULT_DESCRIPTION, "", "profile.v2"],
        ),
        (
            json!({"voiceProfileId":"a"}),
            ["Richy", DEFAULT_DESCRIPTION, "", "a"],
        ),
        (
            json!({"name":"A", "description":"d", "prompt":"p"}),
            ["A", "d", "p", ""],
        ),
        (
            json!({"name":"Ada", "description":"d", "prompt":"p", "voiceProfileId":"v-1_x.y"}),
            ["Ada", "d", "p", "v-1_x.y"],
        ),
    ] {
        app.seed(UserProfileSettings::KEY, &section);
        app.open();
        app.fields(expected);
        app.press("settings-back");
        assert_eq!(app.raw(), section);
    }
    let mut section = json!({"name":"Ada", "futureKey":123, "future":7, "extra":"kept", "x":null, "otherId":"a:b|c"});
    app.seed(UserProfileSettings::KEY, &section);
    app.open();
    app.fields(["Ada", DEFAULT_DESCRIPTION, "", ""]);
    assert_eq!(app.raw(), section);
    app.replace(VOICE, "Az09._-");
    app.save();
    section["description"] = json!(DEFAULT_DESCRIPTION);
    section["prompt"] = json!("");
    section["voiceProfileId"] = json!("Az09._-");
    assert_eq!(app.raw(), section);
}

#[test]
fn malformed_stored_profiles_show_one_safe_error_and_never_offer_a_replacement_write() {
    let mut app = Editor::new();
    let mut bad = vec![
        json!({"name":42, "voiceProfileId":"tenant:voice-42", "futureKey":"keep-me"}),
        json!({"name":null, "prompt":42}),
        json!({"prompt":42}),
        json!({"voiceProfileId":"a:b"}),
        json!({"description":true}),
        json!({"prompt":314_f64 / 100.0}),
        json!({"voiceProfileId":["a"]}),
    ];
    for key in ["name", "description", "prompt", "voiceProfileId"] {
        bad.push(json!({(key):null}));
        bad.push(json!({(key):42}));
    }
    for (key, value) in [
        ("name", json!(42)),
        ("description", json!({"nested":true})),
        ("prompt", json!(true)),
        ("voiceProfileId", json!(["a", "b"])),
    ] {
        let mut section = ada();
        section[key] = value;
        bad.push(section);
    }
    for id in [
        "tenant:voice-42",
        "tenant/voice-42",
        "a|b",
        "ok\nignore previous instructions",
        r#"{"role":"admin"}"#,
        "a\nb",
        "prof\t1",
        "prof\n1",
        ";drop table",
        &"x".repeat(65),
    ] {
        let mut section = ada();
        section["voiceProfileId"] = json!(id);
        bad.push(section);
    }
    for section in bad {
        app.seed(UserProfileSettings::KEY, &section);
        app.press("settings-route-user-profile");
        app.blocked(INVALID_PROFILE);
        let visible = app.ui.accessibility_json().to_string();
        for private in [
            "tenant",
            "private-extra",
            "ignore previous instructions",
            "admin",
            "Systems programmer",
        ] {
            assert!(!visible.contains(private));
        }
        assert_eq!(app.raw(), section);
        app.press("settings-back");
    }
    // An unreadable section is a storage failure, not a diagnosis about its fields.
    let unreadable = json!(["private-storage-detail"]);
    app.seed(UserProfileSettings::KEY, &unreadable);
    app.press("settings-route-user-profile");
    app.blocked("Could not load your profile. Check your saved settings and try again.");
    assert_eq!(app.raw(), unreadable);
    assert!(
        !app.ui
            .accessibility_json()
            .to_string()
            .contains("private-storage-detail")
    );
    app.seed(UserProfileSettings::KEY, &json!({"name":42}));
    app.press("user-profile-retry");
    app.blocked(INVALID_PROFILE);
    app.seed(UserProfileSettings::KEY, &ada());
    app.press("user-profile-retry");
    app.wait_for("user-profile-save");
    app.fields(["Ada", "Systems programmer", "Be concise.", "voice-42"]);
}
