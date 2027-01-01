# Pure-VRM default build design

Status: PROPOSAL / plan only. Implementation is halted at coordinator request.

Goal: the default build of `anima-render` (and the app built on it) must compile and
pass with **only the VRM backend active**, and with **zero third-party C++ runtime or
SDK required at build time**:

- no vendored `third-party/spine-runtimes/**/spine-cpp` (user purged it on purpose; do
  not restore it, do not recreate notices or LICENCES),
- no Live2D Cubism SDK, EULA click-through, download cache, or `AIRI_CUBISM_*` env var,
- no `.pmx` MMD model backend.

Spine, Live2D and Mmd must stay visible in the frozen contract as explicit
unavailable states. No silent fallback to VRM, no fabricated frames. `.vmd` motion
loading and retargeting onto VRM is recorded here as an optional later bonus and is
explicitly out of scope for this slice.

The existing native VRM backend (`cpp/vrm_backend.cpp` + `src/vrm*_native`) stays the
primary backend. No oxivrm/wgpu rewrite is part of this work.

---

## 1. Include graph (current tree)

### 1.1 C++ translation units in `crates/anima-render/cpp/`

| File | Project headers | Third-party / SDK headers | Spine/Cubism types used |
| --- | --- | --- | --- |
| `vrm_backend.cpp` | `vrm_backend.h` (`:9`), `render_contract.h` (`:11`), `render_contract_internal.h` (`:12`) | none (std only, `:14-19`) | none |
| `vrm_backend.h` | `render_contract.h` (`:20`) | none | none |
| `mmd_backend.cpp` | `mmd_backend.h` (`:17`), `render_contract.h` (`:19`), `render_contract_internal.h` (`:20`) | none (std only, `:22-26`) | none |
| `mmd_backend.h` | `render_contract.h` (`:20`) | none | none |
| `live2d_backend.cpp` | `live2d_backend.h` (`:28`), `live2d_cubism_abi.h` (`:30`), `render_contract.h` (`:31`), `render_contract_internal.h` (`:32`) | `<Live2DCubismCore.h>` via the ABI header, `dlfn.h`/`libgen.h`/`limits.h`/`unistd.h` (`:43-46`) | Cubism Core C API (`csm*`) through `airi_live2d_cubism::CubismCoreApi`, `Model`, `Vector2` (`:47-49`) |
| `live2d_backend.h` | `render_contract.h` (`:18`) | none | none (declares `AIRI_LIVE2D_NO_CORE` at `:29` and the Rust FFI bridge structs at `:55-100`) |
| `live2d_cubism_abi.h` | none | `<Live2DCubismCore.h>` (`:41`) under `AIRI_HAS_CUBISM_SDK`; POSIX dynamic loader headers (`:43-46`) for the dlopen path (`AIRI_CUBISM_RUNTIME_LINUX`) | mirrors `csmVector2` etc. |
| `spine_shell.cpp` (pre-edit) | `spine_shell.h` (`:4`), `render_contract_internal.h` (`:5`) | `<spine/Animation.h>` ... `<spine/VertexAttachment.h>` (`:7-24`), guarded `<spine/Physics.h>` (`:27-29`) under `AIRI_SPINE_42` | `spine::Atlas`, `SkeletonData`, `Skeleton`, `AnimationState`, `AnimationStateData`, `RegionAttachment`, `MeshAttachment`, `Slot`, `AtlasRegion`, `String`, `Vector<float>`, `RTTI`, `Physics_Update` (`:45-139`, `:463-963`) |
| `spine_shell.h` | none | `<stddef.h>`, `<stdint.h>` (`:15-16`) | none; pure C ABI over an opaque `airi_spine_session` |
| `render_contract.cpp` | `render_contract.h` (`:11`), `render_contract_internal.h` (`:12`), `vrm_backend.h` (`:13`), `mmd_backend.h` (`:14`), `live2d_backend.h` (`:15`), `spine_shell.h` (`:20`) | none | uses `airi_spine_session` as an opaque pointer and calls `airi_spine_*` C ABI (`:51-53`, `:97-104`, `:162-164`, `:275`, `:339-392`, `:487`, `:595-611`, `:650`, `:739-741`, `:799`, `:847-858`, `:931`); declares the Rust CPU-raster C ABI (`:25-37`) |
| `render_contract.h` | none | `<stddef.h>`, `<stdint.h>` (`:23-24`) | none |
| `render_contract_internal.h` | `render_contract.h` (`:11`) | std (`:13-17`) | forward-declares `struct airi_spine_session` (`:19`), `SpineFrame` + `collectSpineFrame` (`:28`), and spine-only slots in `ModelEntry` (`:37`, `:42-45`) |

