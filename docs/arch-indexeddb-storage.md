# Storage Architecture (pointer)
> **RETIRED (wave58, 2026-12-14):** pointer to the deleted IndexedDB/unstorage renderer topology (`packages/stage-ui/src/database/README.md`, deleted with that package); retained as history only. Live persistence is Rust (`crates/anima-store/`, `docs/data-catalog.md`); the Flutter client holds no core state.

**Status:** historical dev-troubleshooting note; the technical content moved into code.

Renderer persistence — the `unstorage` topology (`local:` → IndexedDB `airi-local`,
`outbox:` → IndexedDB `airi-sync-queue`), the remote-sync enqueue exclusions, the
per-domain repository key table and the origin-scoped "dev port switch" effect (Electron
`userData` `app-config.json` vs. per-origin LocalStorage/IndexedDB, `start_airi.bat`) —
is documented in [`packages/stage-ui/src/database/README.md`](../packages/stage-ui/src/database/README.md).
Persisted-key inventory: [`docs/data-catalog.md`](./data-catalog.md).

Skills: `airi-data-persistence`, `airi-binary-safety`.