//! Deterministic integration tests for the character-card import pipeline.
//!
//! Covers CCv2/CCv3 JSON parsing, PNG `tEXt`/`chara`/`ccv3` chunk import,
//! `extensions.airi` outfits inspection and round-trip export/re-import,
//! and malformed input rejection.

use std::collections::BTreeMap;

use anima_core::cards::{
    card_to_json_bytes, extract_card_from_png, parse_card_json, AiriOutfitType, CardSpec,
    CharacterCard,
};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::json;

fn v3_card_json() -> serde_json::Value {
    json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": "Vee Three",
            "description": "A v3 character.",
            "first_mes": "Hello.",
            "nickname": "Vee",
            "extensions": {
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
                    ]
                }
            }
        }
    })
}

fn v2_card_json() -> serde_json::Value {
    json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Edge V2",
            "description": "a v2 description",
            "first_mes": "hi",
            "extensions": {
                "airi": {
                    "outfits": [
                        { "id": "base", "name": "Base Outfit", "type": "base", "defaultEnabled": true }
                    ]
                }
            }
        }
    })
}

fn build_png_with_text_chunk(keyword: &str, text: &str) -> Vec<u8> {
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

#[test]
fn ccv3_wrapped_json_with_outfits_parses() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v3_card_json()).unwrap()).expect("v3 parses");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.spec_version.as_deref(), Some("3.0"));
    assert_eq!(card.name(), "Vee Three");
    assert_eq!(card.nickname(), Some("Vee"));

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
}

#[test]
fn ccv2_wrapped_json_with_outfits_parses() {
    let card: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v2_card_json()).unwrap()).expect("v2 parses");
    assert_eq!(card.spec, CardSpec::V2);
    assert_eq!(card.spec_version.as_deref(), Some("2.0"));
    assert_eq!(card.name(), "Edge V2");

    let airi = card.airi_extension().expect("extensions.airi present");
    let outfits = airi.outfits.as_ref().expect("outfits present");
    assert_eq!(outfits.len(), 1);
    assert_eq!(outfits[0].id, "base");
    assert_eq!(outfits[0].outfit_type, Some(AiriOutfitType::Base));
    assert_eq!(outfits[0].default_enabled, Some(true));
}

#[test]
fn legacy_flat_card_without_spec_parses_as_v2() {
    let flat = json!({
        "name": "Flat Fiona",
        "description": "flat",
        "first_mes": "hey",
        "extensions": {
            "airi": {
                "outfits": [
                    { "id": "flat", "name": "Flat", "type": "overlay" }
                ]
            }
        }
    });
    let card = parse_card_json(&serde_json::to_vec(&flat).unwrap()).unwrap();
    assert_eq!(card.spec, CardSpec::V2);
    assert!(card.spec_version.is_none());
    assert_eq!(card.name(), "Flat Fiona");
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 1);
    assert_eq!(airi.outfits.as_ref().unwrap()[0].id, "flat");
}

#[test]
fn outfits_roundtrip_export_and_reimport_identical() {
    let original: CharacterCard =
        parse_card_json(&serde_json::to_vec(&v3_card_json()).unwrap()).unwrap();

    // Export to wrapped JSON and re-import: identical.
    let bytes = card_to_json_bytes(&original).expect("serialize");
    let reparsed: CharacterCard = parse_card_json(&bytes).unwrap();
    assert_eq!(reparsed, original);
    assert_eq!(reparsed.spec, CardSpec::V3);
    assert_eq!(reparsed.name(), "Vee Three");

    // Modify an outfit and re-export: changes survive round-trip.
    let mut modified = original.clone();
    let airi_mut = modified
        .data
        .extensions
        .airi
        .as_mut()
        .expect("airi present");
    let outfits_mut = airi_mut.outfits.as_mut().expect("outfits present");
    outfits_mut[0].name = "Casual Edited".to_string();
    outfits_mut[0].default_enabled = Some(false);

    let edited_bytes = card_to_json_bytes(&modified).expect("serialize edited");
    let edited_reparsed: CharacterCard = parse_card_json(&edited_bytes).unwrap();
    assert_eq!(edited_reparsed, modified);
    assert_eq!(
        edited_reparsed
            .airi_extension()
            .unwrap()
            .outfits
            .as_ref()
            .unwrap()[0]
            .name,
        "Casual Edited"
    );
    assert_eq!(
        edited_reparsed
            .airi_extension()
            .unwrap()
            .outfits
            .as_ref()
            .unwrap()[0]
            .default_enabled,
        Some(false)
    );
}