Findings:

- **VRM is independent of Spine and Cubism.** It only needs the frozen contract headers
  and Rust FFI symbols (`anima_vrm_*`).
- **MMD/PMX is also independent of Spine.** `mmd_backend.{h,cpp}` has no `spine`
  include and no `spine` symbol (grep returned zero matches in both files), and
  `src/mmd_native/**` contains no `spine` reference. So MMD is a separate gate, not a
  spine dependency.
- **Only `spine_shell.cpp` includes `<spine/*.h>`**; the rest of the C++ code reaches
  it through the pure C ABI in `spine_shell.h`. `render_contract.cpp` merely links
  against `airi_spine_*`.
- **Only `live2d_backend.cpp` / `live2d_cubism_abi.h` reach Cubism**; the rest of the
  code reaches it through `live2d_backend.h`'s C ABI (`airi_live2d_*`), and
  `render_contract.cpp` links those symbols unconditionally today (`:41-50`,
  `:279`, `:320-323`, `:421-424`, `:475-478`, `:511-514`, `:543-546`, `:576-579`,
  `:617-627`, `:641-644`, `:723-726`, `:766`, `:897-900`, `:918-921`, `:945-948`,
  `:964-967`, `:986-989`).
- **`render_contract.cpp` also declares and calls Rust Spine raster symbols**
  (`anima_spine_raster_*`, `:33-37`, `:88-92`, `:272-274`, `:362-364`) which live in
  `src/spine_native/raster.rs`; they are pure Rust and do not need spine-cpp, but they
  are only meaningful when a Spine session exists.

### 1.2 `crates/anima-render/build.rs`

- `:43-49` computes `vendor_root = ../../third-party/spine-runtimes`,
  `AIRI_SPINE_RUNTIME` (default `4.2`), `include/`, `src/`.
- Pre-edit `:51-56` **panics** via `assert!` when `include/` or `src/` is missing.
- Pre-edit `build` (`cc::Build`, `:63-86`) compiles every `.cpp` under
  `spine-cpp/src` and runs `build.compile("airi_spine_cpp")` (`:172`) unconditionally.
- `:88-113` Cubism detection: `find_cubism_sdk` (`:255-268`), `find_cubism_sdk_at`
  (`:270-297`) checks `AIRI_CUBISM_NATIVE_DIR` / `.cache/cubism-native`,
  `CARGO_FEATURE_LIVE2D` presence **panics** at `:98-109` when no SDK is found.
- `:118-179` `backends` archive unconditionally includes `cpp/spine_shell.cpp`,
  `cpp/render_contract.cpp`, `cpp/vrm_backend.cpp`, `cpp/mmd_backend.cpp`,
  `cpp/live2d_backend.cpp` (`:174-178`) and adds `.include(&include_dir)` (`:130`),
  so every backend translation unit gets the spine-cpp include dir.
- `:147-152` defines `AIRI_CUBISM_LINUX_X86_64` and on SDK detection
  `AIRI_HAS_CUBISM_SDK`.
- `Cargo.toml:31` declares `live2d = []`; `apps/anima/Cargo.toml:22` maps
  `live2d = ["anima-render/live2d"]`.

### 1.3 Rust modules (`crates/anima-render/src/`)

