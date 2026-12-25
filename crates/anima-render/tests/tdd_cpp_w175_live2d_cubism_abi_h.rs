// SPDX-License-Identifier: MIT
//! Target SDK selection and the production Cubism loader's failure/lifetime
//! behavior. Native compiler probes are Linux-only, not cross-target evidence.

#[path = "../build.rs"]
mod native_build;

// A statically linked, user-supplied Core cannot be removed with process env.
// These cases exercise the default runtime-loader build, not that opt-in build.
#[cfg(not(airi_has_cubism_sdk))]
mod absent_core {
    use std::ffi::c_void;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    use anima_render::contract::{kind, RenderBackend, TextureRegistry};

    const MARKER: &str = "ANIMA_W175_CUBISM_ABI_CHILD";
    const NO_CORE: &str = "Cubism Core not present";

    struct State {
        registered: AtomicU32,
        released: AtomicU32,
    }

    unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        (*(ctx as *const State))
            .registered
            .fetch_add(1, Ordering::SeqCst)
            + 1
    }

    unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
        (*(ctx as *const State))
            .released
            .fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn w175_load_nonexistent_fails_with_stable_no_core_error() {
        if std::env::var_os(MARKER).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "absent_core::w175_load_nonexistent_fails_with_stable_no_core_error",
                    "--nocapture",
                ])
                .env(MARKER, "1")
                .env("HOME", dir.path())
                .env("XDG_DATA_HOME", dir.path())
                .env("AIRI_CUBISM_CORE_LIB", "")
                .env("AIRI_CUBISM_NATIVE_DIR", "")
                .env("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP", "1")
                .output()
                .expect("spawn isolated loader test");
            assert!(
                output.status.success(),
                "child failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let mut state = Box::new(State {
            registered: AtomicU32::new(0),
            released: AtomicU32::new(0),
        });
        let registry =
            TextureRegistry::new(register, release, std::ptr::from_mut(state.as_mut()).cast());
        let mut backend = RenderBackend::create(kind::LIVE2D, registry);
        assert!(!backend.is_available());
        let path = "/definitely/not/a/model.model3.json";
        let first = backend.load(path).unwrap_err().to_string();
        let repeated = backend.load(path).unwrap_err().to_string();
        assert!(first.contains(NO_CORE), "unexpected diagnostic: {first}");
        assert_eq!(first, repeated, "repeated loads must retain the same cause");
        for (path, options) in [("", None), ("", Some("{}")), ("/missing/model.zip", None)] {
            let error = backend
                .load_with_options(path, options)
                .unwrap_err()
                .to_string();
            assert!(error.contains(NO_CORE), "{path:?}: {error}");
            assert!(!backend.is_available());
        }
        drop(backend);
        assert_eq!(state.registered.load(Ordering::SeqCst), 0);
        assert_eq!(state.released.load(Ordering::SeqCst), 0);
    }

    /// Spawn this same binary in the isolated no-Core environment. Returns
    /// `true` when the caller runs in the spawned child and should therefore
    /// execute the exercise body.
    fn run_in_child(name: &str) -> bool {
        if std::env::var_os(MARKER).is_some() {
            return false;
        }
        let dir = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("absent_core::{name}"), "--nocapture"])
            .env(MARKER, "1")
            .env("HOME", dir.path())
            .env("XDG_DATA_HOME", dir.path())
            .env("AIRI_CUBISM_CORE_LIB", "")
            .env("AIRI_CUBISM_NATIVE_DIR", "")
            .env("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP", "1")
            .output()
            .expect("spawn isolated loader test");
        assert!(
            output.status.success(),
            "child failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    fn make_backend() -> (RenderBackend, Box<State>) {
        let mut state = Box::new(State {
            registered: AtomicU32::new(0),
            released: AtomicU32::new(0),
        });
        let registry =
            TextureRegistry::new(register, release, std::ptr::from_mut(state.as_mut()).cast());
        (RenderBackend::create(kind::LIVE2D, registry), state)
    }

    #[test]
    fn w175_availability_is_false_and_stable_without_core() {
        if run_in_child("w175_availability_is_false_and_stable_without_core") {
            return;
        }
        let (backend, state) = make_backend();
        assert!(!backend.is_available(), "first check must be unavailable");
        assert!(!backend.is_available(), "second check must be unavailable");
        assert!(!backend.is_available(), "third check must be unavailable");
        assert_eq!(
            state.registered.load(Ordering::SeqCst),
            0,
            "availability probe must mint nothing"
        );
        assert_eq!(state.released.load(Ordering::SeqCst), 0);
        drop(backend);
    }

    #[test]
    fn w175_load_empty_and_options_empty_fail_with_no_core_error() {
        if run_in_child("w175_load_empty_and_options_empty_fail_with_no_core_error") {
            return;
        }
        let (mut backend, state) = make_backend();
        let e1 = backend.load("").unwrap_err().to_string();
        let e2 = backend
            .load_with_options("", Some("{}"))
            .unwrap_err()
            .to_string();
        let e3 = backend
            .load("/nonexistent/model.zip")
            .unwrap_err()
            .to_string();
        for (label, error) in [("empty", &e1), ("empty+options", &e2), ("zip", &e3)] {
            assert!(
                error.contains(NO_CORE),
                "{label}: expected no-Core failure, got: {error}"
            );
            assert!(!error.trim().is_empty(), "{label}: error must be non-empty");
            assert!(
                !backend.is_available(),
                "{label}: availability must stay false"
            );
        }
        assert_eq!(state.registered.load(Ordering::SeqCst), 0);
        assert_eq!(state.released.load(Ordering::SeqCst), 0);
        drop(backend);
    }

    #[test]
    fn w175_availability_stays_false_after_failed_loads() {
        if run_in_child("w175_availability_stays_false_after_failed_loads") {
            return;
        }
        let (mut backend, state) = make_backend();
        for path in ["/nonexistent/a.model3.json", "", "/nonexistent/b.zip"] {
            let err = backend.load(path).unwrap_err().to_string();
            assert!(err.contains(NO_CORE), "path {path:?}: got {err}");
            assert!(
                !backend.is_available(),
                "must stay unavailable after load of {path:?}"
            );
            assert_eq!(
                state.registered.load(Ordering::SeqCst),
                0,
                "no failed load may mint a texture"
            );
            assert_eq!(state.released.load(Ordering::SeqCst), 0);
        }
        drop(backend);
    }

    #[test]
    fn w175_two_backends_both_unavailable_and_fail_identically() {
        if run_in_child("w175_two_backends_both_unavailable_and_fail_identically") {
            return;
        }
        let (mut b1, s1) = make_backend();
        let (mut b2, s2) = make_backend();
        let path = "/nonexistent/model.model3.json";
        let e1 = b1.load(path).unwrap_err().to_string();
        let e2 = b2.load(path).unwrap_err().to_string();
        assert!(!b1.is_available() && !b2.is_available());
        assert!(e1.contains(NO_CORE), "got: {e1}");
        assert!(e2.contains(NO_CORE), "got: {e2}");
        assert_eq!(
            e1, e2,
            "independent backends must report the same no-Core error"
        );
        assert_eq!(s1.registered.load(Ordering::SeqCst), 0);
        assert_eq!(s2.registered.load(Ordering::SeqCst), 0);
        assert_eq!(s1.released.load(Ordering::SeqCst), 0);
        assert_eq!(s2.released.load(Ordering::SeqCst), 0);
        drop(b1);
        drop(b2);
    }
}

