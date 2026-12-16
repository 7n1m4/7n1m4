// SPDX-License-Identifier: MIT
//! Compiles the vendored spine-cpp line into the crate.
//!
//! spine-cpp exports its symbols under the single `spine` C++ namespace and
//! carries no per-version namespacing, so only one runtime line can be linked
//! into a single binary. The default line is 4.2 (matches the Vue package's
//! `^4.2.0` main dependency). Set `AIRI_SPINE_RUNTIME=4.1.00` (or `4.0.64`)
//! at build time to compile a different vendored line instead.

use std::env;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let vendor_root = manifest_dir.join("../../third-party/spine-runtimes");

    let runtime = env::var("AIRI_SPINE_RUNTIME").unwrap_or_else(|_| "4.2".to_string());
    let runtime_dir = vendor_root.join(&runtime);
    let spine_root = runtime_dir.join("spine-cpp");
    let include_dir = spine_root.join("include");
    let src_dir = spine_root.join("src");

    assert!(
        include_dir.is_dir() && src_dir.is_dir(),
        "vendored spine-cpp not found at {} — expected include/ and src/ (see third-party/spine-runtimes/VERSIONS.md)",
        spine_root.display()
    );

    // Header of the selected line, only used for the #if in the shell.
    let is_4_2 = runtime.starts_with("4.2");

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(&include_dir)
        .include(manifest_dir.join("cpp"))
        .define(
            if is_4_2 {
                "AIRI_SPINE_42"
            } else {
                "AIRI_SPINE_PRE_42"
            },
            None,
        )
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-unused-variable")
        .flag_if_supported("-w"); // vendored third-party code; keep our warnings for our code

    for entry in walk_cpp(&src_dir) {
        build.file(entry);
    }
    // Cubism SDK detection (Live2D Core). Only a user-supplied SDK under
    // AIRI_CUBISM_NATIVE_DIR counts; nothing is downloaded or vendored.
    println!("cargo:rerun-if-env-changed=AIRI_CUBISM_NATIVE_DIR");
    println!("cargo:rerun-if-env-changed=AIRI_CUBISM_DISABLE_CACHE");
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/live2d_cubism_abi.h").display()
    );
    let cubism_sdk = find_cubism_sdk();
    if env::var_os("CARGO_FEATURE_LIVE2D").is_some() && cubism_sdk.is_none() {
        panic!(
            "anima-render: the `live2d` feature requires the Cubism SDK for Native, \
             but no valid SDK was found at AIRI_CUBISM_NATIVE_DIR or in the \
             git-ignored local cache .cache/cubism-native (expected \
             <dir>/Core/include/Live2DCubismCore.h plus libLive2DCubismCore.a or \
             libLive2DCubismCore.so under Core/lib/linux/x86_64/ or \
             Core/dll/linux/x86_64/). Download the Cubism SDK for Native from \
             https://www.live2d.com/en/sdk/download/native/ , unpack it, and \
             set AIRI_CUBISM_NATIVE_DIR to its root or run \
             scripts/setup-cubism-native.sh <path-to-CubismSdkForNative-*.zip> \
             to populate .cache/cubism-native."
        );
    }
    let target_family = env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    if cfg!(unix)
        || target_family
            .split(',')
            .any(|family| family.trim() == "unix")
    {
        // live2d_backend.cpp dlopens the Core at runtime when it was not
        // linked at build time.
        println!("cargo:rustc-link-lib=dl");
    }

    // Native backends, compiled into their own archive so the linker pulls the
    // Rust-side entry points they reference (cc archives are scanned once, in
    // order, so a backend that references the rlib must sit *after* it).
    let mut backends = cc::Build::new();
    backends
        .cpp(true)
        .std("c++17")
        .include(&include_dir)
        .include(manifest_dir.join("cpp"))
        .define(
            if is_4_2 {
                "AIRI_SPINE_42"
            } else {
                "AIRI_SPINE_PRE_42"
            },
            None,
        )
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-unused-variable")
        .flag_if_supported("-w");
    if let Some((core_include, lib_dir, is_static)) = &cubism_sdk {
        backends.define("AIRI_HAS_CUBISM_SDK", "1");
        backends.include(core_include);
        println!("cargo:rustc-link-search=native={}", lib_dir.display());
        println!(
            "cargo:rustc-link-lib={}Live2DCubismCore",
            if *is_static { "static=" } else { "dylib=" }
        );
    }
    backends.file(manifest_dir.join("cpp/spine_shell.cpp"));
    backends.file(manifest_dir.join("cpp/render_contract.cpp"));
    backends.file(manifest_dir.join("cpp/vrm_backend.cpp"));
    backends.file(manifest_dir.join("cpp/mmd_backend.cpp"));
    backends.file(manifest_dir.join("cpp/live2d_backend.cpp"));
    backends.compile("airi_render_backends");

    build.compile("airi_spine_cpp");

    println!("cargo:rerun-if-env-changed=AIRI_SPINE_RUNTIME");
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/spine_shell.cpp").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/spine_shell.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/render_contract.cpp").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/render_contract.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir
            .join("cpp/render_contract_internal.h")
            .display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/vrm_backend.cpp").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/vrm_backend.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/mmd_backend.cpp").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/mmd_backend.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/live2d_backend.cpp").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("cpp/live2d_backend.h").display()
    );
    emit_rerun_if_changed(&src_dir);
    emit_rerun_if_changed(&include_dir);
}