- `lib.rs:10` `pub mod live2d_native;`, `:14` `pub mod spine_native;`, `:16`
  `pub mod spine;`, `:15` `pub mod mmd_native;`. `lib.rs:205` also re-exports
  `pub use mmd_native::*;`.
- `src/spine/mod.rs:5-7` documents the C ABI shim over `cpp/spine_shell.{h,cpp}`;
  `src/spine/session.rs:16` `airi_spine_session`, `:64-104` `anima_spine_load_zip`
  (unconditional `#[no_mangle]`; declares `airi_spine_load` and
  `airi_spine_last_error` externs at `:20-33`).
- `src/spine_native/mod.rs:34-36` `SpineNativeError::MissingRuntime`, `:126-134`
  maps "no native backend"/"Cubism Core not present" to `MissingRuntime`, `:157-158`
  `is_available` delegates to the contract, `:465` test asserts availability.
- `src/spine_native/raster.rs` is pure-Rust CPU rasterization; it does not include
  spine-cpp.
- `src/live2d_native/**` (`mod.rs`, `model3.rs`, `motion.rs`, `raster.rs`) is the
  Rust-side Live2D engine. It links to the C++ via the `anima_live2d_bundle_*` C ABI
  (declared `cpp/live2d_backend.h:55-100`); `model3.rs:153` / `:200` loaders parse
  `.moc3`/`.model3.json`.
- `src/mmd_native/**` (`mod.rs` 3506 lines, `raster.rs` 503 lines, three test files):
  pure Rust plus `anima-mmd` crate dependency; no spine/Cubism headers.
- `src/vrm/**`, `src/vrm_native/**`: pure Rust. No third-party C++.
- `src/contract/ffi.rs:111` declares `airi_render_is_available`,
  `ffi.rs:912` `pub const LIVE2D: i32 = 3`, `ffi.rs:1055` maps kinds.
- `src/contract/backend.rs:33` `Live2d = 3`, `:44` wire decode, `:111` default
  `is_available` returns `true`.

---

## 2. Target architecture (agreed)

1. **Default build = VRM only.** `crates/anima-render` compiles `cpp/vrm_backend.cpp`
   + `cpp/render_contract.cpp` (+ their Rust half). Spine, Live2D and MMD C++ units are
   not compiled in the default build and no third-party include dir is added.
2. **Explicit unavailable states** for the other three kinds, surfaced through the
   frozen contract:
   - `airi_render_is_available` returns `0` for `AIRI_RENDER_KIND_SPINE`,
     `AIRI_RENDER_KIND_LIVE2D`, `AIRI_RENDER_KIND_MMD` when their opt-in backends are
     not compiled.
   - Load fails loudly with an honest message (`"<kind> backend is not compiled into
     this build"` / existing `AIRI_LIVE2D_NO_CORE` semantics only where the backend is
     compiled). No fabricated frame or texture id.
3. **No third-party SDK at build time.** `third-party/spine-runtimes` is never
   required and never recreated. Live2D Cubism is dropped from the default; if an
   opt-in `live2d` feature is retained it keeps its explicit, non-default SDK
   requirement (`build.rs` panic only when that feature is requested and the SDK is
   missing). Recommended: remove the `live2d` feature entirely from the crate and the
   app to avoid shipping an EULA-gated path; see §3.6.
4. **Opt-in Spine/MMD** (optional, default OFF): `spine` feature requires
   `third-party/spine-runtimes/<line>/spine-cpp` to be present (a user can supply it
   locally); `mmd` feature compiles `mmd_backend.cpp`. Both are off by default and
   neither is required for the app build. If a clean default is the only goal, the
   simplest honest cut is to drop the C++ units from compilation unless the feature is
   enabled and to stub the C ABI responses to the unavailable state.
5. **`.vmd` motion loading/retargeting onto VRM**: later bonus, out of scope now. No
   `.vmd` code or tests in this slice.
6. **No restoration** of deleted root notices/LICENCES. `apps/anima/src/settings.rs`
   already decoupled (`apps/anima/src/settings.rs:2118` hint text); `scripts/setup-cubism-native.sh`
   and `docs/live2d-integration-notes.md` remain dead documentation until follow-up.
