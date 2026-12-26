// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use anima_app::{State, preview_app};
use anima_core::settings::{OnboardingSettings, SettingsSection, StageModelSettings};
use anima_runtime::ProfilePaths;
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as Node;
use rune::{Env, FileHandle, FileHandleProvider, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

const SIZE: (f32, f32) = (960., 900.);
const DT: f64 = 1. / 60.;

fn model(id: &str, format: &str, name: &str) -> Value {
    json!({"id": id, "format": format, "name": name, "source": "file",
        "file": "/PRIVATE-location/model.vrm", "url":"", "vendor":{"token":"PRIVATE-token"}})
}

fn open(catalog: Value) -> (tempfile::TempDir, SettingsRepo, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let settings = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    settings
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"vessel", "companionName":"Iris"
            }}),
        )
        .unwrap();
    settings
        .set(
            StageModelSettings::KEY,
            &json!({"modelId":"first", "catalog":catalog}),
        )
        .unwrap();
    let mut ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::default());
    wait(&mut ui, "setup-vessel-browse");
    (root, settings, ui)
}

fn saved(settings: &SettingsRepo, key: &str) -> Value {
    settings.get_with_updated_at(key).unwrap().unwrap().0
}

fn wait(ui: &mut Runtime<State>, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if ui
            .elements()
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some(key))
        {
            return;
        }
        assert!(Instant::now() < deadline, "did not reach {key}");
        std::thread::yield_now();
    }
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn replace(ui: &mut Runtime<State>, key: &str, value: &str) {
    press(ui, key);
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    ui.key(KeyEvent::from(Key::Backspace));
    ui.key(KeyEvent::from(Key::Text(value.into())));
    ui.frame(DT);
}

fn find<'a>(tree: &'a Node, attr: &str, value: &str) -> Option<&'a Node> {
    if tree.get(attr).and_then(Node::as_str) == Some(value) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|node| find(node, attr, value))
}

fn named(tree: &Node, key: &str, name: &str) {
    assert_eq!(
        find(tree, "key", key)
            .and_then(|el| el.get("name"))
            .and_then(Node::as_str),
        Some(name),
        "{key}"
    );
}

fn choice(tree: &Node, name: &str, checked: bool) -> String {
    let node = find(tree, "name", name).unwrap_or_else(|| panic!("missing {name}"));
    let state = if checked { "checked" } else { "unchecked" };
    assert!(
        node.get("states")
            .and_then(Node::as_array)
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(state)),
        "{name} not {state}"
    );
    node.get("key").and_then(Node::as_str).unwrap().to_owned()
}

fn review(ui: &mut Runtime<State>) {
    press(ui, "setup-all-steps");
    press(ui, "setup-jump-finale");
    wait(ui, "setup-launch");
}

#[test]
fn filtering_out_a_selected_vessel_never_checks_its_namesake_or_changes_the_stage_default() {
    let (_root, settings, mut ui) = open(json!([
        model("first", "vrm", "Amber"),
        model("twin", "vrm", "Amber"),
        model("moss", "live2d-directory", "Moss"),
        model("sky", "spine-zip", "Sky"),
        model("leaf", "pmx-zip", "Leaf"),
        model("sun", "vrm", "Sun"),
        model("iris", "vrm", "Iris")
    ]));
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-count");
    let all = ui.accessibility_json();
    named(&all, "setup-vessel-filter-all", "All formats");
    assert!(!all.to_string().contains("PRIVATE-"));
    let twin = choice(&all, "Select Amber · VRM (twin)", false);
    press(&mut ui, &twin);
    press(&mut ui, "setup-vessel-more");
    choice(&ui.accessibility_json(), "Select Iris · VRM (iris)", false);
    for (key, label, only) in [
        ("live2d", "Live2D", "Select Moss · Live2D (moss)"),
        ("spine", "Spine", "Select Sky · Spine (sky)"),
        ("mmd", "MMD", "Select Leaf · MMD (leaf)"),
    ] {
        let filter = format!("setup-vessel-filter-{key}");
        press(&mut ui, &filter);
        let tree = ui.accessibility_json();
        named(&tree, &filter, label);
        named(&tree, "setup-vessel-count", "1 matching model");
        choice(&tree, only, false);
        assert!(find(&tree, "key", &twin).is_none());
        named(
            &tree,
            "setup-selected-model",
            "Selected model: Amber · VRM (twin)",
        );
    }
    replace(&mut ui, "setup-vessel-search", "FIRST");
    assert!(find(&ui.accessibility_json(), "key", "setup-vessel-no-matches").is_some());
    press(&mut ui, "setup-vessel-filter-vrm");
    let filtered = ui.accessibility_json();
    named(&filtered, "setup-vessel-filter-vrm", "VRM");
    choice(&filtered, "Select Amber · VRM (first)", false);
    assert!(find(&filtered, "key", &twin).is_none());
    press(&mut ui, "setup-vessel-clear");
    assert_eq!(
        choice(
            &ui.accessibility_json(),
            "Selected Amber · VRM (twin)",
            true
        ),
        twin
    );
    review(&mut ui);
    named(
        &ui.accessibility_json(),
        "setup-review-vessel",
        "Selected model: Amber · VRM (twin)",
    );
    assert_eq!(
        saved(&settings, StageModelSettings::KEY)["modelId"],
        "first"
    );
    assert_eq!(
        saved(&settings, OnboardingSettings::KEY)["onboarding/v3-draft"]["vesselDisplayModelId"],
        "twin"
    );
}

