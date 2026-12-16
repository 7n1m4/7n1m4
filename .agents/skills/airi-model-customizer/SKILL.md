---
name: airi-model-customizer
description: >-
  Edit/debug per-model capability metadata: expression/motion labels, usable flags, outfit slots, VFX keyword bindings in the Flutter customizer. Saved stage-model catalog data only, not live playback; playback uses airi-character-rendering. Card outfits use airi-modular-outfits-system.
---

# Model Customizer (Flutter + Rust daemon)

## Owns

1. `apps/flutter/lib/features/models/model_customizer_screen.dart` (`ModelCustomizerScreen`): the sole editor. Hosted from `apps/flutter/lib/features/models/display_models_screen.dart` with a catalog `modelId`.
2. The fields it edits inside one catalog row of the daemon-owned `stage-model` settings section: `expressionCapabilities`, `motionCapabilities`, `outfits`, `vfxMappings`.
3. Format gates in `_formatGroup`/`_tabs`: expressions always; motions whenever `motionCapabilities` rows exist (any format, including unknown); outfits tab only for `vrm`; VFX tab only for `vrm`/`mmd`.

Not this skill: rendering/playback (`airi-character-rendering`), card-level outfits (`airi-modular-outfits-system`), model-favorites section (`settings/model-favorites`, edited elsewhere).

## Data flow (saved metadata)

```text
settings.get('stage-model')  ->  StageModelSettings { modelId, catalog }
  crates/anima-core/src/settings.rs: StageModelSettings, KEY settings/stage-model
  crates/anima-channel/src/wire.rs: CatalogDescriptor
    expressionCapabilities / motionCapabilities: Option<Vec<Value>> (verbatim JSON, rows {rawKey, label?, usable?})
    outfits: Option<Vec<Value>> (rows {id,name,tag,icon,meshes[],defaultEnabled})
    vfxMappings: Option<Value> ({keywordKey: [String]})
settings.set('stage-model', wholeSection)  ->  daemon persists unless it fails
```

- `ModelCustomizerScreen._load` reads via `DaemonClient.settingsGet` (`apps/flutter/lib/daemon_client/daemon_client.dart`), deep-copies `catalog`, finds the row by `id == modelId`. Capabilities are **not** derived by scanning the model binary; a row without them renders empty.
- Every edit goes through `_mutate`: snapshot the catalog, apply the change, `settingsSet('stage-model', {...section, 'catalog': catalog})`, revert to the snapshot on `false`/exception, surface `userSafeConnectionError`. One edit = one write; no batching, no debounce.
- Whole-section write invariant: `modelId`, sibling rows, and unknown keys at section/row/capability level must round-trip untouched. Never rebuild the section from known keys.
- Fail closed: `_validCapabilityRows`/`_validOutfits`/`_validVfx` reject wrong JSON types in the target row. On `_shapeError` the screen shows an error and `_mutate` refuses to write. Unrelated rows are not inspected.
- Missing `vfxMappings` (absent/null) is seeded in-memory from `_kDefaultVfxMappings`; it is only persisted when a later edit writes the section.

## Edits

1. **Rename**: `_commitRename` sets `label` (empty text restores `rawKey`). Display falls back to `rawKey` (`_capLabel`) when `label` is empty/absent.
2. **Usable toggle**: `_toggleUsable` flips `usable` (absent defaults to `true`, `_capUsable`). Filters: `_usableOnly` (default on) and `_renamedOnly`.
3. **Outfits** (VRM only): `_addOutfit` requires a name and at least one comma-separated mesh name; hard cap `_kMaxOutfitSlots = 8`; new slot gets id `outfit-<microseconds>`, icon `_kDefaultOutfitIcon`, `defaultEnabled: true`. Mesh names are free text: there is no mesh discovery/introspection channel, so a typo silently saves a useless slot.
4. **VFX bindings**: `_addVfxKeyword` (trimmed, lowercased, de-duplicated), `_removeVfxKeyword`, and `_resetVfx` (restores `_kDefaultVfxMappings[key]`) edit per-keyword lists under `_kVfxKeys`; no validation that keywords match anything at runtime.

## Not live playback (do not confuse)

- Click-to-preview, ACT emotion mapping, `<|ACT:...|>` token insertion, and idle-cycle toggles are **absent** in Flutter (header comment in `model_customizer_screen.dart`); do not re-add them to this screen.
- Active playback is a separate lane: daemon `emotion.tag` events -> `apps/flutter/lib/features/stage/model_expression.dart` (`StageExpressionCue`) -> `apps/flutter/lib/features/stage/model_stage_runtime.dart` (`emotion()` -> `ModelBackend.setEmotion`). It does not read `label`/`usable`/`outfits`/`vfxMappings` from the catalog.
- The daemon only passes catalog data through verbatim: `crates/anima-daemon/src/core.rs` `resolve_display_model`/`list_display_models` and gateway verb `display-model.resolve` in `crates/anima-daemon/src/gateway.rs`. No consumer in `crates/anima-daemon`, `crates/anima-core`, or `apps/flutter/lib/features/stage` interprets the customizer fields. If a rename/toggle "has no effect on stage", that is current behavior, not a wiring bug in this screen.

## Symptoms

1. Empty tabs for a valid model: catalog row lacks `expressionCapabilities`/`motionCapabilities`; nothing scans the binary. Fix the stored row via settings/import, not the screen.
2. "stored mappings are malformed": target row field has wrong JSON type; only repair is correcting the stored section (`settings.set` with valid shape) — the screen will not overwrite it.
3. Save reverts with error: `settingsSet` returned `false` or threw; snapshot restore is intentional. Check daemon connection, not the edit logic.
4. Wrong model edited: `modelId` passed from `display_models_screen.dart` does not match any catalog `id`; `_rowIndex` stays `-1` and edits no-op. Match on stable catalog id, never on `StageModelSettings.modelId` (the selected-model field) unless that is the row id.

## Verify

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchor: `apps/flutter/test/tdd/w240_model_customizer_screen_tdd_test.dart`.

1. From `apps/flutter`: `flutter test test/model_customizer_screen_test.dart` — round-trip fixture asserts unknown keys survive, per-edit whole-section writes, and malformed rows write nothing.
2. Daemon pass-through (repo root): `cargo test -p anima-daemon display_model_resolve_golden_execution_replays_through_real_handler` — `crates/anima-daemon/src/display_model_execution_tests.rs` replays real `display-model.resolve` against the persisted section.
3. Manual: open Models -> a model -> Customize; rename a label and toggle `usable`; reload the screen and confirm both persisted, then confirm stage playback is unchanged (expected: saved metadata only).