7. **VRM behavior unchanged**: VRM loading, `set_visemes`/lip-sync, emotion, ambient
   phase, texture lifecycle, page output.

### 2.1 cfg / feature design (mirroring `airi_has_cubism_sdk`)

Follow the existing pattern in `build.rs:96-152`: `rustc-check-cfg`, then conditional
`rustc-cfg`, plus a C++ `#define` of the same information.

| Knob | Cargo feature | build.rs cfg | C++ define | Default |
| --- | --- | --- | --- | --- |
| Spine C++ compiled | `spine` | `airi_spine_cpp` | `AIRI_SPINE_CPP_AVAILABLE` | OFF |
| MMD C++ compiled | `mmd` | `airi_mmd_backend` | `AIRI_MMD_BACKEND` | OFF |
| Live2D C++ compiled | `live2d` (or removed) | `airi_has_cubism_sdk` (existing) | `AIRI_HAS_CUBISM_SDK` / `AIRI_LIVE2D_BACKEND` | OFF |

`build.rs` logic:

- remove the `assert!` at current `:51` (replace with the boolean
  `spine_cpp_available` I already introduced, gated additionally behind the `spine`
  feature),
- only call `backends.file("cpp/spine_shell.cpp")` when `spine` is enabled and the
  vendored tree exists; otherwise compile a small `spine_unavailable.cpp` (or compile
  the `#if !AIRI_SPINE_CPP_AVAILABLE` branch already added inside `spine_shell.cpp`)
  that returns the unavailable state,
- only call `backends.file("cpp/mmd_backend.cpp")` when `mmd` is enabled; otherwise
  omit it and let the contract report Mmd unavailable,
- only call `backends.file("cpp/live2d_backend.cpp")` when the Cubism SDK is present
  or the feature is enabled (with its existing panic preserved only in that case),
- drop `.include(&include_dir)` from the default backends build (spine include dir is
  not needed for VRM/MMD),
- keep `println!("cargo:rustc-check-cfg=cfg(...)")` for each new cfg.

`render_contract.cpp` dispatch: guard each `airi_live2d_*` / `airi_mmd_*` call with
`#if AIRI_LIVE2D_BACKEND` / `#if AIRI_MMD_BACKEND`; otherwise return the explicit
unavailable error and `airi_render_is_available` returns 0. Spine path already goes
through `airi_spine_*`; with the shell's unavailable branch those become no-ops/fail
loudly.

---

## 3. File-by-file change plan

Ordered so the tree stays compilable at each step.

### 3.1 `crates/anima-render/build.rs`

- Lines 43-58: replace the spine assert with `spine_cpp_available = feature && dirs`
  (started; see §5).
- Lines 63-87 (the `build` cc::Build): wrap in the feature condition (started).
- Lines 98-109: keep the Cubism panic only when the `live2d` feature is on; the default
  build must not reach it.
- Lines 118-179: gate the `.file(...)` calls for `spine_shell.cpp`,
  `mmd_backend.cpp`, `live2d_backend.cpp` behind their cfgs; conditional
  `.include(&include_dir)`.
- Lines 172 and 190-210 (rerun-if-changed): only emit spine paths when present.

### 3.2 `crates/anima-render/cpp/spine_shell.cpp`

- Already added `#if !AIRI_SPINE_CPP_AVAILABLE` unavailable implementation (see §5).
  Alternative if the coordinator prefers: delete the C++ unit entirely and put the
  stub in a new `spine_unavailable.cpp`, keeping `spine_shell.cpp` untouched. Decide
  one; do not keep both.

### 3.3 `crates/anima-render/cpp/render_contract.cpp` / `.h` / `_internal.h`

- Guard the `#include "live2d_backend.h"` and the `airi_live2d_*` forward decls /
  call sites with the Live2D cfg; return unavailable otherwise. Same for `mmd_backend.h`
  and `airi_mmd_*` if MMD is dropped from the default (the current `:46-47`, `:596`
  etc. calls must compile out).