fn walk_cpp(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read spine-cpp src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "cpp") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn emit_rerun_if_changed(root: &Path) {
    for entry in std::fs::read_dir(root).expect("read spine-cpp dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            emit_rerun_if_changed(&path);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

/// Locate a user-supplied Cubism SDK for Native under AIRI_CUBISM_NATIVE_DIR.
///
/// When `AIRI_CUBISM_NATIVE_DIR` is unset (and `AIRI_CUBISM_DISABLE_CACHE` is
/// not set), the git-ignored local dev cache `<workspace_root>/.cache/cubism-native`
/// is also checked. No `rerun-if-changed` is emitted for that cache path: it
/// may not exist, and Cargo would rebuild on every run when it is absent.
///
/// Returns `(core_include_dir, lib_dir, is_static)` when the Core header and a
/// `libLive2DCubismCore.a`/`.so` are both present; `None` otherwise. Nothing
/// is downloaded or vendored — the SDK is fetched by the user after accepting
/// the Live2D terms (see docs/live2d-integration-notes.md).
fn find_cubism_sdk() -> Option<(PathBuf, PathBuf, bool)> {
    let sdk = match env::var_os("AIRI_CUBISM_NATIVE_DIR") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ if env::var_os("AIRI_CUBISM_DISABLE_CACHE").is_none() => {
            let manifest_dir = env::var("CARGO_MANIFEST_DIR").ok()?;
            let workspace_root = Path::new(&manifest_dir).parent().and_then(|p| p.parent())?;
            workspace_root.join(".cache").join("cubism-native")
        }
        _ => return None,
    };
    let core_include = sdk.join("Core").join("include");
    if !core_include.join("Live2DCubismCore.h").is_file() {
        return None;
    }
    let candidates: [(&str, &str, bool); 4] = [
        ("Core/lib/linux/x86_64", "libLive2DCubismCore.a", true),
        ("Core/lib/linux/x86_64", "libLive2DCubismCore.so", false),
        ("Core/dll/linux/x86_64", "libLive2DCubismCore.a", true),
        ("Core/dll/linux/x86_64", "libLive2DCubismCore.so", false),
    ];
    for (relative_dir, lib_name, is_static) in candidates {
        let lib_dir = sdk.join(relative_dir);
        if lib_dir.join(lib_name).is_file() {
            return Some((core_include, lib_dir, is_static));
        }
    }
    None
}
