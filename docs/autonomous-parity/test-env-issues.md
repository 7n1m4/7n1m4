# Known Test-Environment Issues

Consult before re-debugging a flake. Each entry: symptom, reproduction, disposition, last-seen wave/commit. One ledger only.

## 1. `cards_crud` viewport scroll flake

- **Symptom:** `flutter test` runs at 800x600 viewport; the `Save` button lands at `Offset(715.8, 880.1)`, outside the root render tree `Size(800.0, 600.0)`; `tap()` warns "would not hit test"; `_scrollToTop` then throws `StateError: Bad state: No element` from `ensureVisible` (`No element`).
- **Reproduction:** `cd apps/flutter && flutter test test/cards_crud_test.dart` (single test `save rejects an empty name before the wire`); see `/tmp/card-fail1.log`.
- **Disposition:** Do NOT re-debug as logic. Fix is a scroll helper / viewport change, not card logic. Test helpers `_reveal`/`_scrollTo`/`_scrollToTop` in `apps/flutter/test/cards_crud_test.dart` (lines ~205-232) are the suspects.
- **Last seen:** after `e3e2935` (swarm audit hardening), 23 pass / 1 fail; commit `e3e2935d`.
- **Source:** `/tmp/card-fail1.log`; `apps/flutter/test/cards_crud_test.dart`.

## 2. `stage-tamagotchi` `typecheck:node` env-red (pre-existing)

- **Symptom:** `pnpm -F @proj-anima/stage-tamagotchi typecheck:node` (`hutch pm exec -- tsc --noEmit -p tsconfig.node.json --composite false`) is environment-red for pre-existing reasons; not a regression gate.
- **Reproduction:** `pnpm -F @proj-anima/stage-tamagotchi typecheck:node`.
- **Disposition:** Do not treat red as regression. Check whether changed files appear in its errors rather than failing the whole run.
- **Last seen:** pre-existing; observed through r17 (HEAD `398c133b`).
- **Source:** `apps/stage-tamagotchi/package.json` (`"typecheck:node"` script, line 15); `docs/analysis-slint-logic-inventory.md` (section 5 commands note).

## 3. `sm audit` / audit-packet live blocked (env-blocked, not code)

- **Symptom:** Live audit (`node scripts/sm.mjs audit`, `node scripts/tests/audit-packet.mjs`) blocked because `.wave0/` tree (including `.wave0/lane-airi-n90x/receipt.json`) is absent; `receipts_present` invariant cannot be satisfied. `state/` r17 artifacts exist but the receipt files are not on disk.
- **Reproduction:** `ls .wave0` → `No such file or directory`; `node scripts/sm.mjs audit`.
- **Disposition:** Env-blocked, not a code defect. Do not "fix" by fabricating receipts. Reconcile only via `node scripts/sm.mjs recover` / bootstrap once `.wave0` is restored.
- **Last seen:** r17 (base `38613b6e`, head `1c0d01b4`); HEAD `398c133b`.
- **Source:** `scripts/lib/state-verifier.mjs` (`RECEIPT_MANIFEST`, `.wave0/lane-airi-n90x/receipt.json`); `state/SUMMARY.md` (RED evidence, `MODULE_NOT_FOUND`); `state/current_wave.json`.

## 4. Build typecheck asymmetry: `stage-tamagotchi` vs `stage-web`

- **Symptom:** `stage-tamagotchi` build includes typechecking; `stage-web` build does not. Full-build verification is meaningful for tamagotchi (catches type errors) but not for stage-web (type errors surface only via explicit `pnpm -F @proj-anima/stage-ui typecheck`).
- **Reproduction:** n/a (standing policy).
- **Disposition:** For stage-web changes, always run `pnpm -F @proj-anima/stage-ui typecheck` explicitly; do not rely on build. For stage-tamagotchi, build suffices but `typecheck:node` remains env-red (entry 2).
- **Last seen:** standing policy (AGENTS.md §8).
- **Source:** `AGENTS.md` §8 "Proportional Validation" (build configuration bullet).