- `render_contract.cpp:6` comment claims "the first concrete renderer is the
  spine-cpp backend" which is stale once Spine is opt-in; update it.
- `render_contract_internal.h` spine-only `SpineFrame` can remain (used by the shell
  and contract) but is never populated when Spine is off.

### 3.4 `crates/anima-render/cpp/live2d_backend.{h,cpp}`, `live2d_cubism_abi.h`

- Not compiled by default. If the `live2d` feature is removed outright, delete these
  three files and `src/live2d_native/**` plus the six Live2D test files in
  `crates/anima-render/tests/` (see §3.7). Leaving them on disk is harmless as long
  as `build.rs` does not add them; the cleaner option is deletion in a follow-up
  wave once the coordinator approves deleting the Cubism path and its ledger rows.

### 3.5 `crates/anima-render/src/**`

- `lib.rs`: keep `pub mod spine_native`, `spine`, `mmd_native` (they already report
  unavailable through the contract); if Live2D is fully dropped, remove
  `pub mod live2d_native` and the `live2d`-only tests.
- `spine_native/mod.rs:126-134`: the "no native backend"/"Cubism Core not present"
  mapping stays correct; the unavailable shell's `airi_spine_load` error will be
  `SpineNativeError::Load` unless we add its message to the `MissingRuntime` match.
  Recommended: include `"spine runtime is not available"` in that match.
- `spine/session.rs:64` `anima_spine_load_zip` stays; with the shell unavailable
  branch it fails and returns the diagnostic, which the existing tests already treat
  as failure paths (`tests/nem_093_spine_session.rs`, `tests/int_079_spine_session_raster.rs`).
  The one test that calls `airi_spine_create()` directly
  (`tests/int_079_spine_session_raster.rs:150`) still links against the unavailable
  shell's `airi_spine_create` (non-null), so it stays valid; the render assertions
  in `tests/int_079_spine_session_raster.rs` that require real geometry need an
  `#[cfg(airi_spine_cpp)]` gate.
- `contract/ffi.rs:479-481` `is_available` already calls the C ABI; no change.
- `src/mmd_native/**`: no spine/Cubism dependency; if MMD is removed from the default
  build, keep the module for now (pure Rust, compiles) or gate with `#[cfg(feature = "mmd")]`.

### 3.6 `crates/anima-render/Cargo.toml` and `apps/anima/Cargo.toml`

- Add `spine = []`, `mmd = []` features (default off); decide whether to delete
  `live2d = []` (`crates/anima-render/Cargo.toml:31`) and
  `live2d = ["anima-render/live2d"]` (`apps/anima/Cargo.toml:22`).
  Recommendation: delete both to remove the EULA-gated path from the default product;
  the `#[cfg]` gate then has no way back except an explicit reintroduction.

### 3.7 Tests pinned to the removed runtimes (inside `/crates/anima-render/tests/` only)

These tests currently require a compiled Spine shell / Cubism Core and must be either
gated `#[cfg(airi_spine_cpp)]` / `#[cfg(airi_has_cubism_sdk)]` or rewritten to assert
the unavailable state:

- Spine shell/contract: `tests/tdd_cpp_w171_spine_shell_h.rs`,
  `tests/tdd_cpp_w172_spine_shell_cpp.rs`, `tests/spine_native_test.rs` (asserts
  `backend.is_available()` at `:638`, `:725`), `tests/nem_155_live2d_spine_native.rs:121`
  (`renderer.is_available()`), `tests/plugin-legacy.rs` (all Spine bundle loads),
  `tests/render_contract.rs` (Spine load tests `:287-469`),
  `tests/int_029_cpp_contract_lifecycle.rs:608-1516`,
  `tests/tdd_cpp_w164_render_contract_h.rs:544-560` (asserts
  `airi_render_is_available(kind::SPINE) == 1`), `tests/tdd_cpp_w165_*`,
  `tests/tdd_cpp_w166_*`, `tests/tdd_cpp_w167_*` (`KIND_SPINE`),
  `tests/tdd_cpp_w168_*`, `tests/tdd_cpp_w169_mmd_backend_h.rs` and
  `tests/tdd_cpp_w170_mmd_backend_cpp.rs` for MMD availability.
