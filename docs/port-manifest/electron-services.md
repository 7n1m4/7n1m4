# Port Manifest — Electron Main-Process Services

> **RETIRED / HISTORICAL (2026-12-16):** this port manifest inventories the deleted TS/Vue/Electron tree. Its generator (`scripts/gen-manifest/gen-manifest.mjs`) is untracked/deleted (`scripts/` has no tracked files) and cannot be re-run; source paths below do not exist in the tracked tree. Unchecked `[ ]` boxes and tick sidecars are historical snapshot state, not pending work. Live status: `docs/feature-parity-checklist.md`.


Generated from `apps/stage-tamagotchi/src/**` (excluding tests).



## tray (5)

- [ ] `apps/stage-tamagotchi/src/main/assets.ts`
- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/tray/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/ported.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/splash/index.ts`

## updater (8)

- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/auto-updater.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/about/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/settings/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/settings/rpc/index.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`

## shortcut / hotkey (15)

- [ ] `apps/stage-tamagotchi/src/main/assets.ts`
- [ ] `apps/stage-tamagotchi/src/main/configs/global.ts`
- [ ] `apps/stage-tamagotchi/src/main/electrobun-env.d.ts`
- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/i18n/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/shortcuts/mic-toggle.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/process-spawner.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/shortcuts/mic-toggle.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/caption/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/chat/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/splash/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/stage/index.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/splash.main.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`

## capture / screenshot / display (27)

- [ ] `apps/stage-tamagotchi/src/main/electrobun-env.d.ts`
- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/agentic/companion.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/identity.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/pairing.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/transport-registry.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/widgets/artistry-bridge.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/widgets/providers/base.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/dock-mode.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/screen.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/vision.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/window-bounds-provider.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/beat-sync/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/caption/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/chat/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/display.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/ported.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/view.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/stage/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/widgets/index.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/beat-sync.main.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/main.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/splash.main.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/generate-motion.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/tools/builtin/image-journal.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/utils/screen-capture.ts`

## dialog / file (7)

- [ ] `apps/stage-tamagotchi/src/main/app/leveldb-guard.ts`
- [ ] `apps/stage-tamagotchi/src/main/electrobun-env.d.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/pairing.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/mcp-servers/index.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/splash.main.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`

## menu (2)

- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/tray/index.ts`

## power / suspend / resume (5)

- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/window.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/sensors/index.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/stage-window-lifecycle.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`

## protocol / scheme (0)



## notification / notice (42)

- [ ] `apps/stage-tamagotchi/src/main/app/leveldb-guard.ts`
- [ ] `apps/stage-tamagotchi/src/main/app/migration.ts`
- [ ] `apps/stage-tamagotchi/src/main/app/single-instance.ts`
- [ ] `apps/stage-tamagotchi/src/main/electrobun-env.d.ts`
- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/rpc/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/agentic/companion.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/agentic/http-endpoint.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/agentic/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/channel-server/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/daemon-gateway.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/identity.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/pairing.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/transport-adapter.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/libp2p/websockets-bun-close.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/mcp-servers/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/plugins/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/airi/widgets/artistry-bridge.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/auto-updater.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/dock-mode.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/screen.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/vision.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/window.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/sensors/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/shortcuts/mic-toggle.ts`
- [ ] `apps/stage-tamagotchi/src/main/tray/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/chat/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/customizer/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/notice/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/registry.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/app-icon.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/display.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/ported.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/referenced-window.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/splash/index.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/splash.main.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/controls-island.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/settings/server-channel.ts`
- [ ] `apps/stage-tamagotchi/src/renderer/stores/stage-window-lifecycle.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`

## auto-launch / login item (0)



## clipboard (1)

- [ ] `apps/stage-tamagotchi/src/main/electrobun-env.d.ts`

## window state / bounds persistence (13)

- [ ] `apps/stage-tamagotchi/src/main/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/dock-mode.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/screen.ts`
- [ ] `apps/stage-tamagotchi/src/main/services/electron/window.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/caption/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/chat/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/customizer/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/display.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/ported.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/shared/window.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/stage/index.ts`
- [ ] `apps/stage-tamagotchi/src/main/windows/widgets/index.ts`
- [ ] `apps/stage-tamagotchi/src/shared/eventa.ts`