#[test]
fn png_ccv3_base64_text_chunk_imports_and_parses() {
    let payload = serde_json::to_string(&v3_card_json()).unwrap();
    let encoded = B64.encode(payload);
    let png_bytes = build_png_with_text_chunk("ccv3", &encoded);
    let card = extract_card_from_png(&png_bytes).expect("ccv3 png extracts");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.name(), "Vee Three");
    assert_eq!(card.nickname(), Some("Vee"));
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 2);
    assert_eq!(
        airi.outfits.as_ref().unwrap()[0].outfit_type,
        Some(AiriOutfitType::Base)
    );
    assert_eq!(
        airi.outfits.as_ref().unwrap()[0].default_enabled,
        Some(true)
    );
}

#[test]
fn png_chara_base64_text_chunk_imports_and_parses() {
    let payload = serde_json::to_string(&v2_card_json()).unwrap();
    let encoded = B64.encode(payload);
    let png_bytes = build_png_with_text_chunk("chara", &encoded);
    let card = extract_card_from_png(&png_bytes).expect("chara png extracts");
    assert_eq!(card.spec, CardSpec::V2);
    assert_eq!(card.name(), "Edge V2");
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 1);
    assert_eq!(
        airi.outfits.as_ref().unwrap()[0].outfit_type,
        Some(AiriOutfitType::Base)
    );
}

#[test]
fn png_raw_json_text_chunk_imports_without_base64() {
    let payload = serde_json::to_string(&v3_card_json()).unwrap();
    let png_bytes = build_png_with_text_chunk("ccv3", &payload);
    let card = extract_card_from_png(&png_bytes).expect("raw json png extracts");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.name(), "Vee Three");
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 2);
}

#[test]
fn png_corrupted_chunk_crc_errors() {
    let mut png = build_png_with_text_chunk("ccv3", "some payload text here");
    // Corrupt a byte in the tEXt chunk payload to break the chunk CRC.
    if let Some(pos) = png.windows(4).position(|w| w == b"ccv3") {
        let payload_start = pos + 5; // 4-byte keyword + 1 null separator
        if payload_start < png.len() {
            png[payload_start] ^= 0xFF;
        }
    }
    assert!(
        extract_card_from_png(&png).is_err(),
        "corrupted PNG chunk must error"
    );
}

#[test]
fn png_invalid_base64_and_invalid_json_errors() {
    let png_bytes = build_png_with_text_chunk("ccv3", "!!!not base64!!! not json either!!!");
    assert!(
        extract_card_from_png(&png_bytes).is_err(),
        "invalid base64 + invalid json must error"
    );
}

#[test]
fn missing_required_name_is_rejected() {
    for bad in [
        json!({ "spec": "chara_card_v3", "data": { "description": "no name" } }),
        json!({ "spec": "chara_card_v2", "data": { "description": "no name" } }),
        json!({ "data": { "description": "no name" } }),
        json!({ "spec": "chara_card_v3", "data": {} }),
    ] {
        assert!(
            parse_card_json(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "missing name must error: {bad}"
        );
    }
}

#[test]
fn ccv3_wins_over_chara_when_both_present() {
    let v3_payload = serde_json::to_string(&v3_card_json()).unwrap();
    let v2_payload = serde_json::to_string(&v2_card_json()).unwrap();

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("chara".to_string(), B64.encode(&v2_payload))
            .unwrap();
        encoder
            .add_text_chunk("ccv3".to_string(), B64.encode(&v3_payload))
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 0, 0]).unwrap();
    }

    let card = extract_card_from_png(&out).expect("both chunks png extracts");
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.name(), "Vee Three");
    assert_eq!(card.spec_version.as_deref(), Some("3.0"));
    let airi = card.airi_extension().expect("airi present");
    assert_eq!(airi.outfits.as_ref().unwrap().len(), 2);
}