- Live2D: `tests/live2d_native_test.rs`, `tests/tdd_cpp_w173_live2d_backend_h.rs`,
  `tests/tdd_cpp_w174_live2d_backend_cpp.rs`, `tests/tdd_cpp_w175_live2d_cubism_abi_h.rs`,
  `tests/int_121_live2d_model3_motion_pipeline.rs`, `tests/nem_178_live2d_model3.rs`,
  `tests/nem_179_live2d_motion.rs`, `tests/nem_180_live2d_raster.rs`,
  `tests/nem_184_contract_ffi.rs:204-211`, `tests/int_029_cpp_contract_lifecycle.rs`
  Live2D sections.
- VRM tests unaffected: `tests/int_077_*`, `int_078_*`, `nem_083-089`, `nem_153`,
  `nem_182`, `vrm_desktop_integration.rs`, `vrm_generic_contract_test.rs`,
  `tests/render_contract.rs:471-560` VRM path, etc.

Policy: do **not** weaken `plugin-legacy.rs` behavioral assertions; instead gate the
Spine-dependent tests on the availability cfg and add one test per kind asserting
`is_available() == false` plus a loud load error, which is the new truthful contract.
The new tests must catch a consumer-visible bug (kind reported available while load
fails), not a tautology.

### 3.8 `apps/anima` consumer impact (coordinator follow-up; do not edit here)

- `apps/anima/src/stage/mod.rs:53-72` maps `ModelKind::Live2d` to
  `BackendKind::Live2d`; `:540-542` builds `Live2dSettings` render options;
  `:884`/`:997` classify `Live2dZip`/`Live2dDirectory`. With Live2D unavailable the
  stage will get an unavailable error from `worker.rs`; the app should present it
  through the existing `UNAVAILABLE` path. `ModelKind::Mmd` at `:537-538` same.
- `apps/anima/src/stage/worker.rs:23` `const CUBISM_REQUIRED` and `:815-819` returns
  it when `backend.is_available()` is false for Live2d. With Live2D dropped this
  becomes unreachable; keep the string until the app slice removes Live2D (or map to
  `UNAVAILABLE`).
- `apps/anima/src/settings.rs:1985-1989` About policy row reads
  `docs/design-live2d-legal-gate.md`; `:2118` hint mentions Cubism Core not bundled.
  These stay accurate (no notices shipped) but the policy text should later say
  Live2D is not shipped at all.
- `apps/anima/Cargo.toml:22` `live2d` feature maps to the crate feature; remove if
  the crate drops the feature (coordinator owns this file).
- `scripts/setup-cubism-native.sh` becomes dead; `scripts/anima_notices.py` (if it
  enumerates spine/Live2D notices) needs a follow-up to drop those entries. Not
  touched here.
- Ledger rows referencing Live2D/Spine tests in `docs/feature-parity-checklist.md`
  (`:166`, `:179`, `:193`, `:198`, `:207`, `:221`, `:223`, `:587`, `:630`) go stale
  and must be re-triaged in a later wave.

---

## 4. Risks, licensing, verification

Risks:

- **Frozen ABI:** `airi_render_*` C ABI and `BackendKind` wire indices must not be
  renumbered. Unavailable backends keep their wire value and return 0 / error.
- **Link-time drift:** `render_contract.cpp` references `anima_spine_raster_*` and
  `airi_live2d_*` symbols. Compiling them out requires gating every call site in the
  same change; missing one produces undefined symbols, not a runtime fallback.
- **Tests:** the C++-FFI integration tests link the backend archive directly; gating
  files by cfg without gating the corresponding test files fails the build.
- **Skin/asset UX:** users selecting Spine/Live2D/MMD in the app get an explicit
  "not available in this build" error; this is intended, but the app's `UNAVAILABLE`
  copy should name the unsupported format in a follow-up.