#[test]
fn local_and_cached_models_filter_by_format_and_cache_loss_keeps_the_named_draft() {
    let (root, settings, mut ui) = open(json!([]));
    let local = root.path().join("PRIVATE-local.zip");
    std::fs::write(&local, b"local bytes").unwrap();
    let mut first = model("first", "live2d-zip", "Sprout");
    first["file"] = json!(local);
    let mut remote = model("remote", "vrm", "Fern");
    remote["source"] = json!("url");
    remote["file"] = json!("");
    remote["url"] = json!("https://models.example.invalid/avatar.vrm");
    let cache = ui
        .state
        .runtime_handle()
        .unwrap()
        .cache_directory()
        .unwrap()
        .join("model-cache");
    std::fs::create_dir_all(&cache).unwrap();
    let cached = cache.join("beb53838690f136e11e7b1d0775c6741.bin");
    std::fs::write(&cached, b"cached bytes").unwrap();
    let mut absent = model("other", "spine-zip", "Fern");
    absent["file"] = json!(root.path().join("PRIVATE-missing.zip"));
    let stage = json!({"modelId":"first", "catalog":[first, remote, absent]});
    settings.set(StageModelSettings::KEY, &stage).unwrap();

    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-count");
    let tree = ui.accessibility_json();
    choice(&tree, "Any availability", true);
    named(&tree, "setup-vessel-filter-all", "All formats");
    named(&tree, "setup-vessel-filter-live2d", "Live2D");
    named(&tree, "setup-vessel-filter-vrm", "VRM");
    named(&tree, "setup-vessel-filter-spine", "Spine");
    named(&tree, "setup-vessel-import", "Import local model");
    named(&tree, "setup-vessel-count", "3 matching models");
    press(&mut ui, "setup-vessel-available");
    let available = ui.accessibility_json();
    choice(&available, "Available locally", true);
    named(&available, "setup-vessel-count", "2 matching models");
    choice(&available, "Select Sprout · Live2D (first)", false);
    choice(&available, "Select Fern · VRM (remote)", false);
    assert!(available.to_string().contains("Cached file"));
    assert!(available.to_string().contains("Local file"));
    assert!(!available.to_string().contains("PRIVATE-"));
    assert!(!available.to_string().contains("models.example.invalid"));
    replace(&mut ui, "setup-vessel-search", "fern");
    press(&mut ui, "setup-vessel-filter-vrm");
    let filtered = ui.accessibility_json();
    named(&filtered, "setup-vessel-count", "1 matching model");
    let remote = choice(&filtered, "Select Fern · VRM (remote)", false);
    press(&mut ui, &remote);
    press(&mut ui, "setup-vessel-missing");
    assert!(find(&ui.accessibility_json(), "key", "setup-vessel-no-matches").is_some());
    press(&mut ui, "setup-vessel-filter-spine");
    let missing = ui.accessibility_json();
    choice(&missing, "Missing locally", true);
    choice(&missing, "Select Fern · Spine (other)", false);
    assert!(missing.to_string().contains("Not available locally"));
    named(
        &missing,
        "setup-selected-model",
        "Selected model: Fern · VRM (remote)",
    );
    assert!(find(&missing, "key", "setup-vessel-unavailable").is_none());

    std::fs::remove_file(cached).unwrap();
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-unavailable");
    named(
        &ui.accessibility_json(),
        "setup-vessel-unavailable",
        "Fern · VRM (remote) is not available on this device. Choose a local model or continue without a body.",
    );
    press(&mut ui, "setup-vessel-clear");
    let all = ui.accessibility_json();
    choice(&all, "Any availability", true);
    choice(&all, "Selected Fern · VRM (remote)", true);
    named(&all, "setup-vessel-count", "3 matching models");
    assert_eq!(saved(&settings, StageModelSettings::KEY), stage);
}

