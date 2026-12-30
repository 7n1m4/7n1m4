// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{CardsSettings, SettingsSection, StageModelSettings};
use anima_runtime::ProfilePaths;
use rune::rune_json::Value as Node;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

const SIZE: (f32, f32) = (880., 1600.);
const FRAME: f64 = 1. / 60.;

fn entry(id: &str, format: &str) -> Value {
    json!({"id":id,"format":format,"name":"Aria","source":"file","file":"private.vrm","url":"",
        "expressionCapabilities":[{"rawKey":"happy","label":"Happy","usable":true,"capExtra":true},
                                  {"rawKey":"angry","label":"Angry","usable":false}],
        "motionCapabilities":[{"rawKey":"wave","label":"Wave"},{"rawKey":"clap","usable":false}],
        "rowExtra":{"author":"local"}})
}

fn catalog() -> Value {
    let mut sibling = entry("vrm-2", "vrm");
    sibling["expressionCapabilities"] = json!([{"rawKey":"Bravo"}]);
    json!({"modelId":"vrm-1", "catalog":[entry("vrm-1", "vrm"),sibling], "sectionExtra":"keep"})
}

// Profile catalog metadata, not bundled models or playable assets.
fn named(id: &str, format: &str, name: &str) -> Value {
    let mut row = entry(id, format);
    row["name"] = json!(name);
    row
}

fn saved_vrm() -> Value {
    json!({"modelId":"preset-vrm-1", "catalog":[
        named("preset-vrm-1", "vrm", "VRM preset 1"),
        named("preset-live2d-1", "live2d-zip", "Live2D preset 1")
    ], "vendor":{"keep":true}})
}

fn find<'a>(node: &'a Node, key: &str) -> Option<&'a Node> {
    if node.get("key").and_then(Node::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find(child, key))
}

struct Panel {
    ui: Runtime<State>,
    db: rusqlite::Connection,
    _dir: tempfile::TempDir,
    _workers: tokio::runtime::Runtime,
}

impl Panel {
    fn new(section: Value) -> Self {
        let mut p = Self::hub(section);
        p.press("settings-route-stage-models");
        p.settle();
        p
    }

    fn hub(section: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let runtime =
            workers.block_on(async { anima_runtime::Runtime::open(paths.clone()).unwrap() });
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute(
            "INSERT INTO settings(key,value,updated_at) VALUES (?1,?2,0)",
            rusqlite::params![StageModelSettings::KEY, section.to_string()],
        )
        .unwrap();
        let ui = test_app_with_runtime("settings", SIZE, runtime)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        let mut p = Self {
            ui,
            db,
            _dir: dir,
            _workers: workers,
        };
        p.wait("settings-route-stage-models");
        p
    }

    fn display(&mut self) {
        self.press("settings-route-mdl-display-models");
        self.until(|p| p.has("display-models-reload") && !p.has("display-models-busy"));
    }

    fn refresh_display(&mut self) {
        self.press("display-models-reload");
        self.until(|p| !p.has("display-models-busy"));
    }

    fn hold(&mut self, key: &str) -> (f32, f32) {
        self.focus(key);
        self.ui.settle_all();
        self.ui.frame(FRAME);
        let (x, y) = self.ui.find(key).unwrap();
        self.ui.pointer_down(x, y);
        self.ui.frame(FRAME);
        assert!(self.ui.pressing());
        (x, y)
    }

    fn stage_choice(&mut self, key: &str, id: &str) {
        self.until(|p| {
            !p.has("display-models-busy")
                && find(&p.ui.accessibility_json(), key)
                    .is_some_and(|node| node.to_string().contains(id))
        });
    }

