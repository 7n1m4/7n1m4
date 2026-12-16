---
name: airi-scenes-backgrounds
description: >-
  Build/debug Flutter stage backgrounds and scenes: tint/image backdrop resolution, client-local scene library, builtin seeding, per-card active selection, removal clearing. Stage layout uses airi-stage-ui-surfaces; card persistence uses airi-data-persistence.
---
# AIRI Scenes & Backgrounds
Flutter owns rendering and the scene library. The Rust daemon has no background
verb and carries no background bytes; it owns only card documents. The library
itself never writes to the daemon (write-back path below).

## Owner files
- `apps/flutter/lib/features/stage/stage_background.dart` — `StageBackground`,
  `StageBackgroundKind {none, tint, image}`, `tintFromHex`, `StageBackgroundResolver`.
- `apps/flutter/lib/features/stage/stage_scene_manager.dart` — `StageSceneStore`,
  `StageSceneEntry`, `StageSceneException`, `stageBuiltinScenes`.
- `apps/flutter/lib/features/stage/stage_scenes_screen.dart` — `StageScenesScreen`;
  all mutations go through the injected `StageSceneStore`.
- `apps/flutter/lib/navigation/navigation_shell.dart` — only caller: seeds store
  on card select, writes selections back to card documents.
- Painting: `apps/flutter/lib/features/stage/stage_overlays.dart` (`StageBackgroundLayer`).
- Bundled art: `apps/flutter/assets/backgrounds/*.jpg` (JPEG; no AVIF codec here).

## Invariants
1. **Client-local, atomic.** `StageSceneStore` persists `scenes.json` in its
   injected `storageDirectory` (temp file, then rename). Construction touches
   no filesystem; the owning screen calls `load()`.
2. **Fail loud.** `StageBackgroundResolver` gives absolute path + fingerprint
   for a local file; remote URL, missing file, or bad tint throws
   `StageBackgroundException`. Only `tintFromHex` is lenient (invalid → `none`).
3. **Per-card fallback.** `activeBackgroundFor(cardId)`: card's own selection,
   else library-wide, else `none`. `activeForCard` skips the fallback (per-card
   Clear active ignores the global scene).
4. **Non-destructive seeding.** `load()` seeds both `builtin:` scenes when
   absent, repairs stale bundled copies, never overwrites a user entry sharing
   a builtin id. `seedActiveForCard` ignores unknown ids; `'none'` clears.
5. **Removal clears dependents** globally and per-card. Unknown activation
   throws `StageSceneException('unknown-scene')`; malformed entries fail
   `load()` with `invalid-entry`, never silently dropped.
6. **Ids:** user `bg-…`; builtins `builtin:cozy-tea-corner`, `builtin:cute-streaming-room`.

## Card write-back (owner, not store)
`StageSceneStore` never touches a card document; `navigation_shell.dart` does:
- **Seed:** `_restoreBackdropForSelectedCard()` → `client.cardsGet` →
  `readCardActiveField(card, 'activeBackgroundId')` (checks
  `extensions.airi.{active_state,modules}`, then `data.extensions` mirror) →
  `store.seedActiveForCard`. Best-effort: failed/null read leaves selection alone.
- **Write:** `StageScenesScreen.onSelectionChanged` → `_activateBackdrop(cardId,
  id ?? 'none')` → fresh `cardsGet` → `withCardActiveField(...)` (writes both
  `modules` and `active_state`, root + nested mirrors, other fields verbatim)
  → `client.cardsUpdate`; errors via `_runWrite`/`userSafeConnectionError`.
  Clearing writes `'none'`; the field is never deleted.

## Screen behavior
- Inject `StageImagePicker` in tests; never open a platform dialog in a test.
- `_canPickImage` gates Add image (macOS/Android/iOS default, or host-set
  `imagePickerAvailable`); tint scenes remain without the plugin.
- Picker cancel (`null`/empty) adds nothing, not an error. `onChanged` fires
  after every mutation; `onSelectionChanged` only on effective change.
- Typed exception text renders inline; other errors show a generic message.

## Troubleshooting
- Listed but stage shows none: unknown stored id resolves silently to `none`.
- Image breaks after source moves: entries store absolute `imagePath`; re-add
  the file, do not hand-edit `scenes.json`.
- Selection reverts on card switch: check the seed read and `_backdropRestored`.

## Verification evidence

**Red→Green TDD:** any scene/background bug fix or behavior change starts with the smallest failing scoped test (`flutter test test/stage_scene_management_test.dart` red → minimal fix → same green; TDD anchors `apps/flutter/test/tdd/w242_stage_background_tdd_test.dart`, `apps/flutter/test/tdd/w244_stage_scene_manager_tdd_test.dart`, `apps/flutter/test/tdd/w245_stage_scenes_screen_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- `apps/flutter/test/stage_scene_management_test.dart`: real store+screen vs
  temp dir — seeding/repair, tint+image CRUD, loud errors, reload persistence,
  per-card independence, removal clearing.
- `apps/flutter/test/stage_background_test.dart`: `tintFromHex`, resolver, layer. From `apps/flutter/`: `flutter test test/stage_scene_management_test.dart test/stage_background_test.dart`.

## Related
- Stage shell/overlays: `airi-stage-ui-surfaces`; card persistence: `airi-data-persistence`.