struct HeldModel {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl FileHandleProvider for HeldModel {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        self.started.send(()).map_err(std::io::Error::other)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .map_err(std::io::Error::other)?;
        Ok(Box::new(&b"chosen model bytes"[..]))
    }
}

#[test]
fn document_import_names_actual_work_survives_picker_hide_and_reset_keeps_the_library_copy() {
    let (_root, settings, mut ui) = open(json!([model("first", "vrm", "Imported model")]));
    let before = saved(&settings, StageModelSettings::KEY);
    let (started, reading) = mpsc::channel();
    let (release, held) = mpsc::channel();
    press(&mut ui, "setup-vessel-import");
    assert!(ui.file_dialog().is_some());
    ui.set_live_visible(false);
    ui.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "PRIVATE-provider.VRM",
        HeldModel {
            started,
            release: Mutex::new(held),
        },
    )))
    .unwrap();
    ui.frame(0.);
    ui.set_live_visible(true);
    ui.frame(DT);
    reading.recv_timeout(Duration::from_secs(5)).unwrap();
    named(
        &ui.accessibility_json(),
        "setup-vessel-importing",
        "Importing VRM model…",
    );
    assert_eq!(saved(&settings, StageModelSettings::KEY), before);
    release.send(()).unwrap();
    wait(&mut ui, "setup-vessel-added");
    let stage = saved(&settings, StageModelSettings::KEY);
    assert_eq!(stage["modelId"], "first");
    assert_eq!(stage["catalog"][0], before["catalog"][0]);
    let added = &stage["catalog"][1];
    let id = added["id"].as_str().unwrap();
    let reference = added["file"].as_str().unwrap();
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let copy = executor
        .block_on(handle.model_asset_path("vrm", reference))
        .unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"chosen model bytes");
    let inventory = executor.block_on(handle.model_inventory()).unwrap();
    let entry = inventory
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap();
    let summary = format!("Selected model: Imported model · VRM ({id})");
    let tree = ui.accessibility_json();
    named(&tree, "setup-selected-model", &summary);
    named(
        &tree,
        "setup-vessel-added",
        &format!(
            "Added Imported model · VRM ({id}) to the catalog. Selected for setup, not loaded on stage."
        ),
    );
    for private in ["PRIVATE-", reference, "{name}", "{progress}"] {
        assert!(!tree.to_string().contains(private));
    }
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-count");
    press(&mut ui, "setup-vessel-available");
    let available = ui.accessibility_json();
    named(&available, "setup-vessel-count", "1 matching model");
    choice(
        &available,
        &format!("Selected Imported model · VRM ({id})"),
        true,
    );
    assert!(available.to_string().contains("Imported file"));
    review(&mut ui);
    named(&ui.accessibility_json(), "setup-review-vessel", &summary);
    let draft = saved(&settings, OnboardingSettings::KEY);
    assert_eq!(draft["onboarding/v3-draft"]["vesselDisplayModelId"], id);
    assert_eq!(
        draft["onboarding/v3-draft"]["vesselDisplayModelRevision"],
        entry.target.revision()
    );
    press(&mut ui, "setup-edit-vessel");
    wait(&mut ui, "setup-starter-vessel");
    press(&mut ui, "setup-starter-vessel");
    review(&mut ui);
    let reset = saved(&settings, OnboardingSettings::KEY);
    let reset = &reset["onboarding/v3-draft"];
    assert!(reset["vesselDisplayModelId"].is_null());
    assert!(reset["vesselDisplayModelRevision"].is_null());
    assert_eq!(saved(&settings, StageModelSettings::KEY), stage);
    assert_eq!(std::fs::read(copy).unwrap(), b"chosen model bytes");
}

