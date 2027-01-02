# Open Avatar Stage — VRM + Inochi2D

Status: **current architecture**. The default build renders VRM and Inochi2D
puppets plus layered Tachie portraits. Live2D/Cubism, Spine and MMD are not part
of the tree and are not a build gate.

## Active avatar formats

| Format | Kind | Runtime |
| --- | --- | --- |
| **VRM** (glTF 2.0, 3D) | `BackendKind::Vrm = 0` | `crates/anima-render/src/vrm*_native/` + `cpp/vrm_backend.cpp` |
| **Inochi2D** (`.inp`/`.inx` mesh-deformed puppets) | `BackendKind::Inochi2D = 4` | pure-Rust `inox2d` parser + CPU rasterizer in `crates/anima-render/src/inochi2d_native/` |
| **Tachie** (layered PNG portraits) | stage portrait path | `apps/anima/src/stage/` and the render worker |

VRM keeps its existing renderer: loading, `set_visemes`/lip-sync, emotion,
ambient phase and texture lifecycle are unchanged.

### Inochi2D

- Parser: upstream `inox2d` pinned to the exact git revision
  `d4dd9dd7f16b775042cbda44370570abf9a8cf81` (crate 0.3.0, BSD-2-Clause). The
  dependency is used strictly as a pure-Rust parser and deformer; there is no
  `inox2d-opengl` dependency and no custom fork.
- Rendering: a pure-Rust CPU rasterizer behind `RendererBackend`, feeding the
  stage worker's zero-copy RGBA mailbox. A native wgpu Inochi2D renderer is a
  self-contained later pass and is deferred behind the same trait.
- Unsupported puppets fail loudly with user-safe errors: BC7 textures, mesh
  groups, dodge masks, nested composites, unsupported blend modes, animations,
  and puppets without mouth parameters for lip-sync.

## Removed backends

Live2D/Cubism, Spine and MMD/PMX/VMD are purged from the active Rust and Rune
codebase, from `Cargo.toml` manifests, and from the build scripts:

- `crates/anima-mmd` is deleted; no `.pmx` mesh, rig or toon-shader path remains.
- No Cubism SDK, no `AIRI_CUBISM_*` environment variable, no dynamic-load path;
  `scripts/setup-cubism-native.sh` is gone.
- No Spine C++ vendor tree (`third-party/spine-runtimes`) and no Spine C ABI
  shell. The user purged it deliberately; do not restore it.
- No D runtime or GC, no `spine-sfml`/`spine-cpp` translation units, no
  `spine_native`/`live2d_native`/`mmd_native` modules.

This removes the Spine Runtimes License and Live2D EULA obligations from the
build. Consequently the root `THIRD_PARTY_NOTICES.md` and `LICENSES/` stay
deleted: do not recreate them, and do not resurrect entries from git history.

## Frozen contract and wire indices

`BackendKind` is the frozen wire contract:

| Kind | Wire index |
| --- | --- |
| `Vrm` | 0 |
| reserved | 1–3 |
| `Inochi2D` | 4 |

Indices 1–3 are reserved forever and are never reused for a new backend or
renumbered. Legacy saved configurations that name `live2d`, `spine` or `mmd`
decode through an ignored path and resolve into the VRM fallback rather than
misrouting into Inochi2D. Deserialization never panics on a legacy format name.

`CatalogFormat { Vrm, Inochi2d }` serializes as `vrm` and `inochi2d`. On read,
the retired names `live2d-zip`, `live2d-directory`, `spine-zip`, `pmx-zip`,
`pmx-directory` and `pmd` canonicalize to `Vrm` and stay readable in a saved
catalog row. The canonical name is written back only on an explicit save: a
passive read never rewrites the stored catalog.

## Settings and persisted profiles

- `settings/stage-model` keeps `modelId` plus the `catalog` of
  `CatalogDescriptor { id, name, format, source, file, url }` entries; `format`
  is now `vrm` or `inochi2d`.
- The removed sections `settings/live2d`, `settings/spine` and `settings/mmd`
  deserialize harmlessly as ignored unknown keys. Reading a profile never
  rewrites it; a row is only dropped when the user makes an explicit save.
- `settings/general`, `settings/captions` and `settings/stage-window` keep their
  existing shapes. No new section replaces the removed ones.

## Attribution

Inochi2D uses upstream BSD-2-Clause text, which is carried in the Rune about
notices as the literal `INOCHI2D_NOTICE` in `apps/anima/src/settings.rs`. The
notice text retains the upstream copyright line
`Copyright (c) 2020-2026, Inochi2D Project / Kitsunebi Games` and the original
inox2d attribution `Copyright (c) 2022 Speykious <speykious@gmail.com> and
Inochi2D Project`.

The root `THIRD_PARTY_NOTICES.md` and `LICENSES/` are not recreated for this; the
in-app notice is the single attribution record.

## Native C ABI

The frozen VRM C ABI stays:

- `crates/anima-render/cpp/render_contract.cpp` and `cpp/vrm_backend.cpp` are
  compiled by `build.rs` through `cc` into the `airi_render_backends` archive.
- The symbol surface is retained for the legacy Flutter plugin
  (`packages/flutter_anima_render`), which is re-scoped to VRM-only on this
  frozen C ABI: one VRM channel, with wire indices 1–3 reserved and never
  reused, and no Spine, MMD or Live2D channel. Rust's
  `VrmNativeRenderer.backend` targets the same ABI. No VRM rendering logic
  lives only in C++; the Rust side remains the authority for formats, loading
  and control.

`airi_render_is_available` reports VRM only. Inochi2D and Tachie are Rust
paths and do not depend on the C ABI.

## Converting legacy assets

Live2D, Spine and MMD assets are not loadable. Convert with the respective
upstream tooling and re-import the result:

- **Blender VRM Add-on** — converts mesh/rigged assets into `.vrm` (glTF 2.0).
- **Inochi Creator** — authoring tool for `.inp` Inochi2D puppets.

There is no in-app converter, no automatic download and no silent fallback: an
unsupported file reports an error naming the format.

## Verification

- `rustfmt --edition 2024 --config skip_children=true --check` on owned Rust
  files (the app crate uses `edition = "2024"`; the `--skip-children` CLI flag is
  unrecognized).
- A clean build must not mention `third-party/spine-runtimes`, `Cubism`, or
  `Cargo.toml` entries for `anima-mmd`, `live2d` or `spine` features.
- Confirm no root `THIRD_PARTY_NOTICES.md` or `LICENSES/` is recreated.
- VRM regressions: `cargo test -p anima-render --test vrm_desktop_integration`,
  `--test vrm_generic_contract_test`, `--test render_contract`.
- Inochi2D regressions: `cargo test -p anima-render --lib inochi2d_native`.
