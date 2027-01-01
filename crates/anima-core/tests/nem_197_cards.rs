//! Deterministic edge-case integration tests for `anima_core::cards`.
//!
//! Exercises only public exports of `anima_core`: `parse_card_json`,
//! `extract_card_from_png`, `card_to_json_bytes`, `CardSpec`,
//! `CharacterCard`, `CardData`, `Extensions`, `AiriExtension`, `AiriOutfit`,
//! `AiriOutfitType` (via `anima_core::cards`).

use std::collections::BTreeMap;

use anima_core::cards::{
    card_to_json_bytes, extract_card_from_png, parse_card_json, AiriOutfitType, CardSpec,
    CharacterCard,
};

fn v3_card_json() -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": "Vee Three",
            "description": "A v3 character.",
            "personality": "curious",
            "scenario": "a test bench",
            "first_mes": "Hello.",
            "mes_example": "<START>\n{{char}}: hi",
            "alternate_greetings": ["Hi there!"],
            "group_only_greetings": [],
            "character_version": "1.0",
            "creator": "qa",
            "creator_notes": "edge cases",
            "system_prompt": "be precise",
            "post_history_instructions": "stay in character",
            "tags": ["edge", "v3"],
            "creation_date": 1_700_000_000_000_i64,
            "modification_date": 1_700_000_100_000_i64,
            "nickname": "Vee",
            "source": ["https://example.com"],
            "assets": [
                { "ext": "png", "name": "icon", "type": "icon", "uri": "ccdefault:" }
            ],
            "extensions": {
                "talkativeness": 0.7,
                "airi": {
                    "outfits": [
                        {
                            "id": "casual",
                            "name": "Casual",
                            "type": "base",
                            "meshes": ["body", "head"],
                            "expressions": { "smile": 0.8 },
                            "defaultEnabled": true
                        },
                        {
                            "id": "formal",
                            "name": "Formal",
                            "type": "overlay",
                            "meshes": ["jacket"],
                            "defaultEnabled": false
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

fn v2_card_json() -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Edge V2",
            "description": "a v2 description",
            "system_prompt": "You are edge v2.",
            "first_mes": "hi",
            "tags": ["v2"],
            "extensions": {}
        }
    })
}

#[test]
fn ccv3_parses_with_airi_outfits_and_defaults_missing_fields() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v3_card_json()).unwrap()).expect("v3 parses");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.spec_version.as_deref(), Some("3.0"));
    assert_eq!(card.name(), "Vee Three");
    assert_eq!(card.nickname(), Some("Vee"));
    assert_eq!(card.data.description, "A v3 character.");
    assert_eq!(card.data.system_prompt, "be precise");
    assert_eq!(card.data.tags, vec!["edge", "v3"]);
    assert_eq!(card.data.assets.as_ref().unwrap().len(), 1);
    assert_eq!(card.data.group_only_greetings, Vec::<String>::new());

    let airi = card.airi_extension().expect("extensions.airi present");
    let outfits = airi.outfits.as_ref().expect("outfits present");
    assert_eq!(outfits.len(), 2);
    assert_eq!(outfits[0].id, "casual");
    assert_eq!(outfits[0].name, "Casual");
    assert_eq!(outfits[0].outfit_type, Some(AiriOutfitType::Base));
    assert_eq!(
        outfits[0].meshes.as_ref(),
        Some(&vec!["body".to_string(), "head".to_string()])
    );
    assert_eq!(
        outfits[0].expressions.as_ref(),
        Some(&BTreeMap::from([("smile".to_string(), 0.8)]))
    );
    assert_eq!(outfits[0].default_enabled, Some(true));
    assert_eq!(outfits[1].id, "formal");
    assert_eq!(outfits[1].outfit_type, Some(AiriOutfitType::Overlay));
    assert_eq!(outfits[1].default_enabled, Some(false));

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
fn ccv2_parses_without_airi_extension() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v2_card_json()).unwrap()).expect("v2 parses");
    assert_eq!(card.spec, CardSpec::V2);
    assert_eq!(card.spec_version.as_deref(), Some("2.0"));
    assert_eq!(card.name(), "Edge V2");
    assert_eq!(card.data.system_prompt, "You are edge v2.");
    assert!(card.airi_extension().is_none());
    // Missing v3-only fields default.
    assert!(card.data.assets.is_none());
    assert_eq!(card.data.group_only_greetings, Vec::<String>::new());
}

