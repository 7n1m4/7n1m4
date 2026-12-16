// SPDX-License-Identifier: MIT
//! Live loopback WebSocket integration tests exercising the cards flow:
//! `cards.import`, `cards.list`, `cards.get`, `cards.outfits.set`,
//! `cards.export` and `cards.delete` end-to-end against the real compiled
//! `anima-daemon` binary via the shared `TestDaemon` harness.

mod common;

use common::TestDaemon;
use serde_json::json;

fn test_card_document() -> serde_json::Value {
    json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Hiyori",
            "description": "Companion test card",
            "extensions": {
                "airi": {
                    "version": "1",
                    "outfits": []
                }
            }
        }
    })
}

#[tokio::test]
async fn ws_cards_import_creates_and_lists_card() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let imported = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let card_id = imported["id"].as_str().expect("imported card id").to_string();
    assert_eq!(imported["name"], "Hiyori");
    assert_eq!(imported["renamed"], false);

    let list = client.rpc_expect_ok("cards.list", json!({})).await;
    assert!(list["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == card_id && c["name"] == "Hiyori"));

    client.close().await;
}

#[tokio::test]
async fn ws_cards_get_returns_full_document() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let imported = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let card_id = imported["id"].as_str().expect("imported card id").to_string();

    let fetched = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    let card = fetched["card"].as_object().expect("card present");
    assert_eq!(card["data"]["name"], "Hiyori");
    assert_eq!(card["data"]["description"], "Companion test card");
    assert_eq!(card["data"]["extensions"]["airi"]["version"], "1");

    client.close().await;
}

#[tokio::test]
async fn ws_cards_outfits_set_persists() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let imported = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let card_id = imported["id"].as_str().expect("imported card id").to_string();

    let outfits = json!([
        {
            "id": "winter-coat",
            "name": "Winter Coat",
            "defaultEnabled": true,
            "meshes": ["coat_mesh"],
            "expressions": { "warm_smile": 0.8 }
        }
    ]);
    let outfits_reply = client
        .rpc_expect_ok(
            "cards.outfits.set",
            json!({ "id": card_id, "outfits": outfits }),
        )
        .await;
    assert_eq!(outfits_reply["id"], card_id);
    assert_eq!(outfits_reply["outfits"][0]["id"], "winter-coat");

    let fetched = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    let card = fetched["card"].as_object().expect("card present");
    assert_eq!(card["data"]["extensions"]["airi"]["outfits"][0]["id"], "winter-coat");
    assert_eq!(
        card["data"]["extensions"]["airi"]["outfits"][0]["name"],
        "Winter Coat"
    );
    assert_eq!(
        card["data"]["extensions"]["airi"]["outfits"][0]["expressions"]["warm_smile"],
        0.8
    );

    client.close().await;
}

#[tokio::test]
async fn ws_cards_export_import_roundtrip() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let imported = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let card_id = imported["id"].as_str().expect("imported card id").to_string();

    let exported = client
        .rpc_expect_ok("cards.export", json!({ "id": card_id }))
        .await;
    assert!(exported["json"].as_str().unwrap().contains("Companion test card"));
    assert!(exported["pngBase64"].is_null());

    let reimported = client
        .rpc_expect_ok("cards.import", json!({ "card": exported["card"] }))
        .await;
    let reimported_id = reimported["id"].as_str().expect("reimported id").to_string();
    assert_ne!(reimported_id, card_id);
    assert_eq!(reimported["renamed"], true);
    assert!(reimported["name"].as_str().unwrap().contains("(2)"));

    let fetched = client
        .rpc_expect_ok("cards.get", json!({ "id": reimported_id }))
        .await;
    assert_eq!(fetched["card"]["data"]["name"], reimported["name"]);

    let list = client.rpc_expect_ok("cards.list", json!({})).await;
    assert!(list["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == reimported_id));

    client.close().await;
}

#[tokio::test]
async fn ws_cards_list_paging() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let first = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let second_doc = json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Second Card",
            "description": "Another companion",
            "extensions": { "airi": { "version": "1", "outfits": [] } }
        }
    });
    let second = client
        .rpc_expect_ok("cards.import", json!({ "card": second_doc }))
        .await;

    let page1 = client
        .rpc_expect_ok("cards.list", json!({ "limit": 1 }))
        .await;
    assert_eq!(page1["cards"].as_array().unwrap().len(), 1);
    assert_eq!(page1["truncated"], true);
    let cursor = page1["cursor"].clone();

    let page2 = client
        .rpc_expect_ok("cards.list", json!({ "limit": 1, "cursor": cursor }))
        .await;
    assert_eq!(page2["cards"].as_array().unwrap().len(), 1);
    let ids: Vec<String> = page1["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    let ids2: Vec<String> = page2["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert_ne!(ids[0], ids2[0]);
    assert!(
        ids.contains(&first["id"].as_str().unwrap().to_string())
            || ids.contains(&second["id"].as_str().unwrap().to_string())
    );
    assert!(
        ids2.contains(&first["id"].as_str().unwrap().to_string())
            || ids2.contains(&second["id"].as_str().unwrap().to_string())
    );

    client.close().await;
}

#[tokio::test]
async fn ws_cards_delete_removes_card() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let imported = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    let card_id = imported["id"].as_str().expect("imported card id").to_string();

    let list_before = client.rpc_expect_ok("cards.list", json!({})).await;
    assert!(list_before["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == card_id));

    let del = client
        .rpc_expect_ok("cards.delete", json!({ "id": card_id }))
        .await;
    assert_eq!(del["deleted"], true);

    let list_after = client.rpc_expect_ok("cards.list", json!({})).await;
    assert!(!list_after["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == card_id));

    let del_again = client
        .rpc_expect_ok("cards.delete", json!({ "id": card_id }))
        .await;
    assert_eq!(del_again["deleted"], false);

    client.close().await;
}

#[tokio::test]
async fn ws_cards_import_collision_rename() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let first = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    assert_eq!(first["renamed"], false);
    assert_eq!(first["name"], "Hiyori");

    let second = client
        .rpc_expect_ok(
            "cards.import",
            json!({ "card": test_card_document() }),
        )
        .await;
    assert_eq!(second["renamed"], true);
    assert_eq!(second["name"], "Hiyori (2)");
    assert_ne!(second["id"], first["id"]);

    let list = client.rpc_expect_ok("cards.list", json!({})).await;
    let names: Vec<String> = list["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"Hiyori".to_string()));
    assert!(names.contains(&"Hiyori (2)".to_string()));

    client.close().await;
}
