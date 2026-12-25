// SPDX-License-Identifier: MIT

use std::fs;
use std::path::Path;

use anima_runtime::scenes::SceneLibrary;
use tempfile::tempdir;

fn entry_id(library: &SceneLibrary, id: &str) -> bool {
    library.entries().iter().any(|entry| entry.id == id)
}

#[test]
fn builtins_and_user_image_selection_survive_a_real_reload() {
    let temp = tempdir().unwrap();
    let support = temp.path();
    let original_image = support.join("picked-room.jpg");
    let original_bytes = include_bytes!(
        "../../../apps/flutter/assets/backgrounds/cute-streaming-room-with-pastel-decor.jpg"
    );
    fs::write(&original_image, original_bytes).unwrap();

    let mut library = SceneLibrary::open(support).unwrap();
    let cozy = library
        .entries()
        .iter()
        .find(|entry| entry.id == "builtin:cozy-tea-corner")
        .unwrap()
        .clone();
    let cozy_path = cozy.image_path.as_deref().unwrap();
    assert!(Path::new(cozy_path).starts_with(support));
    assert_eq!(
        fs::read(cozy_path).unwrap(),
        include_bytes!(
            "../../../apps/flutter/assets/backgrounds/cozy-tea-corner-in-pastel-hues.jpg"
        )
    );

    let picked = library.add_image(&original_image).unwrap();
    library.select(None, Some(&picked.id)).unwrap();
    library.select(Some("card-a"), Some(&cozy.id)).unwrap();
    library.select(Some("card-b"), Some(&picked.id)).unwrap();

    let persisted: serde_json::Value =
        serde_json::from_slice(&fs::read(support.join("scenes.json")).unwrap()).unwrap();
    assert!(persisted["entries"].is_array());
    assert_eq!(persisted["activeId"], picked.id);
    assert_eq!(persisted["activeByCard"]["card-a"], cozy.id);
    assert_eq!(persisted["activeByCard"]["card-b"], picked.id);

    let reopened = SceneLibrary::open(support).unwrap();
    assert_eq!(reopened.active_for(None).unwrap().id, picked.id);
    assert_eq!(reopened.active_for(Some("card-a")).unwrap().id, cozy.id);
    assert_eq!(reopened.active_for(Some("card-b")).unwrap().id, picked.id);
    assert_eq!(
        reopened
            .active_for(Some("card-b"))
            .unwrap()
            .image_path
            .as_deref(),
        Some(original_image.canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(fs::read(&original_image).unwrap(), original_bytes);
    assert!(entry_id(&reopened, "builtin:cute-streaming-room"));
}

#[test]
fn malformed_library_fails_closed_without_replacing_the_file_or_seeding_assets() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("scenes.json");
    let malformed = br#"{"entries":[{"id":"bg-broken","kind":"not-a-scene","label":"broken"}],"activeId":null,"activeByCard":{}}"#;
    fs::write(&file, malformed).unwrap();

    assert!(SceneLibrary::open(temp.path()).is_err());
    assert_eq!(fs::read(&file).unwrap(), malformed);
    assert!(!temp.path().join("builtins").exists());
}

#[test]
fn a_stale_seeded_asset_is_repaired_without_replacing_its_library_entry() {
    let temp = tempdir().unwrap();
    let mut library = SceneLibrary::open(temp.path()).unwrap();
    let builtin = library
        .entries()
        .iter()
        .find(|entry| entry.id == "builtin:cozy-tea-corner")
        .unwrap();
    let cached_path = builtin.image_path.clone().unwrap();
    drop(library);
    fs::write(&cached_path, b"stale bytes").unwrap();

    let file = temp.path().join("scenes.json");
    let mut persisted: serde_json::Value =
        serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let builtin = persisted["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"] == "builtin:cozy-tea-corner")
        .unwrap();
    builtin["label"] = serde_json::Value::String("My room".to_owned());
    fs::write(&file, serde_json::to_vec(&persisted).unwrap()).unwrap();

    library = SceneLibrary::open(temp.path()).unwrap();
    assert_eq!(
        library
            .entries()
            .iter()
            .find(|entry| entry.id == "builtin:cozy-tea-corner")
            .unwrap()
            .label,
        "My room"
    );
    assert_eq!(
        fs::read(cached_path).unwrap(),
        include_bytes!(
            "../../../apps/flutter/assets/backgrounds/cozy-tea-corner-in-pastel-hues.jpg"
        )
    );
}

