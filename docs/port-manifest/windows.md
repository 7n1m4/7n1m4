# Port Manifest — Electron BrowserWindow Surfaces

> **RETIRED / HISTORICAL (2026-12-16):** this port manifest inventories the deleted TS/Vue/Electron tree. Its generator (`scripts/gen-manifest/gen-manifest.mjs`) is untracked/deleted (`scripts/` has no tracked files) and cannot be re-run; source paths below do not exist in the tracked tree. Unchecked `[ ]` boxes and tick sidecars are historical snapshot state, not pending work. Live status: `docs/feature-parity-checklist.md`.


Generated from `apps/stage-tamagotchi/src/main/windows/**/index.ts`.
The 13 named surfaces map onto this inventory; RPC helper files (`*/rpc/index.electron.ts`) are grouped under each window entry.

Total window definitions: **13**

- [ ] **about** — `apps/stage-tamagotchi/src/main/windows/about/index.ts`
  - detected flags: width, height, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **beat-sync** — `apps/stage-tamagotchi/src/main/windows/beat-sync/index.ts`
  - detected flags: width, height, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **caption** — `apps/stage-tamagotchi/src/main/windows/caption/index.ts`
  - detected flags: width, height, x, y, transparent, alwaysOnTop, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **chat** — `apps/stage-tamagotchi/src/main/windows/chat/index.ts`
  - detected flags: width, height, x, y, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **customizer** — `apps/stage-tamagotchi/src/main/windows/customizer/index.ts`
  - detected flags: width, height, transparent, alwaysOnTop, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **devtools** — `apps/stage-tamagotchi/src/main/windows/devtools/index.ts`
  - detected flags: width, height, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **main** — `apps/stage-tamagotchi/src/main/windows/main/index.ts`
  - detected flags: width, height, x, y, frame, transparent, alwaysOnTop, backgroundColor, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **notice** — `apps/stage-tamagotchi/src/main/windows/notice/index.ts`
  - detected flags: width, height, transparent, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **onboarding** — `apps/stage-tamagotchi/src/main/windows/onboarding/index.ts`
  - detected flags: width, height, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **settings** — `apps/stage-tamagotchi/src/main/windows/settings/index.ts`
  - detected flags: width, height, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **splash** — `apps/stage-tamagotchi/src/main/windows/splash/index.ts`
  - detected flags: frame, transparent, alwaysOnTop, show, title
  - ready-to-show handling: yes
  - constructor: `not found (created via shared helper)`

- [ ] **stage** — `apps/stage-tamagotchi/src/main/windows/stage/index.ts`
  - detected flags: width, height, x, y, transparent, alwaysOnTop, show, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`

- [ ] **widgets** — `apps/stage-tamagotchi/src/main/windows/widgets/index.ts`
  - detected flags: width, height, x, y, transparent, alwaysOnTop, title
  - ready-to-show handling: no
  - constructor: `not found (created via shared helper)`