#[cfg(target_os = "linux")]
mod native_loader {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn compile(dir: &Path, name: &str, source: &str, flags: &[&str]) -> PathBuf {
        let source_path = dir.join(format!("{name}.cpp"));
        let binary = dir.join(name);
        std::fs::write(&source_path, source).unwrap();
        let output = Command::new("c++")
            .args(["-std=c++17", "-Wall", "-Wextra", "-Werror"])
            .arg("-I")
            .arg(dir.join("forbidden"))
            .arg("-I")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("cpp"))
            .arg(&source_path)
            .args(flags)
            .arg("-o")
            .arg(&binary)
            .output()
            .expect("run native C++ compiler");
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        binary
    }

    // Only csmGetVersion is called. The other symbols are lookup sentinels,
    // not a substitute model engine; full ABI/model behavior lives in
    // live2d_native_test with its typed clean-room Core fixture.
    fn core(dir: &Path, name: &str, complete: bool) -> PathBuf {
        let mut source = String::from(
            r#"#include <cstdio>
#include <cstdlib>
extern "C" unsigned int csmGetVersion() { return 0x05000000u; }
__attribute__((destructor)) static void note_unload() {
    const char *path = std::getenv("ANIMA_CUBISM_UNLOAD_LOG");
    if (path == nullptr) return;
    std::FILE *file = std::fopen(path, "ab");
    if (file != nullptr) { std::fputc('x', file); std::fclose(file); }
}
"#,
        );
        if complete {
            for symbol in [
                "csmReviveMocInPlace",
                "csmGetSizeofModel",
                "csmInitializeModelInPlace",
                "csmReadCanvasInfo",
                "csmGetParameterCount",
                "csmGetParameterIds",
                "csmGetParameterMinimumValues",
                "csmGetParameterMaximumValues",
                "csmGetParameterDefaultValues",
                "csmGetParameterValues",
                "csmGetDrawableCount",
                "csmGetDrawableConstantFlags",
                "csmGetDrawableDynamicFlags",
                "csmGetDrawableTextureIndices",
                "csmGetDrawableRenderOrders",
                "csmGetDrawableOpacities",
                "csmGetDrawableMaskCounts",
                "csmGetDrawableMasks",
                "csmGetDrawableVertexCounts",
                "csmGetDrawableVertexPositions",
                "csmGetDrawableVertexUvs",
                "csmGetDrawableIndexCounts",
                "csmGetDrawableVertexIndices",
                "csmResetDrawableDynamicFlags",
                "csmUpdateModel",
            ] {
                source.push_str(&format!("extern \"C\" void {symbol}() {{}}\n"));
            }
        }
        compile(dir, name, &source, &["-fPIC", "-shared"])
    }

    fn run(driver: &Path, core: &Path, log: &Path, args: &[&Path]) {
        let output = Command::new(driver)
            .args(args)
            .env("AIRI_CUBISM_CORE_LIB", core)
            .env("AIRI_CUBISM_NATIVE_DIR", "")
            .env("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP", "1")
            .env("ANIMA_CUBISM_UNLOAD_LOG", log)
            .output()
            .expect("run isolated native loader probe");
        assert!(
            output.status.success(),
            "loader probe exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn unsupported_loader_ignores_a_complete_core_without_linux_headers() {
        let dir = tempfile::tempdir().unwrap();
        let library = core(dir.path(), "complete.so", true);
        let forbidden = dir.path().join("forbidden");
        std::fs::create_dir(&forbidden).unwrap();
        for header in ["dlfcn.h", "libgen.h", "link.h", "unistd.h"] {
            std::fs::write(
                forbidden.join(header),
                "#error Linux loader header used for an unsupported target\n",
            )
            .unwrap();
        }
        let driver = compile(
            dir.path(),
            "unsupported",
            r#"#include "live2d_cubism_abi.h"
int main() {
    airi_live2d_cubism::CubismCoreApi api;
    if (api.resolve() || api.loaded() || api.csmGetVersion != nullptr ||
        api.csmUpdateModel != nullptr) return 1;
    api.unload();
    return api.loaded() ? 2 : 0;
}
"#,
            &["-DAIRI_CUBISM_RUNTIME_LINUX=0"],
        );
        let log = dir.path().join("unloaded");
        run(&driver, &library, &log, &[]);
        assert!(!log.exists(), "an unsupported target must never open Core");
    }

    #[test]
    fn linux_loader_reuses_moves_and_closes_handles_and_rejects_partial_tables() {
        let dir = tempfile::tempdir().unwrap();
        let complete = core(dir.path(), "complete.so", true);
        let partial = core(dir.path(), "partial.so", false);
        let log = dir.path().join("unloaded");
        let driver = compile(
            dir.path(),
            "lifetime",
            r#"#include "live2d_cubism_abi.h"
#include <cstdio>
int bytes(const char *path) {
    std::FILE *file = std::fopen(path, "rb");
    if (file == nullptr) return 0;
    int count = 0;
    while (std::fgetc(file) != EOF) ++count;
    std::fclose(file);
    return count;
}
int main(int argc, char **argv) {
    if (argc != 4) return 1;
    using airi_live2d_cubism::CubismCoreApi;
    CubismCoreApi api;
    if (!api.resolve() || !api.loaded() || api.csmGetVersion() != 0x05000000u) return 2;
    if (!api.resolve()) return 3;
    CubismCoreApi moved(std::move(api));
    CubismCoreApi assigned;
    assigned = std::move(moved);
    if (api.loaded() || moved.loaded() || !assigned.loaded()) return 4;
    assigned.unload();
    if (assigned.loaded() || assigned.csmUpdateModel != nullptr || bytes(argv[3]) != 1) return 5;
    if (::setenv("AIRI_CUBISM_CORE_LIB", argv[2], 1) != 0) return 6;
    if (api.resolve() || api.loaded() || api.csmUpdateModel != nullptr || bytes(argv[3]) != 2) return 7;
    if (::setenv("AIRI_CUBISM_CORE_LIB", argv[1], 1) != 0 || !api.resolve()) return 8;
    if (::setenv("AIRI_CUBISM_CORE_LIB", "", 1) != 0) return 9;
    if (api.resolve() || api.loaded() || bytes(argv[3]) != 3) return 10;
    return 0;
}
"#,
            &["-DAIRI_CUBISM_RUNTIME_LINUX=1", "-ldl"],
        );
        run(&driver, &complete, &log, &[&complete, &partial, &log]);
        assert_eq!(std::fs::read(&log).unwrap(), b"xxx");
    }
}
