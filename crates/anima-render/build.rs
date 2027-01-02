// SPDX-License-Identifier: MIT
//! Compiles the frozen render/texture C ABI plus the VRM backend into
//! `airi_render_backends`.
//!
//! The VRM pipeline itself lives in Rust (`src/vrm_native/`); the two C++
//! translation units here only hold the table bookkeeping the frozen
//! `render_contract.h` ABI expects.

use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let cpp = manifest_dir.join("cpp");

    let sources = ["render_contract", "vrm_backend"];
    for name in [
        "render_contract.cpp",
        "render_contract.h",
        "render_contract_internal.h",
        "vrm_backend.cpp",
        "vrm_backend.h",
    ] {
        println!("cargo:rerun-if-changed={}", cpp.join(name).display());
    }

    let mut backends = cc::Build::new();
    backends
        .cpp(true)
        .std("c++17")
        .include(&cpp)
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-unused-variable")
        .flag_if_supported("-w");
    for name in sources {
        backends.file(cpp.join(format!("{name}.cpp")));
    }
    backends.compile("airi_render_backends");
}