Licensing:

- Removing vendored spine-cpp removes the Spine Runtimes License obligations; do not
  restore notices.
- Removing the Cubism path removes the Live2D EULA/notice requirement; the About
  policy doc `docs/design-live2d-legal-gate.md` remains as historical text and should
  be updated in an app/docs slice to state that Live2D is not shipped at all.
- VRM uses no third-party C++ runtime; `.vmd` (when added later) is a public
  specification with no EULA gate.

Scoped verification (run by coordinator only, not by this worker):

1. Default build of the crate, no vendor tree:
   `cargo check -p anima-render` and
   `cargo test -p anima-render --lib && cargo test -p anima-render --tests`
   from a clean checkout with `third-party/spine-runtimes` absent and no
   `AIRI_CUBISM_*` env.
2. Confirm the panic is gone: `cargo build -p anima-render` must not mention
   `third-party/spine-runtimes` or `Cubism`.
3. Unavailable contract smoke (already covered by tests):
   `cargo test -p anima-render --test tdd_cpp_w164_render_contract_h is_available_by_kind_and_null`
   (update expectation for SPINE) plus the new per-kind unavailable tests.
4. VRM regression: `cargo test -p anima-render --test vrm_desktop_integration`,
   `--test vrm_generic_contract_test`, `--test int_029_cpp_contract_lifecycle`
   (VRM sections), `--test render_contract`.
5. Whole-workspace check after consumer handling:
   `cargo check -p anima-app`.
6. No `cargo fmt --check`/clippy claim until the coordinator runs them.

---

## 5. Partial edits already applied in this session (inventory)

The user halted implementation mid-way; the following edits are uncommitted and
**untested** (no cargo was run). The coordinator decides keep vs revert.

1. `crates/anima-render/build.rs`
   - Lines 51-58: added
     `let spine_cpp_available = include_dir.is_dir() && src_dir.is_dir();`,
     `cargo:rustc-check-cfg=cfg(airi_spine_cpp)` and conditional
     `cargo:rustc-cfg=airi_spine_cpp`. **Removed the `assert!` panic** on missing
     vendored spine-cpp.
   - Lines 63-87: wrapped the vendored `cc::Build` (`airi_spine_cpp`) in
     `if spine_cpp_available { ... }`, moved `build.compile("airi_spine_cpp")` inside
     the block. The `let mut build` declaration is now inside the `if`.
   - Lines 127-130: added
     `.define("AIRI_SPINE_CPP_AVAILABLE", if spine_cpp_available { "1" } else { "0" })`
     to the backends build.
   - Lines 140-142: added `if spine_cpp_available { backends.include(&include_dir); }`
     (the old unconditional `.include(&include_dir)` on the backends build was
     removed).
   - Note: the Live2D Cubism panic at `:98-109` and the `build.compile` for the
     backends at `:174-179` were **not** touched; the default still reaches the Cubism
     detection code (it only panics when `live2d` feature is on) and still compiles
     `mmd_backend.cpp` / `live2d_backend.cpp`.
2. `crates/anima-render/cpp/spine_shell.cpp`
   - Lines 7-12: added a comment plus `#if !AIRI_SPINE_CPP_AVAILABLE`.
   - Lines 12-158: added a complete unavailable implementation of `airi_spine_session`
     and all `airi_spine_*` / `collectSpineFrame` C ABI functions (null-session guards
     preserved, load fails with `"spine runtime is not available: spine-cpp is not
     vendored in this build"`, all counts zero, no frame).
   - Line 159: `#else` before the original `<spine/*.h>` includes (now starting
     `:161`).
   - Line 964: `#endif // AIRI_SPINE_CPP_AVAILABLE` after the original
     `airi_spine_collect_draws`.
   - No other C++ file was edited. `render_contract.cpp`, `mmd_backend.*`,
     `live2d_backend.*`, `Cargo.toml`, and all Rust sources are untouched.

No other files were created or modified except this document.
