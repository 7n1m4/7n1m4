//! Edge-case tests for character-card parsing (CC v2 / CC v3), AIRI
//! extensions, outfit serde, and PNG card import.
//!
//! These tests are deterministic (no PNG fixture generation) and cover
//! malformed input, unknown-field preservation, and outfit round-trips.

use std::collections::BTreeMap;

use anima_core::cards::{
    extract_card_from_png, parse_card_json, AiriOutfit, AiriOutfitType, CardSpec, CharacterCard,
};

fn ccv2_json() -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Edge V2",
            "description": "a v2 description",
            "system_prompt": "You are edge v2.",
            "first_mes": "hi",
            "tags": ["v2"]
        }
    })
}

fn ccv3_json() -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": "Edge V3",
            "description": "a v3 description",
            "system_prompt": "You are edge v3.",
            "extensions": {
                "airi": {
                    "outfits": [
                        {
                            "id": "casual",
                            "name": "Casual",
                            "type": "base",
                            "meshes": ["body", "head"],
                            "expressions": {"smile": 0.8},
                            "defaultEnabled": true
                        }
                    ],
                    "acting": {
                        "pacing": {
                            "enabled": true,
                            "kFast": 0.5,
                            "pacingProfile": "snappy"
                        }
                    }
                }
            }
        }
    })
}

#[test]
fn ccv2_parses_preserving_name_description_system_prompt() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&ccv2_json()).unwrap()).expect("ccv2 json parses");
    assert_eq!(card.spec, CardSpec::V2);
    assert_eq!(card.name(), "Edge V2");
    assert_eq!(card.data.description, "a v2 description");
    assert_eq!(card.data.system_prompt, "You are edge v2.");
}

#[test]
fn ccv3_parses_outfits_and_acting_pacing_metadata() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&ccv3_json()).unwrap()).expect("ccv3 json parses");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.name(), "Edge V3");
    assert_eq!(card.data.system_prompt, "You are edge v3.");

    let airi = card.airi_extension().expect("extensions.airi present");
    let outfits = airi.outfits.as_ref().expect("outfits present");
    assert_eq!(outfits.len(), 1);
    let outfit = &outfits[0];
    assert_eq!(outfit.id, "casual");
    assert_eq!(outfit.name, "Casual");
    assert_eq!(
        outfit.meshes.as_ref(),
        Some(&vec!["body".to_string(), "head".to_string()])
    );
    assert_eq!(
        outfit.expressions.as_ref(),
        Some(&BTreeMap::from([("smile".to_string(), 0.8)]))
    );
    assert_eq!(outfit.default_enabled, Some(true));
    assert_eq!(outfit.outfit_type, Some(AiriOutfitType::Base));

    let acting = airi.acting.as_ref().expect("acting present");
    let pacing = acting.pacing.as_ref().expect("pacing present");
    assert!(pacing.enabled);
    assert_eq!(pacing.k_fast, Some(0.5));
    assert_eq!(
        pacing.pacing_profile,
        Some(anima_core::cards::AiriPacingProfile::Snappy)
    );
}

#[test]
fn malformed_json_returns_err_no_panic() {
    for bytes in [
        b"not json at all".to_vec(),
        b"".to_vec(),
        br#"{"spec":"chara_card_v2","data":{"name":"X""#.to_vec(), // truncated
        br#"{"spec":"bogus","data":{"name":"X"}"#.to_vec(),        // invalid spec
        vec![0xff, 0xfe],
    ] {
        let value = bytes.clone();
        let result = std::panic::catch_unwind(move || parse_card_json(&value));
        assert!(result.is_ok(), "parse_card_json must not panic");
        assert!(
            result.unwrap().is_err(),
            "malformed input must error: {bytes:?}"
        );
    }
}

#[test]
fn unknown_extra_fields_in_extensions_survive_round_trip() {
    let mut json = ccv3_json();
    json["data"]["extensions"]["airi"]["x_vendor_probe"] = serde_json::json!({"nested": [1, 2, 3]});
    json["data"]["extensions"]["vendor_key"] = serde_json::json!("vendor");

    let card: CharacterCard = parse_card_json(&serde_json::to_vec(&json).unwrap())
        .expect("json with unknown keys parses");
    assert_eq!(
        card.data.extensions.extra["vendor_key"],
        serde_json::json!("vendor")
    );
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(
        airi.extra["x_vendor_probe"]["nested"][1],
        serde_json::json!(2)
    );

    // Round-trip preserves unknown keys.
    let serialized = serde_json::to_vec(&card).unwrap();
    let reparsed: CharacterCard = parse_card_json(&serialized).unwrap();
    assert_eq!(
        reparsed.data.extensions.extra["vendor_key"],
        serde_json::json!("vendor")
    );
    let reparsed_airi = reparsed.airi_extension().expect("airi present");
    assert_eq!(
        reparsed_airi.extra["x_vendor_probe"]["nested"][2],
        serde_json::json!(3)
    );
}

#[test]
fn airi_outfit_serde_round_trip_preserves_fields() {
    let outfit = AiriOutfit {
        id: "formal".to_string(),
        name: "Formal".to_string(),
        icon: Some("mdi:suit".to_string()),
        tag: Some("event".to_string()),
        meshes: Some(vec!["jacket".to_string(), "tie".to_string()]),
        outfit_type: Some(AiriOutfitType::Overlay),
        expressions: Some(BTreeMap::from([("serious".to_string(), 0.9)])),
        default_enabled: Some(false),
        extra: BTreeMap::from([("x_probe".to_string(), serde_json::json!(7))]),
    };

    let json = serde_json::to_value(&outfit).unwrap();
    assert_eq!(json["id"], "formal");
    assert_eq!(json["name"], "Formal");
    assert_eq!(json["meshes"], serde_json::json!(["jacket", "tie"]));
    assert_eq!(json["type"], "overlay");
    assert_eq!(json["defaultEnabled"], false);
    assert_eq!(json["expressions"]["serious"], 0.9);
    assert_eq!(json["x_probe"], 7);

    let reparsed: AiriOutfit = serde_json::from_value(json).unwrap();
    assert_eq!(reparsed, outfit);
    assert_eq!(reparsed.id, "formal");
    assert_eq!(reparsed.name, "Formal");
    assert_eq!(
        reparsed.meshes.as_ref(),
        Some(&vec!["jacket".to_string(), "tie".to_string()])
    );
    assert_eq!(
        reparsed.expressions.as_ref(),
        Some(&BTreeMap::from([("serious".to_string(), 0.9)]))
    );
    assert_eq!(reparsed.outfit_type, Some(AiriOutfitType::Overlay));
    assert_eq!(reparsed.default_enabled, Some(false));
    assert_eq!(reparsed.extra["x_probe"], 7);
}

#[test]
fn empty_and_invalid_png_bytes_return_err() {
    for bytes in [
        b"".to_vec(),
        b"not a png at all".to_vec(),
        vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
    ] {
        let value = bytes.clone();
        let result = std::panic::catch_unwind(move || extract_card_from_png(&value));
        assert!(result.is_ok(), "extract_card_from_png must not panic");
        assert!(
            result.unwrap().is_err(),
            "invalid PNG bytes must error: {bytes:?}"
        );
    }
}