#[test]
fn failed_cancelled_and_stale_picker_answers_do_not_replace_an_existing_choice() {
    let (_root, settings, mut ui) = open(json!([model("first", "vrm", "Amber")]));
    let before = saved(&settings, StageModelSettings::KEY);
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-count");
    let key = choice(
        &ui.accessibility_json(),
        "Select Amber · VRM (first)",
        false,
    );
    press(&mut ui, &key);
    press(&mut ui, "setup-vessel-import");
    ui.resolve_file_dialog(None).unwrap();
    wait(&mut ui, "setup-vessel-import");
    named(
        &ui.accessibility_json(),
        "setup-selected-model",
        "Selected model: Amber · VRM (first)",
    );
    press(&mut ui, "setup-vessel-import");
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("PRIVATE-actor.FbX", vec![1])))
        .unwrap();
    wait(&mut ui, "setup-vessel-import-error");
    let rejected = ui.accessibility_json();
    let error = find(&rejected, "key", "setup-vessel-import-error").unwrap();
    assert_eq!(error.get("role").and_then(Node::as_str), Some("alert"));
    let message = error.get("name").and_then(Node::as_str).unwrap();
    assert!(message.contains("FBX is not supported") && message.contains("VRM"));
    assert!(message.contains("Live2D, Spine or MMD ZIP"));
    assert!(!rejected.to_string().contains("PRIVATE-"));
    choice(&rejected, "Selected Amber · VRM (first)", true);
    named(
        &rejected,
        "setup-selected-model",
        "Selected model: Amber · VRM (first)",
    );
    assert_eq!(saved(&settings, StageModelSettings::KEY), before);

    press(&mut ui, "setup-vessel-import");
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("PRIVATE-empty.vrm", vec![])))
        .unwrap();
    wait(&mut ui, "setup-vessel-import-error");
    let failed = ui.accessibility_json();
    assert!(failed.to_string().contains("Could not add the VRM model"));
    assert!(!failed.to_string().contains("PRIVATE-"));
    choice(&failed, "Selected Amber · VRM (first)", true);
    press(&mut ui, "setup-vessel-import");
    press(&mut ui, "setup-all-steps");
    press(&mut ui, "setup-all-steps");
    wait(&mut ui, "setup-vessel-import");
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("PRIVATE-late.zip", vec![1])))
        .unwrap();
    ui.frame(DT);
    let returned = ui.accessibility_json();
    assert!(find(&returned, "name", "Import Spine").is_none());
    assert!(find(&returned, "key", "setup-vessel-import-error").is_none());
    named(
        &returned,
        "setup-selected-model",
        "Selected model: Amber · VRM (first)",
    );
    assert_eq!(saved(&settings, StageModelSettings::KEY), before);
}

#[test]
fn a_desktop_zip_needs_an_explicit_format_and_review_rejects_a_changed_row() {
    let (root, settings, mut ui) = open(json!([]));
    let path = root.path().join("PRIVATE-archive.ZIP");
    std::fs::write(&path, b"archive bytes").unwrap();
    press(&mut ui, "setup-vessel-import");
    ui.resolve_file_dialog(Some(path.clone())).unwrap();
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(!tree.to_string().contains("PRIVATE-"));
    assert_eq!(
        saved(&settings, StageModelSettings::KEY)["catalog"],
        json!([])
    );
    let choose = find(&tree, "name", "Import Spine").unwrap();
    press(&mut ui, choose.get("key").and_then(Node::as_str).unwrap());
    wait(&mut ui, "setup-vessel-added");
    let stage = saved(&settings, StageModelSettings::KEY);
    let row = &stage["catalog"][0];
    assert_eq!(row["format"], "spine-zip");
    assert_eq!(row["file"], json!(path));
    assert_eq!(stage["modelId"], "first");
    let id = row["id"].as_str().unwrap();
    let added = ui.accessibility_json();
    named(
        &added,
        "setup-selected-model",
        &format!("Selected model: Local model · Spine ({id})"),
    );
    assert!(!added.to_string().contains("PRIVATE-"));

    let mut changed = stage;
    changed["catalog"][0]["file"] = json!(root.path().join("PRIVATE-replacement.zip"));
    settings.set(StageModelSettings::KEY, &changed).unwrap();
    review(&mut ui);
    wait(&mut ui, "setup-review-vessel-missing");
    let stale = ui.accessibility_json();
    assert!(
        stale
            .to_string()
            .contains("The selected model changed or was removed. Choose again.")
    );
    assert!(find(&stale, "key", "setup-review-vessel").is_none());
    assert!(!stale.to_string().contains("PRIVATE-"));
}