#[test]
fn legacy_flat_card_without_spec_parses_as_v2() {
    let flat = serde_json::json!({
        "name": "Flat Fiona",
        "description": "flat",
        "first_mes": "hey",
        "personality": "",
        "scenario": "",
        "mes_example": ""
    });
    let card = parse_card_json(&serde_json::to_vec(&flat).unwrap()).unwrap();
    assert_eq!(card.spec, CardSpec::V2);
    assert!(card.spec_version.is_none());
    assert_eq!(card.name(), "Flat Fiona");
    assert_eq!(card.data.first_mes, "hey");
}

#[test]
fn missing_required_name_is_rejected() {
    for bad in [
        serde_json::json!({ "description": "no name" }),
        serde_json::json!({ "spec": "chara_card_v3", "data": { "description": "no name" } }),
        serde_json::json!({ "spec": "chara_card_v2", "data": { "description": "no name" } }),
    ] {
        assert!(
            parse_card_json(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "missing name must error: {bad}"
        );
    }
}

#[test]
fn malformed_json_and_garbage_are_rejected_without_panic() {
    let inputs: Vec<Vec<u8>> = vec![
        b"not json at all".to_vec(),
        b"".to_vec(),
        br#"{"spec":"chara_card_v2","data":{"name":"X""#.to_vec(), // truncated
        br#"{"spec":"bogus","data":{"name":"X"}"#.to_vec(),        // invalid spec
        vec![0xff, 0xfe],
        b"{".to_vec(),
        b"[]".to_vec(),
        br#"{"spec":"chara_card_v3","data":null}"#.to_vec(),
    ];
    for bytes in inputs {
        let value = bytes.clone();
        let err_text = format!("{value:?}");
        let result = std::panic::catch_unwind(move || parse_card_json(&value));
        assert!(result.is_ok(), "parse_card_json must not panic");
        assert!(result.unwrap().is_err(), "must error: {err_text}");
    }
}

#[test]
fn unknown_extra_fields_in_extensions_survive_round_trip() {
    let mut json = v3_card_json();
    json["data"]["extensions"]["airi"]["x_vendor_probe"] = serde_json::json!({"nested": [1, 2, 3]});
    json["data"]["extensions"]["vendor_key"] = serde_json::json!("vendor");

    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&json).unwrap()).expect("unknown keys parse");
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
fn card_to_json_bytes_round_trip_preserves_all_fields() {
    let original: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v3_card_json()).unwrap()).unwrap();
    let bytes = card_to_json_bytes(&original).expect("serialize");
    let reparsed: CharacterCard = parse_card_json(&bytes).unwrap();
    assert_eq!(reparsed, original);
    assert_eq!(reparsed.spec, CardSpec::V3);
    assert_eq!(reparsed.spec_version.as_deref(), Some("3.0"));
    assert_eq!(reparsed.name(), "Vee Three");
    assert_eq!(reparsed.nickname(), Some("Vee"));
    let reparsed_airi = reparsed.airi_extension().expect("airi present");
    assert_eq!(reparsed_airi.outfits.as_ref().unwrap().len(), 2);
}

#[test]
fn png_ttext_chunk_with_raw_json_payload_is_accepted() {
    // Deterministic minimal 1x1 PNG with a `ccv3` tEXt chunk holding raw JSON.
    let payload = serde_json::to_string(&v3_card_json()).unwrap();
    let png_bytes = minimal_png_with_text_chunk("ccv3", &payload);
    let card = extract_card_from_png(&png_bytes).unwrap();
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.name(), "Vee Three");
    assert!(card.airi_extension().is_some());
    let airi = card.airi_extension().unwrap();
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 2);
}

#[test]
fn png_invalid_png_bytes_error_without_panic() {
    for bytes in [
        b"".to_vec(),
        b"not a png at all".to_vec(),
        vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
    ] {
        let value = bytes.clone();
        let err_text = format!("{value:?}");
        let result = std::panic::catch_unwind(move || extract_card_from_png(&value));
        assert!(result.is_ok(), "extract_card_from_png must not panic");
        assert!(
            result.unwrap().is_err(),
            "invalid PNG must error: {err_text}"
        );
    }
}

#[test]
fn png_no_card_chunk_errors_with_keyword_list() {
    let png_bytes = minimal_png_with_text_chunk("notacard", "hello");
    let err = extract_card_from_png(&png_bytes).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("ccv3"), "unexpected message: {msg}");
    assert!(msg.contains("notacard"), "unexpected message: {msg}");
}

fn minimal_png_with_text_chunk(keyword: &str, text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk(keyword.to_string(), text.to_string())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 0, 0]).unwrap();
    }
    out
}
