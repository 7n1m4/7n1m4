// SPDX-License-Identifier: MIT
//! The frozen method-channel contract, expressed as data.
//!
//! The Dart half of the stage is already frozen (`model_runtime.dart`,
//! `method_channel_backend.dart`): one method channel per kind named
//! `org.moeru.airi/anima/model/<kind>`, with the methods and argument keys
//! below. This module is the native, byte-stable description of that same
//! contract so the Rust backend, the C ABI and any codegen agree on one source
//! of truth. It carries no logic and allocates nothing at call time beyond the
//! returned `String`.

use serde::Serialize;

/// Version of the render/texture contract. Bump when the method set or argument
/// keys change in a way that breaks an already-shipped native backend.
pub const CONTRACT_VERSION: &str = "1";

#[derive(Serialize)]
struct ContractDoc {
    version: &'static str,
    channel_prefix: &'static str,
    methods: &'static [MethodDoc],
}

#[derive(Serialize)]
struct MethodDoc {
    name: &'static str,
    args: &'static [&'static str],
    returns: &'static str,
}

const METHODS: &[MethodDoc] = &[
    MethodDoc {
        name: "load",
        args: &["path", "source"],
        returns: "handle:string, textureId:int",
    },
    MethodDoc {
        name: "setLipSync",
        args: &["handle", "weight"],
        returns: "void",
    },
    MethodDoc {
        name: "setEmotion",
        args: &["handle", "tag", "kind", "intensity", "seq", "tsMs"],
        returns: "void",
    },
    MethodDoc {
        name: "setAmbientPhase",
        args: &["handle", "phase"],
        returns: "void",
    },
    MethodDoc {
        name: "dispose",
        args: &["handle"],
        returns: "void",
    },
];

/// The frozen channel name prefix; the full channel is `<prefix><kind>`.
pub const CHANNEL_PREFIX: &str = "org.moeru.airi/anima/model/";

/// Serialize the frozen render/texture contract to stable JSON.
///
/// The output is deterministic (fixed field order, no maps) so it can be
/// diffed in tests and consumed by codegen without a schema drift check.
pub fn render_contract_json() -> String {
    let doc = ContractDoc {
        version: CONTRACT_VERSION,
        channel_prefix: CHANNEL_PREFIX,
        methods: METHODS,
    };
    serde_json::to_string(&doc).expect("contract doc is always serializable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_is_byte_stable() {
        let json = render_contract_json();
        assert_eq!(
            json,
            "{\"version\":\"1\",\"channel_prefix\":\"org.moeru.airi/anima/model/\",\"methods\":[{\"name\":\"load\",\"args\":[\"path\",\"source\"],\"returns\":\"handle:string, textureId:int\"},{\"name\":\"setLipSync\",\"args\":[\"handle\",\"weight\"],\"returns\":\"void\"},{\"name\":\"setEmotion\",\"args\":[\"handle\",\"tag\",\"kind\",\"intensity\",\"seq\",\"tsMs\"],\"returns\":\"void\"},{\"name\":\"setAmbientPhase\",\"args\":[\"handle\",\"phase\"],\"returns\":\"void\"},{\"name\":\"dispose\",\"args\":[\"handle\"],\"returns\":\"void\"}]}"
        );
    }
}
#[cfg(test)]
mod tdd_w163_tests {
    use super::*;
    use serde_json::Value;

    fn doc() -> Value {
        serde_json::from_str(&render_contract_json()).expect("contract json must parse")
    }
    fn methods(v: &Value) -> &Vec<Value> {
        v["methods"].as_array().expect("methods array")
    }
    fn names(v: &Value) -> Vec<&str> {
        methods(v)
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect()
    }
    fn args<'a>(v: &'a Value, name: &str) -> Vec<&'a str> {
        let m = methods(v)
            .iter()
            .find(|m| m["name"] == name)
            .unwrap_or_else(|| panic!("{name}"));
        m["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect()
    }

    #[test]
    fn parsed_top_level_fields_match_constants() {
        let v = doc();
        assert_eq!(v["version"], CONTRACT_VERSION);
        assert_eq!(v["channel_prefix"], CHANNEL_PREFIX);
        let mut top: Vec<&str> = v.as_object().unwrap().keys().map(|k| k.as_str()).collect();
        top.sort_unstable();
        assert_eq!(top, ["channel_prefix", "methods", "version"]);
        assert_eq!(CONTRACT_VERSION, "1");
        assert!(CHANNEL_PREFIX.ends_with('/'));
    }

    #[test]
    fn method_names_exact_order_and_unique() {
        let v = doc();
        let n = names(&v);
        assert_eq!(
            n,
            [
                "load",
                "setLipSync",
                "setEmotion",
                "setAmbientPhase",
                "dispose"
            ]
        );
        let mut uniq = n.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), 5);
        for kind in ["vrm", "live2d", "mmd", "spine"] {
            assert_eq!(
                format!("{CHANNEL_PREFIX}{kind}"),
                format!("org.moeru.airi/anima/model/{kind}")
            );
        }
    }

    #[test]
    fn args_per_method_exact() {
        let v = doc();
        assert_eq!(args(&v, "load"), ["path", "source"]);
        assert_eq!(args(&v, "setLipSync"), ["handle", "weight"]);
        assert_eq!(
            args(&v, "setEmotion"),
            ["handle", "tag", "kind", "intensity", "seq", "tsMs"]
        );
        assert_eq!(args(&v, "setAmbientPhase"), ["handle", "phase"]);
        assert_eq!(args(&v, "dispose"), ["handle"]);
        assert!(methods(&v).iter().all(|m| {
            let mut keys: Vec<&str> = m.as_object().unwrap().keys().map(|k| k.as_str()).collect();
            keys.sort_unstable();
            keys == ["args", "name", "returns"]
                && m["args"].as_array().unwrap().iter().all(|a| a.is_string())
        }));
    }

    #[test]
    fn handle_first_and_only_load_returns_values() {
        let v = doc();
        for name in ["setLipSync", "setEmotion", "setAmbientPhase", "dispose"] {
            assert_eq!(args(&v, name)[0], "handle", "{name}");
        }
        assert!(!args(&v, "load").contains(&"handle"));
        assert_eq!(args(&v, "load")[0], "path");
        let v = doc();
        for m in methods(&v) {
            let name = m["name"].as_str().unwrap();
            if name == "load" {
                assert_eq!(m["returns"], "handle:string, textureId:int");
            } else {
                assert_eq!(m["returns"], "void", "{name}");
            }
        }
    }

    #[test]
    fn deterministic_across_calls_and_no_whitespace() {
        let a = render_contract_json();
        let b = render_contract_json();
        assert_eq!(a, b);
        assert_eq!(a.len(), b.len());
        assert!(
            !a.contains('\n') && !a.contains(": "),
            "compact json expected: {a}"
        );
        assert!(a.starts_with('{') && a.ends_with('}'));
        assert!(serde_json::from_str::<Value>(&a).is_ok());
    }
}