#[test]
fn empty_and_ambiguous_catalogs_are_distinct_and_typing_replaces_the_verified_choice() {
    let (_root, settings, mut ui) = open(json!([]));
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-empty");
    let row = model("first", "vrm", "https://example.invalid/PRIVATE-avatar");
    settings
        .set(StageModelSettings::KEY, &json!({"catalog":[&row, &row]}))
        .unwrap();
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-error");
    let error = ui.accessibility_json();
    named(&error, "setup-vessel-browse", "Retry catalog");
    assert!(error.to_string().contains("duplicate IDs"));
    assert!(!error.to_string().contains("PRIVATE-"));
    settings
        .set(StageModelSettings::KEY, &json!({"catalog":[row]}))
        .unwrap();
    press(&mut ui, "setup-vessel-browse");
    wait(&mut ui, "setup-vessel-count");
    let recovered = ui.accessibility_json();
    assert!(!recovered.to_string().contains("PRIVATE-"));
    let key = choice(&recovered, "Select first · VRM (first)", false);
    press(&mut ui, &key);
    named(
        &ui.accessibility_json(),
        "setup-selected-model",
        "Selected model: first · VRM (first)",
    );
    replace(&mut ui, "setup-vessel", "unknown-model");
    let typed = ui.accessibility_json();
    assert!(find(&typed, "key", "setup-selected-model").is_none());
    choice(&typed, "Select first · VRM (first)", false);
    review(&mut ui);
    assert!(find(&ui.accessibility_json(), "key", "setup-review-vessel").is_none());
    let saved = saved(&settings, OnboardingSettings::KEY);
    let draft = &saved["onboarding/v3-draft"];
    assert_eq!(draft["vesselDisplayModelId"], "unknown-model");
    assert!(draft["vesselDisplayModelRevision"].is_null());
    press(&mut ui, "setup-launch");
    wait(&mut ui, "setup-error");
    let rejected = ui.accessibility_json();
    assert!(find(&rejected, "key", "setup-vessel").is_some());
    assert!(rejected.to_string().contains("Enter a known catalog ID"));
}

#[test]
fn replaced_vessel_requires_reselection_then_an_invalid_file_can_recover_to_a_real_frame() {
    let mut row = model("saffron", "vrm", "Saffron");
    let (root, settings, mut ui) = open(json!([&row]));
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = ui.state.runtime_handle().unwrap();
    let select = |ui: &mut Runtime<State>| {
        press(ui, "setup-vessel-browse");
        wait(ui, "setup-vessel-count");
        let key = choice(
            &ui.accessibility_json(),
            "Select Saffron · VRM (saffron)",
            false,
        );
        press(ui, &key);
        named(
            &ui.accessibility_json(),
            "setup-selected-model",
            "Selected model: Saffron · VRM (saffron)",
        );
        review(ui);
        let review = ui.accessibility_json();
        named(
            &review,
            "setup-review-vessel",
            "Selected model: Saffron · VRM (saffron)",
        );
        assert!(!review.to_string().contains("{name}"));
        assert!(!review.to_string().contains("PRIVATE-"));
    };
    select(&mut ui);
    // Only the underlying file changes, not the visible name, ID or format.
    let file = root.path().join("PRIVATE-replacement.vrm");
    std::fs::write(&file, b"invalid VRM").unwrap();
    row["file"] = json!(&file);
    settings
        .set(
            StageModelSettings::KEY,
            &json!({"modelId":"first", "catalog":[row]}),
        )
        .unwrap();
    press(&mut ui, "setup-launch");
    wait(&mut ui, "setup-error");
    let stale = ui.accessibility_json();
    assert!(stale.to_string().contains("changed or was removed"));
    assert!(find(&stale, "key", "setup-vessel-browse").is_some());
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
    select(&mut ui);
    press(&mut ui, "setup-launch");
    wait(&mut ui, "stage-model-error");
    let failed = ui.accessibility_json();
    let message = find(&failed, "key", "stage-model-error").unwrap();
    assert_eq!(message.get("role").and_then(Node::as_str), Some("alert"));
    assert!(
        message
            .to_string()
            .contains("This model could not be loaded. Choose another file or try again.")
    );
    let report = failed.to_string();
    for private in ["{messageInvalidmodelfile}", "{name}", "PRIVATE-"] {
        assert!(!report.contains(private));
    }
    assert!(find(&failed, "key", "stage-model-frame").is_none());
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "saffron");
    assert_eq!(airi["modules"]["displayModelId"], "saffron");
    assert!(!cards[0].document.contains("PRIVATE-"));
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
        ),
        &file,
    )
    .unwrap();
    press(&mut ui, "stage-retry-model");
    wait(&mut ui, "stage-model-frame");
    let ready = ui.accessibility_json();
    named(&ready, "stage-model-frame", "Iris — native model");
    assert!(find(&ready, "key", "stage-model-error").is_none());
}