#[test]
fn a_user_entry_reusing_a_builtin_id_is_not_overwritten_by_seeding() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("scenes.json");
    let persisted = serde_json::json!({
        "entries": [{
            "id": "builtin:cozy-tea-corner",
            "label": "User corner",
            "kind": "tint",
            "tint": null,
            "imagePath": null,
            "fingerprint": null
        }],
        "activeId": null,
        "activeByCard": {}
    });
    fs::write(&file, serde_json::to_vec(&persisted).unwrap()).unwrap();

    let library = SceneLibrary::open(temp.path()).unwrap();
    let custom = library
        .entries()
        .iter()
        .find(|entry| entry.id == "builtin:cozy-tea-corner")
        .unwrap();
    assert_eq!(custom.label, "User corner");
    assert!(custom.image_path.is_none());
    assert!(custom.tint.is_none());
    assert!(!temp
        .path()
        .join("builtins/cozy-tea-corner-in-pastel-hues.jpg")
        .exists());
    assert!(entry_id(&library, "builtin:cute-streaming-room"));
}

#[test]
fn failed_atomic_save_does_not_publish_a_scene_in_memory() {
    let temp = tempdir().unwrap();
    let mut library = SceneLibrary::open(temp.path()).unwrap();
    let original = library.entries().to_vec();
    let file = temp.path().join("scenes.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();

    assert!(library.add_tint("#123456").is_err());
    assert_eq!(library.entries(), original);
}

#[cfg(unix)]
#[test]
fn seeded_asset_symlinks_fail_closed_without_touching_external_files() {
    use std::os::unix::fs::symlink;

    for redirect_directory in [true, false] {
        let temp = tempdir().unwrap();
        let support = temp.path().join("support");
        let outside = temp.path().join("outside");
        fs::create_dir(&support).unwrap();
        fs::create_dir(&outside).unwrap();
        let external_file = outside.join("cozy-tea-corner-in-pastel-hues.jpg");
        let external_bytes = b"do not replace this image";
        fs::write(&external_file, external_bytes).unwrap();
        if redirect_directory {
            symlink(&outside, support.join("builtins")).unwrap();
        } else {
            fs::create_dir(support.join("builtins")).unwrap();
            symlink(
                &external_file,
                support.join("builtins/cozy-tea-corner-in-pastel-hues.jpg"),
            )
            .unwrap();
        }

        assert!(SceneLibrary::open(&support).is_err());
        assert_eq!(fs::read(&external_file).unwrap(), external_bytes);
        assert!(!support.join("scenes.json").exists());
        assert!(!outside
            .join("cute-streaming-room-with-pastel-decor.jpg")
            .exists());
    }
}

#[tokio::test]
async fn runtime_scene_changes_are_observable_only_after_successful_persistence() {
    use anima_runtime::{AppEvent, ProfilePaths, Runtime};
    use tokio::sync::broadcast::error::TryRecvError;

    let temp = tempdir().unwrap();
    let paths = ProfilePaths::preview(temp.path()).unwrap();
    let support = paths.support.clone();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let tint = handle
        .add_scene(Some("#123456".to_owned()), None)
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::ScenesChanged)));
    handle
        .select_scene(None, Some(tint.id.clone()))
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::ScenesChanged)));
    let saved = SceneLibrary::open(&support).unwrap();
    assert_eq!(saved.active_for(None).unwrap().tint, Some(0xff12_3456));

    // The override matters if the global scene changes later, but merely
    // pinning the already-visible backdrop must not retrigger its load.
    handle
        .seed_scene_for_card("a".into(), Some(tint.id.clone()))
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(
        handle
            .scenes()
            .await
            .unwrap()
            .active_for_card("a")
            .unwrap()
            .id,
        tint.id
    );
    handle
        .seed_scene_for_card("a".into(), Some("none".into()))
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert!(handle
        .scenes()
        .await
        .unwrap()
        .active_for_card("a")
        .is_none());
    handle
        .seed_scene_for_card("a".into(), Some("builtin:cozy-tea-corner".into()))
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::ScenesChanged)));
    assert!(SceneLibrary::open(&support)
        .unwrap()
        .active_for_card("a")
        .is_none());

    let original = handle.scenes().await.unwrap().entries().to_vec();
    fs::remove_file(support.join("scenes.json")).unwrap();
    fs::create_dir(support.join("scenes.json")).unwrap();
    assert!(handle
        .add_scene(Some("#654321".to_owned()), None)
        .await
        .is_err());
    assert_eq!(handle.scenes().await.unwrap().entries(), original);
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn removed_builtin_cannot_be_reactivated_by_card_mirrors_after_reopen() {
    use anima_runtime::{ProfilePaths, Runtime};
    use serde_json::{json, Value};

    let temp = tempdir().unwrap();
    let paths = ProfilePaths::preview(temp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let removed = "builtin:cozy-tea-corner";
    let fallback = "builtin:cute-streaming-room";
    h.select_scene(None, Some(fallback.into())).await.unwrap();
    let first = h
        .create_card("One", json!({"name":"One","extra":true}).to_string())
        .await
        .unwrap();
    h.set_card_background(&first.id, removed).await.unwrap();
    h.seed_scene_for_card(first.id.clone(), Some(removed.into()))
        .await
        .unwrap();
    // This imported card was never on stage. Its current choice is different;
    // only the stale modules mirror still refers to the deleted scene.
    let wrapped = h
        .create_card(
            "Two",
            json!({
                "spec":"chara_card_v2", "spec_version":"2.0", "data":{
                    "name":"Two", "extensions":{"airi":{
                        "active_state":{"activeBackgroundId":fallback},
                        "modules":{"activeBackgroundId":removed,"other":9}
                    }}
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    assert!(h.remove_scene(removed.into()).await.unwrap());
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    let saved: Value = serde_json::from_str(&h.export_card(&first.id).await.unwrap()).unwrap();
    assert_eq!(saved["extra"], true);
    let airi = &saved["extensions"]["airi"];
    assert_eq!(airi["active_state"]["activeBackgroundId"], "none");
    assert_eq!(airi["modules"]["activeBackgroundId"], "none");
    let selected = airi["active_state"]["activeBackgroundId"]
        .as_str()
        .map(str::to_owned);
    h.seed_scene_for_card(first.id.clone(), selected)
        .await
        .unwrap();
    let scenes = h.scenes().await.unwrap();
    assert!(
        entry_id(&scenes, removed),
        "the built-in itself is reseeded"
    );
    assert_eq!(scenes.active_for(Some(&first.id)).unwrap().id, fallback);
    let saved: Value = serde_json::from_str(&h.export_card(&wrapped.id).await.unwrap()).unwrap();
    let airi = &saved["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["activeBackgroundId"], fallback);
    assert_eq!(
        airi["modules"],
        json!({"activeBackgroundId":"none", "other":9})
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_scene_removal_preserves_card_documents_and_publishes_no_change() {
    use anima_runtime::{ProfilePaths, Runtime};
    use tokio::sync::broadcast::error::TryRecvError;

    let temp = tempdir().unwrap();
    let paths = ProfilePaths::preview(temp.path()).unwrap();
    let file = paths.support.join("scenes.json");
    let runtime = Runtime::open(paths).unwrap();
    let h = runtime.handle();
    let card = h
        .create_card("One", r#"{"name":"One"}"#.into())
        .await
        .unwrap();
    let id = "builtin:cozy-tea-corner";
    let before = h.set_card_background(&card.id, id).await.unwrap();
    h.seed_scene_for_card(card.id.clone(), Some(id.into()))
        .await
        .unwrap();
    let mut events = h.subscribe();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(h.remove_scene(id.into()).await.is_err());
    assert_eq!(h.export_card(&card.id).await.unwrap(), before.document);
    assert_eq!(
        h.scenes()
            .await
            .unwrap()
            .active_for_card(&card.id)
            .unwrap()
            .id,
        id
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    runtime.shutdown().await.unwrap();
}

#[test]
fn clearing_and_removing_scene_overrides_falls_back_without_cross_card_leaks() {
    let temp = tempdir().unwrap();
    let mut library = SceneLibrary::open(temp.path()).unwrap();
    let cozy_id = "builtin:cozy-tea-corner";
    let streaming_id = "builtin:cute-streaming-room";
    let tint = library.add_tint("#123456").unwrap();

    library.select(None, Some(cozy_id)).unwrap();
    let before_unknown = library
        .active_for_card("card-a")
        .map(|entry| entry.id.clone());
    assert!(library
        .select(Some("card-a"), Some("unknown-scene"))
        .is_err());
    assert_eq!(
        library
            .active_for_card("card-a")
            .map(|entry| entry.id.clone()),
        before_unknown
    );
    library.select(Some("card-a"), Some(&tint.id)).unwrap();
    library.select(Some("card-b"), Some(streaming_id)).unwrap();
    assert_eq!(library.active_for(Some("card-a")).unwrap().id, tint.id);
    assert_eq!(library.active_for(Some("card-b")).unwrap().id, streaming_id);

    library.seed_active_for_card("card-a", Some("unknown-scene"));
    assert_eq!(library.active_for_card("card-a").unwrap().id, tint.id);
    library.seed_active_for_card("card-a", Some("none"));
    assert!(library.active_for_card("card-a").is_none());
    assert_eq!(library.active_for(Some("card-a")).unwrap().id, cozy_id);

    assert!(library.remove(&tint.id).unwrap());
    assert_eq!(library.active_for(Some("card-a")).unwrap().id, cozy_id);
    assert_eq!(library.active_for(Some("card-b")).unwrap().id, streaming_id);

    assert!(library.remove(cozy_id).unwrap());
    assert_eq!(library.active_for(Some("card-b")).unwrap().id, streaming_id);
    assert!(library.remove(streaming_id).unwrap());
    assert!(library.active_for_card("card-b").is_none());
    assert!(library.active_for(Some("card-b")).is_none());
    assert!(library.active_id().is_none());

    // Builtins are seeded when reopening a library where they are absent, as
    // they were by the legacy store; removal clears all current dependents.
    let reopened = SceneLibrary::open(temp.path()).unwrap();
    assert!(entry_id(&reopened, cozy_id));
}