    fn raw(&self) -> (Value, i64) {
        let (json, stamp): (String, i64) = self
            .db
            .query_row(
                "SELECT value,updated_at FROM settings WHERE key=?1",
                [StageModelSettings::KEY],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        (serde_json::from_str(&json).unwrap(), stamp)
    }

    fn replace_section(&self, section: Value) {
        self.db
            .execute(
                "UPDATE settings SET value=?1,updated_at=0 WHERE key=?2",
                rusqlite::params![section.to_string(), StageModelSettings::KEY],
            )
            .unwrap();
    }

    fn has(&self, key: &str) -> bool {
        find(&self.ui.accessibility_json(), key).is_some()
    }

    fn visible(&self, text: &str) -> bool {
        self.ui.accessibility_json().to_string().contains(text)
    }

    fn state(&self, key: &str, state: &str) -> bool {
        find(&self.ui.accessibility_json(), key)
            .unwrap()
            .get("states")
            .and_then(Node::as_array)
            .is_some_and(|states| states.iter().any(|value| value.as_str() == Some(state)))
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(FRAME);
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "model editor did not settle");
            std::thread::yield_now();
        }
    }

    fn wait(&mut self, key: &str) {
        self.until(|p| p.has(key));
    }

    fn settle(&mut self) {
        self.until(|p| p.has("model-customizer-reload") && !p.has("model-customizer-busy"));
    }

    fn focus(&mut self, key: &str) {
        assert!(self.has(key), "missing control: {key}");
        let key = key.to_owned();
        self.ui.update(move |_, tx| {
            tx.scroll_into_view(key.clone());
            tx.focus(key, true);
        });
        self.ui.frame(FRAME);
    }

    fn enter(&mut self) {
        self.ui.key(KeyEvent::from(Key::Enter));
        self.ui.frame(FRAME);
    }

    fn press(&mut self, key: &str) {
        self.focus(key);
        self.enter();
    }

    fn save(&mut self, key: &str) {
        self.press(key);
        self.wait("model-customizer-saved");
    }

    fn reload(&mut self) {
        self.press("model-customizer-reload");
        self.settle();
    }

    fn input(&mut self, key: &str, value: &str) {
        self.focus(key);
        self.ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
        });
        self.ui.frame(FRAME);
        self.ui.key(KeyEvent::from(Key::Backspace));
        self.ui.frame(FRAME);
        if !value.is_empty() {
            self.ui.key(KeyEvent::from(Key::Text(value.to_owned())));
            self.ui.frame(FRAME);
        }
    }

    fn field(&self, key: &str) -> String {
        let tree = self.ui.accessibility_json();
        find(find(&tree, key).unwrap(), "input")
            .unwrap()
            .get("value")
            .and_then(Node::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

#[test]
fn display_default_refreshes_the_stage_without_replacing_a_character_override() {
    let mut section = catalog();
    let mut p = Panel::hub(section.clone());
    let h = p.ui.state.runtime_handle().unwrap();
    let id = p._workers.block_on(async {
        h.skip_onboarding().await.unwrap();
        let card = h
            .create_card("Aster", r#"{"name":"Aster"}"#.into())
            .await
            .unwrap();
        let active = card.id.clone();
        h.update::<CardsSettings>(move |s| s.active_card_id = active)
            .await
            .unwrap();
        card.id
    });
    p.display();
    p.stage_choice("display-models-profile", "vrm-1");
    p.input("display-model-search", "VRM-2");
    assert!(!p.has("display-model-select-0"));
    p.press("display-model-select-1");
    assert!(p.state("display-model-select-1", "checked"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("display-models-save");
    p.wait("display-models-saved");
    p.stage_choice("display-models-profile", "vrm-2");
    section["modelId"] = json!("vrm-2");
    assert_eq!(p.raw().0, section);
    let bound = p
        ._workers
        .block_on(
            h.update_card(
                &id,
                None,
                json!({
                    "name":"Aster", "extensions":{"airi":{
                        "active_state":{"displayModelId":"vrm-2"},
                        "modules":{"displayModelId":"vrm-1"}, "displayModelId":"unknown"
                    }}
                })
                .to_string(),
            ),
        )
        .unwrap();
    p.stage_choice("display-models-override", "vrm-2");
    p.press("display-models-reset");
    p.press("display-model-select-0");
    p.press("display-models-save");
    p.wait("display-models-saved");
    p.stage_choice("display-models-override", "vrm-2");
    section["modelId"] = json!("vrm-1");
    assert_eq!(p.raw().0, section);
    assert_eq!(
        p._workers.block_on(h.card(&id)).unwrap().unwrap().document,
        bound.document
    );
    assert!(!p.visible("private.vrm"));
}

#[test]
fn rejected_display_choice_survives_back_without_retargeting_the_replacement() {
    let mut section = catalog();
    let mut p = Panel::hub(section.clone());
    p.display();
    p.wait("display-models-no-character");
    p.press("display-model-select-1");
    section["catalog"][1]["file"] = json!("PRIVATE-replacement.vrm");
    p.replace_section(section.clone());
    p.press("display-models-save");
    p.wait("display-models-error");
    p.press("settings-back");
    p.display();
    assert!(p.has("display-models-review") && p.has("display-models-error"));
    assert!(p.state("display-models-save", "disabled"));
    assert!(!p.visible("PRIVATE-replacement"));
    p.press("display-models-discard");
    p.wait("display-model-select-1");
    assert!(!p.has("display-models-review") && !p.has("display-models-error"));
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn display_distinguishes_empty_local_catalog_from_load_failure_and_filtered_results() {
    let mut p = Panel::hub(json!({"catalog":[]}));
    p.display();
    assert!(p.has("display-models-empty") && !p.has("display-models-error"));
    p.press("display-models-filter-spine");
    assert!(p.has("display-models-no-match") && !p.has("display-models-empty"));
    p.press("display-models-reset");
    assert!(p.has("display-models-empty"));
    p.replace_section(json!({"catalog":"PRIVATE-invalid"}));
    p.press("display-models-reload");
    p.wait("display-models-error");
    assert!(!p.visible("PRIVATE-invalid"));
    assert!(!p.has("display-models-empty") && !p.has("display-models-default"));
    let section = catalog();
    p.replace_section(section.clone());
    p.press("display-models-reload");
    p.wait("display-model-select-0");
    p.press("display-models-filter-mmd");
    assert!(p.has("display-models-no-match") && !p.has("display-models-empty"));
    p.press("display-models-reset");
    p.press("display-model-select-1");
    p.press("settings-back");
    p.display();
    assert!(p.state("display-model-select-0", "checked") && !p.has("display-models-review"));
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn display_search_intersects_format_and_preserves_the_original_row_identity() {
    let section = json!({"catalog":[
        named("vrm-default", "vrm", "Default VRM"),
        named("preset-live2d-1", "live2d-zip", "Live2D preset 1"),
        named("preset-vrm-1", "vrm", "VRM preset 1"),
        named("preset-vrm-2", "vrm", "VRM preset 2"),
        named("preset-live2d-2", "live2d-directory", "Live2D preset 2"),
        named("d-vrm", "vrm", "Alpha Vrm"),
        named("d-live", "live2d-zip", "Beta Live"),
        named("d-spine", "spine-zip", "Gamma Spine"),
        named("d-pmx", "pmx-zip", "Delta PMX"),
        named("d-pmd", "pmd", "Echo PMD")
    ]});
    let mut p = Panel::hub(section.clone());
    p.display();
    let rows = |p: &Panel, expected: &[usize]| {
        let tree = p.ui.accessibility_json();
        for (index, row) in section["catalog"].as_array().unwrap().iter().enumerate() {
            let button = find(&tree, &format!("display-model-select-{index}"));
            assert_eq!(button.is_some(), expected.contains(&index), "{row}");
            if let Some(button) = button {
                let label = button.to_string();
                assert!(
                    label.contains(row["name"].as_str().unwrap())
                        && label.contains(row["id"].as_str().unwrap())
                );
            }
        }
    };
    assert!(p.state("display-models-filter-all", "checked"));
    p.input("display-model-search", "Default");
    rows(&p, &[0]);
    p.input("display-model-search", "ALPHA");
    rows(&p, &[5]);
    p.input("display-model-search", "  d-spine  ");
    rows(&p, &[7]);
    p.input("display-model-search", "preset 2");
    rows(&p, &[3, 4]);
    p.input("display-model-search", "no such avatar");
    assert!(p.has("display-models-no-match"));
    p.input("display-model-search", "");
    rows(&p, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    p.press("display-models-filter-vrm");
    assert!(
        p.state("display-models-filter-vrm", "checked")
            && !p.state("display-models-filter-all", "checked")
    );
    rows(&p, &[0, 2, 3, 5]);
    p.input("display-model-search", "beta");
    rows(&p, &[]);
    assert!(p.has("display-models-no-match") && !p.visible("Beta Live") && !p.visible("Alpha Vrm"));
    p.input("display-model-search", "");
    p.press("display-models-filter-live2d");
    rows(&p, &[1, 4, 6]);
    p.press("display-models-filter-spine");
    rows(&p, &[7]);
    p.press("display-models-filter-mmd");
    rows(&p, &[8, 9]);
    assert!(p.visible("MMD · PMX ZIP") && p.visible("MMD · PMD"));
    p.press("display-models-filter-all");
    rows(&p, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(p.raw(), (section.clone(), 0));
    let mut unsupported = section;
    unsupported["catalog"][9]["format"] = json!("fbx");
    p.replace_section(unsupported.clone());
    p.refresh_display();
    assert!(p.has("display-models-error") && p.state("display-model-select-9", "disabled"));
    assert!(p.visible("FBX is not supported") && p.visible("VRM, Live2D, Spine or MMD"));
    assert_eq!(p.raw(), (unsupported, 0));
}

#[test]
fn display_distinguishes_supported_families_by_painted_shape_and_accessible_format() {
    let formats = [
        ("d-vrm", "vrm", "VRM"),
        ("d-live", "live2d-zip", "Live2D ZIP"),
        ("d-spine", "spine-zip", "Spine ZIP"),
        ("d-pmx", "pmx-zip", "MMD · PMX ZIP"),
        ("d-pmd", "pmd", "MMD · PMD"),
    ];
    let section =
        json!({"modelId":"d-live", "catalog":formats.map(|(id, kind, _)| entry(id, kind))});
    let mut p = Panel::hub(section.clone());
    p.display();
    let tree = p.ui.accessibility_json();
    let mut shapes = Vec::new();
    for (index, (id, _, label)) in formats.into_iter().enumerate() {
        let key = format!("display-model-select-{index}");
        let radio = find(&tree, &key).unwrap();
        assert_eq!(
            radio.get("name").and_then(Node::as_str),
            Some(format!("Choose Aria · {label} · {id}").as_str())
        );
        assert!(radio.to_string().contains("Not available locally"));
        assert_eq!(p.state(&key, "checked"), id == "d-live");
        // Transparent subtree capture compares silhouettes, not theme colors or icon keys.
        let shape =
            p.ui.capture_subtree_pixels(&format!("display-model-icon-{index}"))
                .unwrap()
                .with_rgba(|_, _, bytes| {
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|px| px[3] >= 128)
                        .collect::<Vec<_>>()
                })
                .unwrap();
        assert!(shape.contains(&true) && shape.contains(&false), "{label}");
        if id == "d-pmd" {
            assert_eq!(shapes.last(), Some(&shape), "PMD and PMX share MMD's cue");
        } else {
            assert!(!shapes.contains(&shape), "reused silhouette for {label}");
            shapes.push(shape);
        }
    }
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn display_does_not_infer_a_selection_for_missing_blank_unknown_or_malformed_ids() {
    let mut section = saved_vrm();
    section.as_object_mut().unwrap().remove("modelId");
    let mut p = Panel::hub(section.clone());
    p.display();
    for id in [
        None,
        Some(json!("")),
        Some(json!("ghost-model")),
        Some(json!(42)),
    ] {
        if let Some(id) = id {
            section["modelId"] = id;
            p.replace_section(section.clone());
            p.refresh_display();
        }
        assert!(p.visible("VRM preset 1"));
        assert!(
            !p.state("display-model-select-0", "checked")
                && !p.state("display-model-select-1", "checked")
        );
        let malformed = section["modelId"] == 42;
        assert_eq!(p.has("display-models-error"), malformed);
        assert_eq!(p.state("display-model-select-0", "disabled"), malformed);
        assert!(!p.has("display-models-save"));
        assert_eq!(p.raw(), (section.clone(), 0));
    }
}

#[test]
fn failed_display_reload_preserves_only_a_read_only_snapshot_and_retry_replaces_it() {
    let mut section = json!({"modelId":"preset-live2d-2", "catalog":[
        named("preset-live2d-2", "live2d-zip", "Live2D preset 2"),
        named("vrm-default", "vrm", "Default VRM")
    ]});
    let mut p = Panel::hub(section.clone());
    p.display();
    p.press("display-model-select-1");
    p.replace_section(json!({"catalog":"hunter2"}));
    p.refresh_display();
    assert!(
        p.has("display-models-error") && p.has("display-models-stale") && !p.visible("hunter2")
    );
    assert!(p.visible("Live2D preset 2") && p.state("display-model-select-0", "checked"));
    assert!(!p.state("display-model-select-1", "checked") && p.visible("Review: Default VRM"));
    for key in [
        "display-models-save",
        "display-model-select-0",
        "display-model-customize-1",
    ] {
        assert!(p.state(key, "disabled"));
    }
    assert!(!p.state("display-models-reload", "disabled"));
    section["catalog"][0]["name"] = json!("Fresh Model");
    p.replace_section(section.clone());
    p.refresh_display();
    assert!(p.visible("Fresh Model") && !p.visible("Live2D preset 2"));
    assert!(!p.has("display-models-error") && !p.has("display-models-stale"));
    assert!(
        p.state("display-model-select-1", "checked") && !p.state("display-models-save", "disabled")
    );
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("settings-back");
    p.replace_section(json!({"catalog":"hunter2"}));
    p.display();
    assert!(
        p.has("display-models-error") && !p.has("display-models-stale") && !p.visible("hunter2")
    );
    assert!(!p.has("display-model-select-1"));
    p.replace_section(section);
    p.refresh_display();
    assert!(p.visible("Default VRM") && !p.has("display-models-error"));
}

#[test]
fn display_refused_throwing_and_unreadable_writes_keep_the_committed_choice_and_safe_draft() {
    for failure in ["refusal", "storage", "reread", "lost_target"] {
        let mut section = saved_vrm();
        let mut p = Panel::hub(section.clone());
        p.display();
        p.press("display-model-select-1");
        if failure == "reread" {
            // Keep the reviewed row and saved ID intact so the guarded write
            // reaches the typed section read, which must reject its sibling.
            section["catalog"][0]["format"] = json!({"private":"hunter2"});
            p.replace_section(section.clone());
        } else if failure == "lost_target" {
            section["catalog"] = json!("hunter2");
            p.replace_section(section.clone());
        } else {
            let reject = if failure == "refusal" {
                "IGNORE"
            } else {
                "ABORT,'hunter2'"
            };
            p.db.execute_batch(&format!("CREATE TRIGGER reject_default BEFORE UPDATE ON settings
                WHEN NEW.key='settings/stage-model' AND json_extract(NEW.value, '$.modelId')='preset-live2d-1'
                BEGIN SELECT RAISE({reject}); END;")).unwrap();
        }
        p.press("display-models-save");
        p.wait("display-models-error");
        assert!(
            p.state("display-model-select-0", "checked")
                && !p.state("display-model-select-1", "checked")
        );
        assert!(p.visible("Review: Live2D preset 1") && !p.visible("hunter2"));
        assert!(!p.has("display-models-saved") && !p.state("display-models-reload", "disabled"));
        assert_eq!(p.raw(), (section.clone(), 0));
        match failure {
            "refusal" => assert!(
                p.state("display-models-save", "disabled") && p.visible("Discard this choice")
            ),
            "storage" => {
                assert!(p.visible("not saved") && !p.state("display-models-save", "disabled"));
                p.db.execute_batch("DROP TRIGGER reject_default").unwrap();
                p.press("display-models-save");
                p.wait("display-models-saved");
                assert_eq!(p.raw().0["modelId"], "preset-live2d-1");
            }
            "lost_target" => {
                // The save must locate the reviewed row before it can decode
                // the section. Only an explicit reload diagnoses its shape.
                assert!(p.visible("Discard this choice"));
                assert!(p.state("display-models-save", "disabled"));
                assert!(!p.has("display-models-stale"));
                p.refresh_display();
                assert!(p.visible("malformed") && p.has("display-models-stale"));
                assert!(p.state("display-model-select-0", "checked"));
                assert!(p.visible("Review: Live2D preset 1") && !p.visible("hunter2"));
                assert!(p.state("display-models-save", "disabled"));
                assert!(!p.has("display-models-saved"));
                assert_eq!(p.raw(), (section, 0));
            }
            _ => assert!(p.visible("malformed") && !p.has("display-models-saved")),
        }
    }
}

#[test]
fn pending_display_save_locks_the_review_until_its_exact_model_is_acknowledged() {
    let mut section = saved_vrm();
    let mut p = Panel::hub(section.clone());
    p.display();
    p.press("display-model-select-1");
    p.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    p.press("display-models-save");
    p.wait("display-models-busy");
    for key in [
        "display-models-reload",
        "display-model-select-0",
        "display-model-customize-0",
        "display-models-save",
        "display-models-discard",
    ] {
        assert!(p.state(key, "disabled"));
    }
    p.press("display-model-select-0");
    p.press("display-models-reload");
    assert!(p.visible("Review: Live2D preset 1") && !p.has("display-models-saved"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.db.execute_batch("COMMIT").unwrap();
    p.until(|p| p.has("display-models-saved") && !p.has("display-models-busy"));
    assert!(p.visible("Selected Live2D preset 1") && p.state("display-model-select-1", "checked"));
    assert!(!p.state("display-models-reload", "disabled") && !p.has("display-models-review"));
    section["modelId"] = json!("preset-live2d-1");
    assert_eq!(p.raw().0, section);
}

#[test]
fn reselecting_the_saved_display_model_requires_review_and_acknowledges_a_real_write() {
    let section = saved_vrm();
    let mut p = Panel::hub(section.clone());
    p.display();
    assert!(p.state("display-model-select-0", "checked"));
    p.press("display-model-select-0");
    assert!(p.visible("Review: VRM preset 1") && !p.state("display-models-save", "disabled"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("display-models-save");
    p.wait("display-models-saved");
    assert!(p.visible("Selected VRM preset 1") && !p.has("display-models-error"));
    let (saved, stamp) = p.raw();
    assert_eq!(saved, section);
    assert!(stamp > 0);
}

#[test]
fn display_customizes_exact_filtered_rows_without_switching_the_profile_or_an_existing_review() {
    let mut section = saved_vrm();
    section["catalog"][1]["expressionCapabilities"] = json!([{"rawKey":"Live Wink"}]);
    let mut alpha = named("d1", "vrm", "Alpha VRM");
    alpha["expressionCapabilities"] = json!([{"rawKey":"Alpha Bow"}]);
    let rows = section["catalog"].as_array_mut().unwrap();
    rows.push(alpha);
    rows.push(named("vrm-default", "vrm", "Default VRM"));
    let mut p = Panel::hub(section.clone());
    p.display();
    p.press("display-model-select-1");
    p.press("display-models-filter-vrm");
    p.input("display-model-search", "Alpha");
    p.press("display-model-customize-2");
    p.settle();
    assert!(p.visible("Alpha VRM · d1") && p.visible("Alpha Bow") && !p.visible("Live Wink"));
    assert!(!p.has("display-models") && !p.has("model-stage-default") && !p.has("model-choose"));
    p.press("settings-back");
    p.until(|p| p.ui.presented_focus_key() == Some("display-model-customize-2"));
    assert_eq!(p.field("display-model-search"), "Alpha");
    assert!(
        p.state("display-models-filter-vrm", "checked") && p.visible("Review: Live2D preset 1")
    );
    assert!(!p.has("model-customizer") && p.visible("Alpha VRM"));
    p.press("display-models-reset");
    p.press("display-model-customize-1");
    p.settle();
    assert!(
        p.visible("Live2D preset 1 · preset-live2d-1")
            && p.visible("Live Wink")
            && !p.visible("Alpha Bow")
    );
    p.press("settings-back");
    p.wait("display-model-customize-3");
    p.until(|p| !p.has("display-models-busy"));
    p.press("display-model-customize-3");
    p.settle();
    assert!(
        p.visible("Default VRM · vrm-default") && p.visible("Happy") && !p.visible("Live Wink")
    );
    p.save("model-use-0");
    section["catalog"][3]["expressionCapabilities"][0]["usable"] = json!(false);
    p.reload();
    assert!(p.visible("Default VRM · vrm-default") && p.visible("Emotions (0/2)"));
    p.press("settings-back");
    p.until(|p| p.ui.presented_focus_key() == Some("display-model-customize-3"));
    assert!(p.visible("Review: Live2D preset 1") && !p.state("display-models-save", "disabled"));
    assert_eq!(p.raw().0, section);
}

#[test]
fn a_held_display_action_cannot_select_customize_or_save_a_replacement() {
    let mut section = saved_vrm();
    let mut p = Panel::hub(section.clone());
    p.display();
    for key in ["display-model-select-1", "display-model-customize-1"] {
        let (x, y) = p.hold(key);
        let replacement = if key == "display-model-select-1" {
            "Next"
        } else {
            "Last"
        };
        section["catalog"][1]["name"] = json!(replacement);
        p.replace_section(section.clone());
        p.refresh_display();
        assert!(p.visible(replacement));
        p.ui.pointer_up(x, y);
        p.ui.frame(FRAME);
        assert!(!p.has("model-customizer") && !p.has("display-models-review"));
        assert!(p.state("display-model-select-0", "checked"));
    }
    p.press("display-model-select-1");
    let (x, y) = p.hold("display-models-save");
    p.press("display-model-select-0");
    assert!(p.visible("Review: VRM preset 1"));
    p.ui.pointer_up(x, y);
    p.ui.frame(FRAME);
    assert!(!p.has("display-models-busy") && !p.has("display-models-saved"));
    assert!(p.visible("Review: VRM preset 1"));
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn display_customizer_rejects_a_same_id_substitution_on_entry_and_reload_and_does_not_focus_it_on_back()
 {
    let mut section = saved_vrm();
    let mut p = Panel::hub(section.clone());
    p.display();
    section["catalog"][1]["file"] = json!("hunter2.zip");
    section["catalog"][1]["expressionCapabilities"] = json!([{"rawKey":"Replacement"}]);
    p.replace_section(section.clone());
    p.press("display-model-customize-1");
    p.settle();
    assert!(p.has("model-customizer-error") && p.visible("changed or was removed"));
    p.reload();
    assert!(p.has("model-customizer-error") && !p.has("model-choose") && !p.has("model-browse"));
    assert!(!p.has("model-use-0") && !p.visible("Replacement") && !p.visible("hunter2"));
    p.press("settings-back");
    p.until(|p| p.has("display-model-customize-1") && !p.has("display-models-busy"));
    assert_ne!(
        p.ui.presented_focus_key(),
        Some("display-model-customize-1")
    );
    p.press("display-model-customize-1");
    p.settle();
    assert!(p.visible("Replacement") && !p.has("model-customizer-error"));
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn an_intentional_no_body_does_not_inherit_a_default_but_an_explicit_card_pick_takes_effect() {
    let mut p = Panel::hub(catalog());
    let h = p.ui.state.runtime_handle().unwrap();
    let card = p._workers.block_on(async {
        h.skip_onboarding().await.unwrap();
        let document = json!({"spec":"chara_card_v3", "spec_version":"3.0", "data":{
            "name":"Companion", "creator":"Anima Onboarding", "extensions":{"airi":{
                "active_state":{"displayModelId":""}, "modules":{"displayModelId":""}
            }}
        }});
        let card = h
            .create_card("Companion", document.to_string())
            .await
            .unwrap();
        let active = card.id.clone();
        h.update::<CardsSettings>(move |settings| settings.active_card_id = active)
            .await
            .unwrap();
        card
    });
    p.display();
    p.stage_choice("display-models-no-body", "Choose a model");
    p.press("display-model-select-1");
    p.press("display-models-save");
    p.wait("display-models-saved");
    p.stage_choice("display-models-no-body", "Choose a model");
    assert_eq!(p.raw().0["modelId"], "vrm-2");
    assert_eq!(
        p._workers
            .block_on(h.card(&card.id))
            .unwrap()
            .unwrap()
            .document,
        card.document
    );
    p.press("settings-back");
    p.press("settings-route-stage-models");
    p.settle();
    assert!(
        p.has("model-customizer-empty")
            && !p.has("model-customizer-selected")
            && !p.visible("Bravo")
    );
    p.press("settings-back");
    p._workers
        .block_on(h.select_card_model(&card.id, "vrm-1"))
        .unwrap();
    p.display();
    p.stage_choice("display-models-override", "vrm-1");
    assert!(!p.has("display-models-no-body") && p.state("display-model-select-1", "checked"));
    p.press("settings-back");
    p.press("settings-route-stage-models");
    p.settle();
    assert!(p.visible("Aria · vrm-1") && p.visible("Happy") && !p.visible("Bravo"));
}

#[test]
fn expression_and_motion_filters_commit_by_raw_key_without_replacing_the_catalog() {
    let mut expected = catalog();
    expected["catalog"][0]["expressionCapabilities"] = json!([
        {"rawKey":"Joy","label":"Joy","usable":true,"capExtra":"keep-cap"},
        {"rawKey":"Fcl_ALL_Angry","usable":false}
    ]);
    let mut p = Panel::new(expected.clone());
    assert!(p.visible("Emotions (1/2)") && p.visible("Joy") && !p.visible("Fcl_ALL_Angry"));
    assert!(!p.visible("private.vrm"));
    p.press("model-all");
    assert!(p.visible("Fcl_ALL_Angry") && !p.state("model-use-1", "checked"));
    p.press("model-usable");
    assert!(!p.visible("Fcl_ALL_Angry"));
    assert_eq!(p.raw(), (expected.clone(), 0));
    p.press("model-all");
    p.save("model-use-1");
    expected["catalog"][0]["expressionCapabilities"][1]["usable"] = json!(true);
    p.reload();
    assert!(p.visible("Emotions (2/2)") && p.state("model-use-1", "checked"));
    assert_eq!(p.raw().0, expected);
    p.press("model-rename-0");
    p.input("model-label", "Changed");
    p.press("model-cancel-label");
    assert!(!p.has("model-label") && p.visible("Joy"));
    assert_eq!(p.raw().0, expected);
    p.press("model-rename-0");
    p.input("model-label", "Happy");
    p.enter();
    p.wait("model-customizer-saved");
    expected["catalog"][0]["expressionCapabilities"][0]["label"] = json!("Happy");
    p.reload();
    assert!(p.visible("Happy") && p.visible("Raw key: Joy"));
    assert_eq!(p.raw().0, expected);
    p.press("model-rename-0");
    p.input("model-label", "   ");
    p.save("model-save-label");
    expected["catalog"][0]["expressionCapabilities"][0]["label"] = json!("Joy");
    p.reload();
    assert!(p.visible("Joy") && !p.visible("Happy") && p.visible("Raw key: Joy"));
    assert_eq!(p.raw().0, expected);
    p.press("model-motions");
    assert!(p.visible("Motions (1/2)") && p.visible("Wave") && !p.visible("clap"));
    p.press("model-all");
    p.save("model-use-1");
    expected["catalog"][0]["motionCapabilities"][1]["usable"] = json!(true);
    p.reload();
    p.press("model-motions");
    assert!(p.visible("Motions (2/2)") && p.visible("clap") && p.state("model-use-1", "checked"));
    assert_eq!(p.raw().0, expected);
}

#[test]
fn renamed_filter_spans_tabs_and_blank_and_missing_labels_fall_back_to_raw_keys() {
    let mut section = catalog();
    let model = &mut section["catalog"][0];
    model["expressionCapabilities"] = json!([{"rawKey":"Joy","label":"Happy Joy"},{"rawKey":"Calm","label":"Calm"},{"rawKey":"Fcl_ALL_Angry","usable":false}]);
    model["motionCapabilities"] = json!([{"rawKey":"Wave","label":"Wave"}]);
    let mut p = Panel::new(section.clone());
    assert!(!p.visible("Fcl_ALL_Angry"));
    p.press("model-all");
    assert!(p.visible("Fcl_ALL_Angry") && !p.state("model-use-2", "checked"));
    p.press("model-usable");
    assert!(!p.visible("Fcl_ALL_Angry") && p.visible("Calm"));
    p.press("model-renamed");
    assert!(p.visible("Happy Joy") && !p.visible("Calm"));
    p.press("model-rename-0");
    p.input("model-label", "Changed");
    p.press("settings-back");
    assert!(p.visible("Happy Joy") && !p.has("model-label"));
    p.press("model-motions");
    assert!(p.visible("No motions match filters") && !p.visible("Wave"));
    p.press("model-renamed");
    assert!(p.visible("Wave") && p.visible("Motions (1/1)"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("model-emotions");
    p.press("model-rename-0");
    p.input("model-label", "  Bright  ");
    p.enter();
    p.wait("model-customizer-saved");
    assert_eq!(
        p.raw().0["catalog"][0]["expressionCapabilities"][0],
        json!({"rawKey":"Joy","label":"Bright"})
    );
    section["catalog"][0]["expressionCapabilities"] =
        json!([{"rawKey":"Joy","label":""},{"rawKey":"Blink"}]);
    p.replace_section(section.clone());
    p.reload();
    assert!(p.visible("Blink") && p.visible("Emotions (2/2)"));
    p.press("model-renamed");
    assert!(p.visible("No expressions match filters") && !p.visible("Blink") && !p.visible("Joy"));
    assert_eq!(p.raw(), (section, 0));
    p.press("model-show-all");
    p.press("model-usable");
    p.save("model-use-1");
    assert!(!p.visible("Blink"));
    p.press("model-all");
    assert!(p.visible("Blink") && !p.state("model-use-1", "checked"));
    assert_eq!(
        p.raw().0["catalog"][0]["expressionCapabilities"][1],
        json!({"rawKey":"Blink","usable":false})
    );
}

#[test]
fn missing_id_requires_explicit_selection_and_switching_models_never_changes_playback_selection() {
    let mut section = catalog();
    section["modelId"] = json!("missing-model");
    section["catalog"][0]["expressionCapabilities"] = json!([
        {"rawKey":"Joy","label":"Joy","usable":true,"capExtra":"keep-cap"},
        {"rawKey":"Fcl_ALL_Angry","usable":false}
    ]);
    let mut p = Panel::new(section.clone());
    assert!(p.has("model-customizer-empty") && !p.has("model-emotions") && !p.visible("Joy"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("model-select-0");
    p.wait("model-emotions");
    assert!(p.visible("Joy") && p.visible("Emotions (1/2)"));
    p.save("model-use-0");
    section["catalog"][0]["expressionCapabilities"][0]["usable"] = json!(false);
    assert_eq!(p.raw().0, section);
    assert!(p.visible("Emotions (0/2)") && !p.visible("Joy"));
    p.press("model-choose");
    p.press("model-select-1");
    p.wait("model-emotions");
    assert!(p.visible("Bravo") && p.visible("Emotions (1/1)") && !p.visible("Joy"));
    p.reload();
    assert!(p.visible("Bravo") && p.visible("Emotions (1/1)") && !p.visible("Joy"));
    assert_eq!(p.raw().0, section);
    assert!(p.ui.file_dialog().is_none());
}

#[test]
fn making_default_vrm_the_stage_default_requires_an_explicit_save_and_survives_reload() {
    let mut vrm = entry("vrm-default", "vrm");
    vrm["name"] = json!("Default VRM");
    let mut section = json!({"catalog":[vrm]});
    let mut p = Panel::new(section.clone());
    p.press("model-select-0");
    p.wait("model-stage-default");
    assert!(!p.state("model-stage-default", "selected"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.save("model-stage-default");
    assert!(p.visible("Selected Default VRM as the stage default."));
    assert!(p.state("model-stage-default", "selected"));
    section["modelId"] = json!("vrm-default");
    assert_eq!(p.raw().0, section);
    p.reload();
    assert!(
        p.state("model-stage-default", "selected") && p.state("model-stage-default", "disabled")
    );
    assert!(!p.has("model-customizer-saved") && p.ui.file_dialog().is_none());
}

#[test]
fn choosing_live2d_moves_only_the_saved_default_and_preserves_intervening_settings() {
    let mut live = entry("preset-live2d-1", "live2d-zip");
    live["name"] = json!("Live2D preset 1");
    live["file"] = json!("private.zip");
    let mut section =
        json!({"modelId":"preset-vrm-1", "catalog":[entry("preset-vrm-1", "vrm"),live]});
    let mut p = Panel::new(section.clone());
    p.press("model-choose");
    assert!(p.has("model-default-indicator-0") && !p.has("model-default-indicator-1"));
    p.press("model-select-1");
    p.wait("model-stage-default");
    assert!(!p.state("model-stage-default", "selected"));
    section["extra"] = json!("keep-me");
    section["scale"] = json!(1.5);
    section["catalog"][0]["rowExtra"]["newer"] = json!(true);
    p.replace_section(section.clone());
    p.save("model-stage-default");
    section["modelId"] = json!("preset-live2d-1");
    assert_eq!(p.raw().0, section);
    assert!(p.visible("Selected Live2D preset 1 as the stage default."));
    assert!(p.state("model-stage-default", "selected") && !p.has("model-customizer-error"));
    p.press("model-choose");
    assert!(p.has("model-default-indicator-1") && !p.has("model-default-indicator-0"));
    assert!(!p.visible("private.zip"));
}

#[test]
fn a_replaced_asset_cannot_take_the_reviewed_models_place_as_stage_default() {
    let mut section = catalog();
    let mut p = Panel::new(section.clone());
    p.press("model-choose");
    p.press("model-select-1");
    p.wait("model-stage-default");
    section["catalog"][1]["file"] = json!("unreviewed.vrm");
    p.replace_section(section.clone());
    p.press("model-stage-default");
    p.wait("model-customizer-error");
    assert!(p.visible("changed or was removed") && !p.visible("unreviewed.vrm"));
    assert!(!p.has("model-customizer-saved") && !p.state("model-stage-default", "selected"));
    assert_eq!(p.raw(), (section, 0));
    p.press("model-choose");
    assert!(p.has("model-default-indicator-0") && !p.has("model-default-indicator-1"));
}

#[test]
fn customizer_rejects_unknown_formats_before_selection_and_recovers_on_reload() {
    let mut section = json!({"modelId":"", "catalog":[
        named("first", "vrm", "Aria"), named("unknown", "fbx", "PRIVATE-character")
    ]});
    let mut p = Panel::new(section.clone());
    assert!(p.visible("does not support") && !p.visible("PRIVATE-"));
    assert!(!p.has("model-select-1") && !p.has("model-browse"));
    assert!(!p.has("model-stage-default") && !p.has("model-emotions"));
    assert_eq!(p.raw(), (section.clone(), 0));

    section["catalog"][1] = named("second", "spine-zip", "Aria");
    p.replace_section(section.clone());
    p.reload();
    assert!(p.has("model-select-0") && p.has("model-select-1"));
    assert!(p.visible("VRM") && p.visible("Spine ZIP"));
    assert!(!p.state("model-select-0", "selected") && !p.state("model-select-1", "selected"));
    p.press("model-select-1");
    p.wait("model-emotions");
    p.press("model-choose");
    assert!(p.state("model-select-1", "selected") && !p.state("model-select-0", "selected"));
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn unreadable_stage_default_keeps_catalog_names_visible_but_no_selection_or_write_target() {
    let mut alpha = entry("d1", "vrm");
    alpha["name"] = json!("Alpha VRM");
    let mut section = json!({"modelId":{"secret":"hunter2"}, "catalog":[alpha]});
    let mut p = Panel::new(section.clone());
    assert!(p.has("model-customizer-error") && p.visible("stage default could not be read"));
    assert!(p.visible("Alpha VRM") && !p.visible("hunter2") && !p.visible("private.vrm"));
    assert!(!p.has("model-default-indicator-0") && !p.has("model-stage-default"));
    assert!(!p.state("model-select-0", "selected") && p.state("model-select-0", "disabled"));
    assert_eq!(p.raw(), (section.clone(), 0));
    section["modelId"] = json!("d1");
    p.replace_section(section);
    p.reload();
    assert!(p.state("model-stage-default", "selected") && !p.has("model-customizer-error"));
}

#[test]
fn empty_malformed_and_ambiguous_catalogs_never_write_and_reload_recovers_without_exposing_data() {
    let mut p = Panel::new(json!({}));
    for empty in [json!({}), json!({"catalog":null}), json!({"catalog":[]})] {
        p.replace_section(empty.clone());
        p.reload();
        assert!(p.has("model-customizer-empty") && !p.has("model-customizer-error"));
        assert_eq!(p.raw(), (empty, 0));
    }
    for (field, value) in [
        (
            "expressionCapabilities",
            json!([{"rawKey":42,"label":"Joy","usable":true}]),
        ),
        (
            "expressionCapabilities",
            json!([
                {"rawKey":"Joy","label":"Joy","usable":true},
                {"rawKey":42,"label":"Bad","usable":true}
            ]),
        ),
        (
            "expressionCapabilities",
            json!([{"rawKey":"Joy"},{"rawKey":123}]),
        ),
        (
            "expressionCapabilities",
            json!([{"rawKey":"Joy","label":7}]),
        ),
        ("expressionCapabilities", json!([42])),
        (
            "expressionCapabilities",
            json!([{"rawKey":"Joy","usable":"yes"}]),
        ),
        ("expressionCapabilities", json!("nope")),
        ("motionCapabilities", json!(42)),
        ("outfits", json!([{"defaultEnabled":"yes"}])),
        ("outfits", json!([{"icon":7}])),
        ("outfits", json!([{"id":7,"name":"Casual"}])),
        ("outfits", json!([{"meshes":[1]}])),
        ("outfits", json!([{"meshes":"Body"}])),
        ("outfits", json!([{"name":7}])),
        ("outfits", json!(["x"])),
        ("outfits", json!([{"tag":7}])),
        ("outfits", json!("nope")),
        ("vfxMappings", json!({"fire":[1]})),
        ("vfxMappings", json!({"fire":"rage"})),
        ("vfxMappings", json!(["rage"])),
    ] {
        let mut broken = catalog();
        broken["catalog"][0][field] = value;
        p.replace_section(broken.clone());
        p.reload();
        assert!(
            p.has("model-customizer-error") && p.visible("stored mappings are malformed"),
            "{field}: {}",
            broken["catalog"][0][field]
        );
        assert!(!p.has("model-customizer-tabs") && !p.has("model-use-0"));
        assert!(!p.has("model-stage-default") && !p.visible("private.vrm"));
        assert_eq!(p.raw(), (broken, 0));
    }
    for invalid in [
        json!({"catalog":"secret=hunter2"}),
        json!({"modelId":"a","catalog":[entry("a","vrm"),entry("a","vrm")]}),
    ] {
        p.replace_section(invalid.clone());
        p.reload();
        assert!(p.has("model-customizer-error") && p.visible("model catalog is malformed"));
        assert!(!p.has("model-customizer-tabs") && !p.has("model-emotions"));
        assert!(!p.has("model-stage-default") && !p.visible("hunter2"));
        assert_eq!(p.raw(), (invalid, 0));
    }
    p.db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        ["{secret=hunter2", StageModelSettings::KEY],
    )
    .unwrap();
    p.reload();
    assert!(
        p.visible("could not be accessed") && !p.visible("hunter2") && !p.has("model-emotions")
    );
    let stored: String =
        p.db.query_row(
            "SELECT value FROM settings WHERE key=?1",
            [StageModelSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, "{secret=hunter2");
    let mut newer = catalog();
    newer["catalog"][0]["expressionCapabilities"] = json!([{"rawKey":"Joy","label":"Happy Joy"}]);
    p.replace_section(newer.clone());
    p.reload();
    assert!(p.visible("Happy Joy") && p.state("model-use-0", "checked"));
    assert!(!p.has("model-customizer-error"));
    newer["catalog"][0]["expressionCapabilities"] = json!([{"rawKey":"New"}]);
    p.replace_section(newer.clone());
    p.reload();
    assert!(p.visible("Raw key: New") && !p.visible("Joy") && !p.visible("Happy"));
    assert_eq!(p.raw(), (newer, 0));
}

#[test]
fn rejected_joy_toggle_keeps_the_usable_expression_visible_until_retry_succeeds() {
    let mut section = catalog();
    section["sectionExtra"] = json!("keep-section");
    section["catalog"][0]["rowExtra"] = json!("keep-row");
    section["catalog"][0]["expressionCapabilities"][0] =
        json!({"rawKey":"Joy","label":"Joy","usable":true,"capExtra":"keep-cap"});
    let mut p = Panel::new(section.clone());
    for (reject, message) in [
        ("ABORT,'secret=hunter2'", "not saved"),
        ("IGNORE", "changed or was removed"),
    ] {
        // Reject only the intended edit. A wrong target or value would commit.
        p.db.execute_batch(&format!(
            "CREATE TRIGGER reject_joy BEFORE UPDATE ON settings
             WHEN NEW.key='settings/stage-model'
              AND json_extract(NEW.value, '$.catalog[0].expressionCapabilities[0].rawKey')='Joy'
              AND json_type(NEW.value, '$.catalog[0].expressionCapabilities[0].usable')='false'
             BEGIN SELECT RAISE({reject}); END;"
        ))
        .unwrap();
        p.press("model-use-0");
        p.settle();
        assert!(p.has("model-customizer-error") && p.visible(message) && !p.visible("hunter2"));
        assert!(!p.has("model-customizer-saved") && !p.visible("Angry"));
        assert!(p.visible("Raw key: Joy") && p.state("model-use-0", "checked"));
        assert_eq!(p.raw(), (section.clone(), 0));
        p.db.execute_batch("DROP TRIGGER reject_joy").unwrap();
        p.reload();
    }
    p.save("model-use-0");
    section["catalog"][0]["expressionCapabilities"][0]["usable"] = json!(false);
    assert!(!p.visible("Raw key: Joy") && p.visible("Emotions (0/2)"));
    assert_eq!(p.raw().0, section);
}

#[test]
fn refused_saves_keep_committed_counts_and_drafts_and_a_changed_or_removed_row_cannot_be_retargeted()
 {
    let section = catalog();
    let mut p = Panel::new(section.clone());
    p.db.execute_batch("CREATE TRIGGER reject_model BEFORE UPDATE ON settings WHEN NEW.key='settings/stage-model' BEGIN SELECT RAISE(ABORT,'secret=hunter2'); END;").unwrap();
    p.press("model-use-0");
    p.wait("model-customizer-error");
    assert!(p.visible("not saved") && !p.visible("hunter2") && !p.has("model-customizer-saved"));
    assert!(p.visible("Emotions (1/2)") && p.visible("Happy") && p.state("model-use-0", "checked"));
    p.press("model-rename-0");
    p.input("model-label", "My draft");
    p.press("model-save-label");
    p.wait("model-customizer-error");
    assert_eq!(p.field("model-label"), "My draft");
    assert_eq!(p.raw(), (section.clone(), 0));
    p.db.execute_batch("DROP TRIGGER reject_model").unwrap();
    let mut newer = section;
    newer["catalog"][0]["rowExtra"]["version"] = json!(2);
    p.replace_section(newer.clone());
    p.press("model-save-label");
    p.wait("model-customizer-error");
    assert!(p.visible("changed or was removed") && !p.has("model-customizer-saved"));
    assert_eq!(p.field("model-label"), "My draft");
    assert_eq!(p.raw(), (newer.clone(), 0));
    newer["catalog"].as_array_mut().unwrap().remove(0);
    p.replace_section(newer.clone());
    p.press("model-save-label");
    p.wait("model-customizer-error");
    assert_eq!(p.raw(), (newer, 0));
    p.reload();
    assert!(p.has("model-customizer-empty") && !p.visible("Bravo"));
}

fn assert_party_added(p: &Panel, slot: &Value, meshes: [&str; 2]) {
    assert_eq!(slot["name"], "Party");
    assert_eq!(slot["tag"], "formal");
    assert_eq!(slot["meshes"], json!(meshes));
    assert_eq!(slot["defaultEnabled"], true);
    assert_eq!(slot["icon"], "i-solar:t-shirt-bold-duotone");
    assert!(slot["id"].as_str().unwrap().starts_with("outfit-"));
    assert!(p.visible("Party"));
    for key in [
        "model-outfit-name",
        "model-outfit-tag",
        "model-outfit-meshes",
    ] {
        assert_eq!(p.field(key), "");
    }
}

#[test]
fn outfit_defaults_delete_confirmation_and_trimmed_mesh_additions_persist_independently() {
    let mut section = catalog();
    let casual = json!({"id":"o1","name":"Casual","meshes":["shirt"],"defaultEnabled":true,"outfitExtra":"keep"});
    section["catalog"][0]["outfits"] = json!([&casual]);
    let mut p = Panel::new(section.clone());
    p.press("model-outfits");
    assert!(p.visible("Casual") && p.visible("Outfits (1)"));
    p.press("model-outfit-delete-0");
    p.press("model-cancel-outfit");
    assert_eq!(p.raw(), (section, 0));
    p.input("model-outfit-name", " Party ");
    p.input("model-outfit-tag", " formal ");
    p.input("model-outfit-meshes", " Body_1, , Hair, ");
    p.save("model-outfit-add");
    let stored = p.raw().0;
    let slots = &stored["catalog"][0]["outfits"];
    assert_eq!(slots[0], casual);
    let mut party = slots[1].clone();
    assert_party_added(&p, &party, ["Body_1", "Hair"]);
    p.save("model-outfit-default-1");
    party["defaultEnabled"] = json!(false);
    p.press("model-outfit-delete-0");
    p.save("model-confirm-outfit");
    p.reload();
    p.press("model-outfits");
    assert!(
        !p.visible("Casual") && p.visible("Party") && !p.state("model-outfit-default-0", "checked")
    );
    assert_eq!(p.raw().0["catalog"][0]["outfits"], json!([party]));
    p.press("model-outfit-delete-0");
    p.save("model-confirm-outfit");
    p.reload();
    p.press("model-outfits");
    assert!(p.visible("No outfit slots yet."));
    assert_eq!(p.raw().0["catalog"][0]["outfits"], json!([]));
    p.input("model-outfit-name", "Formal");
    p.input("model-outfit-meshes", "jacket, pants");
    p.save("model-outfit-add");
    p.reload();
    p.press("model-outfits");
    assert!(p.visible("Formal") && !p.visible("Party"));
    assert_eq!(
        p.raw().0["catalog"][0]["outfits"][0]["meshes"],
        json!(["jacket", "pants"])
    );
}

#[test]
fn absent_outfits_reject_partial_inputs_and_eight_slots_keep_the_ninth_draft_unwritten() {
    let mut section = catalog();
    let mut p = Panel::new(section.clone());
    p.press("model-outfits");
    assert!(p.has("model-no-outfits") && p.visible("No outfit slots yet."));
    for (name, meshes) in [("", ""), ("Party", ""), ("", "Body")] {
        p.input("model-outfit-name", name);
        p.input("model-outfit-meshes", meshes);
        p.press("model-outfit-add");
        p.wait("model-customizer-error");
        assert!(p.visible("Enter an outfit name and at least one mesh"));
        assert_eq!(p.raw(), (section.clone(), 0));
    }
    p.input("model-outfit-name", " Party ");
    p.input("model-outfit-tag", " formal ");
    p.input("model-outfit-meshes", "Body, , Hat,");
    p.save("model-outfit-add");
    let saved = p.raw().0;
    let slots = saved["catalog"][0]["outfits"].as_array().unwrap();
    assert_eq!(slots.len(), 1);
    assert_party_added(&p, &slots[0], ["Body", "Hat"]);
    let mut slots = vec![json!({"meshes":["A","B"]})];
    slots.extend((1..8).map(|i| json!({"id":format!("o{i}"),"name":format!("Outfit {i}")})));
    section["catalog"][0]["outfits"] = json!(slots);
    p.replace_section(section.clone());
    p.reload();
    p.press("model-outfits");
    assert!(p.visible("Untitled outfit") && p.visible("2 meshes") && p.visible("Outfits (8)"));
    p.input("model-outfit-name", "Ninth");
    p.input("model-outfit-meshes", "Body");
    p.press("model-outfit-add");
    p.wait("model-customizer-error");
    assert!(p.visible("Maximum 8 outfit slots"));
    assert_eq!(p.field("model-outfit-name"), "Ninth");
    assert_eq!(p.raw(), (section, 0));
}

#[test]
fn effect_keyword_add_remove_and_reset_survive_separate_reloads_without_touching_other_bindings() {
    let mut section = catalog();
    let mut effects = json!({"fire":["angry","fire"],"electric":["spark"],"magic":["sparkle"],"verdant":["calm"],"other":["kept"]});
    section["catalog"][0]["vfxMappings"] = effects.clone();
    let mut p = Panel::new(section);
    p.press("model-vfx");
    assert!(p.visible("Fire Boost") && p.visible("Remove angry"));
    p.input("model-input-fire", " Blaze ");
    p.save("model-bind-fire");
    assert_eq!(p.field("model-input-fire"), "");
    effects["fire"] = json!(["angry", "fire", "blaze"]);
    p.reload();
    p.press("model-vfx");
    assert!(p.visible("Remove blaze"));
    assert_eq!(p.raw().0["catalog"][0]["vfxMappings"], effects);
    p.save("model-keyword-fire-0");
    effects["fire"] = json!(["fire", "blaze"]);
    p.reload();
    p.press("model-vfx");
    assert!(!p.visible("Remove angry"));
    assert_eq!(p.raw().0["catalog"][0]["vfxMappings"], effects);
    p.save("model-reset-fire");
    effects["fire"] = json!(["angry", "anger", "rage", "furious", "fire", "burn"]);
    p.reload();
    p.press("model-vfx");
    assert!(p.visible("Remove angry") && p.visible("Remove burn"));
    assert_eq!(p.raw().0["catalog"][0]["vfxMappings"], effects);
}

#[test]
fn absent_and_sparse_effect_maps_are_distinct_and_only_successful_binds_clear_their_input() {
    let mut section = catalog();
    assert!(section["catalog"][0].get("vfxMappings").is_none());
    let mut p = Panel::new(section.clone());
    p.press("model-vfx");
    assert!(p.visible("Remove angry"));
    assert_eq!(p.raw(), (section.clone(), 0));
    p.press("model-emotions");
    p.save("model-use-0");
    section["catalog"][0]["expressionCapabilities"][0]["usable"] = json!(false);
    let committed = p.raw();
    assert_eq!(committed.0, section);
    assert!(committed.0["catalog"][0].get("vfxMappings").is_none());
    p.reload();
    assert_eq!(p.raw(), committed);
    p.press("model-vfx");
    assert!(p.visible("Remove angry") && p.visible("Remove calm"));
    p.input("model-input-fire", "Blaze");
    p.save("model-bind-fire");
    let saved = p.raw().0;
    let seeded = &saved["catalog"][0]["vfxMappings"];
    assert_eq!(
        seeded["fire"],
        json!(["angry", "anger", "rage", "furious", "fire", "burn", "blaze"])
    );
    assert_eq!(seeded["verdant"][1], "calm");
    section["catalog"][0]["vfxMappings"] = json!({"electric":["zappy"]});
    p.replace_section(section.clone());
    p.reload();
    p.press("model-vfx");
    assert!(p.visible("Fire Boost") && !p.visible("Remove rage"));
    assert!(!p.visible("Remove angry") && p.visible("Remove zappy"));
    p.input("model-input-magic", "Spark");
    p.save("model-bind-magic");
    assert!(p.visible("Remove spark from Magic Boost"));
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"],
        json!({"electric":["zappy"],"magic":["spark"]})
    );
    p.input("model-input-verdant", "bloom");
    p.enter();
    p.wait("model-customizer-saved");
    assert!(p.visible("Remove bloom"));
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"],
        json!({"electric":["zappy"],"magic":["spark"],"verdant":["bloom"]})
    );
    section["catalog"][0]["vfxMappings"] = json!({"fire":["rage"]});
    p.replace_section(section.clone());
    p.reload();
    p.press("model-vfx");
    p.press("model-bind-fire");
    p.wait("model-customizer-error");
    assert_eq!(p.raw(), (section.clone(), 0));
    p.input("model-input-fire", " RAGE ");
    p.press("model-bind-fire");
    p.wait("model-customizer-error");
    assert!(p.visible("Remove rage from Fire Boost"));
    assert_eq!(p.field("model-input-fire"), " RAGE ");
    assert_eq!(p.raw(), (section, 0));
    p.input("model-input-fire", "Blaze");
    p.save("model-bind-fire");
    assert_eq!(p.field("model-input-fire"), "");
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"]["fire"],
        json!(["rage", "blaze"])
    );
    p.save("model-keyword-fire-1");
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"]["fire"],
        json!(["rage"])
    );
    p.input("model-input-fire", "Inferno");
    p.save("model-bind-fire");
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"]["fire"],
        json!(["rage", "inferno"])
    );
    p.save("model-keyword-fire-0");
    assert_eq!(
        p.raw().0["catalog"][0]["vfxMappings"]["fire"],
        json!(["inferno"])
    );
}

#[test]
fn format_specific_tabs_follow_the_typed_stage_schema_without_writes() {
    let mut p = Panel::new(catalog());
    for (format, outfits, effects) in [
        ("vrm", true, true),
        ("live2d-zip", false, false),
        ("live2d-directory", false, false),
        ("spine-zip", false, false),
        ("pmx-zip", false, true),
        ("pmx-directory", false, true),
        ("pmd", false, true),
    ] {
        let mut model = entry("vrm-1", format);
        model["outfits"] = json!([{"name":"Casual"}]);
        model["vfxMappings"] = json!({"fire":["rage"]});
        let section = json!({"modelId":"vrm-1","catalog":[model]});
        p.replace_section(section.clone());
        p.reload();
        assert!(p.has("model-emotions"));
        assert_eq!(p.has("model-outfits"), outfits, "{format}");
        if outfits {
            assert!(p.visible("Outfits (1)"));
        }
        assert_eq!(p.has("model-vfx"), effects, "{format}");
        if effects {
            assert!(p.visible("VFX & Auras (4)"));
            p.press("model-vfx");
            assert!(p.visible("Remove rage"));
        }
        assert_eq!(p.raw(), (section, 0));
    }
    let unsupported = json!({"modelId":"vrm-1","catalog":[entry("vrm-1","obj-mesh")]});
    p.replace_section(unsupported.clone());
    p.reload();
    assert!(
        p.has("model-customizer-empty")
            && p.visible("does not support")
            && !p.has("model-emotions")
    );
    assert_eq!(p.raw(), (unsupported, 0));
}

#[test]
fn an_admitted_save_disables_repeat_actions_and_its_late_completion_cannot_reopen_the_panel() {
    let mut expected = catalog();
    expected["catalog"][0]["expressionCapabilities"][0]["rawKey"] = json!("Joy");
    let mut p = Panel::new(expected.clone());
    p.db.execute_batch(
        "CREATE TABLE model_writes(id INTEGER PRIMARY KEY);
         CREATE TRIGGER record_model_write AFTER UPDATE ON settings
         WHEN NEW.key='settings/stage-model'
         BEGIN INSERT INTO model_writes VALUES(NULL); END;
         BEGIN IMMEDIATE;",
    )
    .unwrap();
    p.press("model-use-0");
    p.wait("model-customizer-busy");
    assert!(p.state("model-use-0", "disabled") && p.state("model-customizer-reload", "disabled"));
    assert!(p.visible("Emotions (1/2)") && p.visible("Raw key: Joy"));
    // Disabled controls cannot take focus. Enter could activate a different action.
    for key in ["model-use-0", "model-customizer-reload"] {
        p.ui.update(move |_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
        });
        p.ui.frame(FRAME);
        let (x, y) = p.ui.find(key).unwrap();
        p.ui.pointer_down(x, y);
        p.ui.pointer_up(x, y);
        p.ui.frame(FRAME);
        assert!(p.has("model-customizer-busy") && p.visible("Raw key: Joy"));
    }
    p.press("settings-back");
    p.wait("settings-route-stage-models");
    assert!(!p.has("model-customizer"));
    p.press("settings-route-stage-models");
    p.wait("model-customizer-busy");
    assert!(!p.has("model-use-0") && p.state("model-customizer-reload", "disabled"));
    p.db.execute_batch("COMMIT").unwrap();
    p.settle();
    let writes: i64 =
        p.db.query_row("SELECT count(*) FROM model_writes", [], |row| row.get(0))
            .unwrap();
    assert_eq!(writes, 1);
    expected["catalog"][0]["expressionCapabilities"][0]["usable"] = json!(false);
    assert_eq!(p.raw().0, expected);
    assert!(!p.has("model-customizer-saved") && !p.has("model-customizer-error"));
    assert!(p.visible("Emotions (0/2)"));
}
