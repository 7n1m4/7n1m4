//! Deterministic integration tests for the frozen render/texture wire contract
//! in `crates/anima-render/src/contract/wire.rs`.
//!
//! Only the exact public exports of the `wire` module are exercised:
//! `CONTRACT_VERSION`, `CHANNEL_PREFIX`, and `render_contract_json`. No private
//! internals (`METHODS`, `ContractDoc`, `MethodDoc`) are referenced.

use serde_json::Value;

use anima_render::contract::wire;

fn contract_doc() -> Value {
    serde_json::from_str(&wire::render_contract_json()).expect("contract json must parse")
}

fn method_names(doc: &Value) -> Vec<String> {
    doc["methods"]
        .as_array()
        .expect("methods array")
        .iter()
        .map(|m| m["name"].as_str().expect("method name").to_string())
        .collect()
}

/// Frozen wire version and channel prefix constants.
#[test]
fn wire_constants_are_frozen() {
    assert_eq!(wire::CONTRACT_VERSION, "1");
    assert_eq!(
        wire::CHANNEL_PREFIX,
        "org.moeru.airi/anima/model/",
        "channel prefix is the frozen channel name prefix"
    );
    assert!(wire::CHANNEL_PREFIX.ends_with('/'));
}

/// Round-trip: serialize to JSON, parse back, and confirm stability/compactness.
#[test]
fn render_contract_json_round_trip_is_deterministic_and_compact() {
    let a = wire::render_contract_json();
    let b = wire::render_contract_json();
    assert_eq!(a, b, "render_contract_json must be deterministic");
    assert_eq!(a.len(), b.len());
    assert!(
        !a.contains('\n'),
        "compact json must not contain newlines: {a}"
    );
    assert!(
        !a.contains(": "),
        "compact json must not contain ': ' separators: {a}"
    );
    assert!(a.starts_with('{') && a.ends_with('}'), "json object: {a}");
    let parsed: Value = serde_json::from_str(&a).expect("contract json must be valid");
    let reserialized = serde_json::to_string(&parsed).expect("parsed value re-serializes");
    let roundtripped: Value =
        serde_json::from_str(&reserialized).expect("reserialized json must parse");
    assert_eq!(
        parsed, roundtripped,
        "parsed then re-serialized must round-trip"
    );
}

/// Frozen wire indices/enums: exactly five methods in the frozen order, each once.
#[test]
fn contract_json_methods_are_frozen_in_order_and_unique() {
    let doc = contract_doc();
    let names = method_names(&doc);
    assert_eq!(
        names.iter().map(|s| s.as_str()).collect::<Vec<&str>>(),
        [
            "load",
            "setLipSync",
            "setEmotion",
            "setAmbientPhase",
            "dispose"
        ],
        "frozen method order: {names:?}"
    );
    assert_eq!(names.len(), 5, "exactly five frozen methods");
    let mut uniq: Vec<String> = names.clone();
    uniq.sort_unstable();
    uniq.dedup();
    assert_eq!(uniq.len(), 5, "no duplicate method names");
    let mut top_keys: Vec<&str> = doc
        .as_object()
        .expect("top-level object")
        .keys()
        .map(|k| k.as_str())
        .collect();
    top_keys.sort_unstable();
    assert_eq!(top_keys, vec!["channel_prefix", "methods", "version"]);
}

/// Every frozen method's argument list and return value are byte-stable.
#[test]
fn contract_json_each_method_args_and_returns_are_frozen() {
    let doc = contract_doc();
    let expected = [
        (
            "load",
            &["path", "source"] as &[&str],
            "handle:string, textureId:int",
        ),
        ("setLipSync", &["handle", "weight"], "void"),
        (
            "setEmotion",
            &["handle", "tag", "kind", "intensity", "seq", "tsMs"],
            "void",
        ),
        ("setAmbientPhase", &["handle", "phase"], "void"),
        ("dispose", &["handle"], "void"),
    ];
    for (name, args, returns) in expected {
        let m = doc["methods"]
            .as_array()
            .expect("methods array")
            .iter()
            .find(|m| m["name"] == name)
            .unwrap_or_else(|| panic!("missing frozen method {name}"));
        let got_args: Vec<&str> = m["args"]
            .as_array()
            .expect("args array")
            .iter()
            .map(|a| a.as_str().expect("arg string"))
            .collect();
        assert_eq!(got_args, args, "args for {name}");
        assert_eq!(
            m["returns"].as_str().expect("returns string"),
            returns,
            "returns for {name}"
        );
        let mut keys: Vec<&str> = m
            .as_object()
            .expect("method object")
            .keys()
            .map(|k| k.as_str())
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, vec!["args", "name", "returns"], "method {name} keys");
    }
}

/// Invalid/unknown handling: unknown methods and unknown args are absent.
#[test]
fn contract_json_has_no_unknown_methods_or_args() {
    let doc = contract_doc();
    let names = method_names(&doc);
    for unknown in [
        "setMotion",
        "setExpression",
        "loadTexture",
        "createTexture",
        "render",
    ] {
        assert!(
            !names.iter().any(|s| s == unknown),
            "unknown method {unknown} must not appear in frozen contract"
        );
    }
    let known_args: &[&str] = &[
        "path",
        "source",
        "handle",
        "weight",
        "tag",
        "kind",
        "intensity",
        "seq",
        "tsMs",
        "phase",
    ];
    for m in doc["methods"].as_array().expect("methods array").iter() {
        for a in m["args"].as_array().expect("args array").iter() {
            let arg = a.as_str().expect("arg string");
            assert!(
                known_args.contains(&arg),
                "unknown arg {arg} in method {}",
                m["name"].as_str().expect("name")
            );
        }
    }
}

/// The channel prefix builds each frozen per-kind channel name.
#[test]
fn channel_prefix_builds_frozen_channels_for_each_kind() {
    for kind in ["vrm", "spine", "mmd", "live2d"] {
        let channel = format!("{}{kind}", wire::CHANNEL_PREFIX);
        assert_eq!(
            channel,
            format!("org.moeru.airi/anima/model/{kind}"),
            "channel for {kind}"
        );
        assert!(channel.starts_with(wire::CHANNEL_PREFIX));
    }
}
