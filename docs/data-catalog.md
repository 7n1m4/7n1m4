# AIRI Data Catalog

A comprehensive inventory of every persisted store, namespace, and key in the AIRI codebase — their shapes, file locations, sync behaviors, and relationships. Intended as a reference for implementing selective sync, adding new stores, or debugging persistence issues.

**Architecture/status note (migration contract, baseline `dd22d8a3a5464ece82f954a0d4b7d5b56bfcb70c`):** the approved destination is one local Rust/Rune application and one profile owner per device, with direct typed in-process services, not an Anima daemon/client split or internal RPC. This document registers that destination's storage contract below; it does **not** claim the runtime, profile adoption or upgrades have shipped. During coexistence Flutter (`apps/flutter`) remains the default and regression reference, and the existing daemon remains the single writer for its SQLite database. Flutter holds view/client-local state such as composer drafts and scenes. Keep the legacy trust gates intact until their implementations retire. The Vue web UI and Electrobun desktop app were deleted 2026-12-13 (web-death C1–C3) and survive only in git history.

**How to read this catalog:** the approved-but-unshipped Rune contract is separated from the operative inventory under **Storage Layer Architecture**: daemon SQLite (tables/repos in `crates/anima-store/src/lib.rs`: SettingsRepo, ProviderRepo, DatingSimStateRepo, EchoChipRepo, SessionRepo, MessageRepo, SummaryRepo, JournalRepo, MemoryEmbeddingRepo, ScrubRunRepo, CardMetadataRepo, CardRepo, StickerRepo) plus the Flutter client-local keys noted there. Everything from §1 onward that describes IndexedDB/`unstorage`/`localforage`/`localStorage` stores, `storage.ts`, Pinia stores, and the BYOS outbox is **retired migration reference** for the deleted TS/Vue tree (waves 55–58) — retained so deleted key shapes remain decipherable in git history. Present-tense TS claims in those sections (e.g. "remain TS-written") are historical and must not be read as live behavior; no TS store writes state in the current product. Existing schema details below are only as verified against `crates/anima-store/src/lib.rs` / `crates/anima-daemon/src/gateway.rs`; do not infer new schemas from the retired sections.

---

## Approved Rune migration storage contract — not yet shipped

This is the step-1 contract, not a new store implementation or a successful-upgrade report. The shipped/coexistence inventory follows under **Storage Layer Architecture**; historical sections remain below it. Ownership moves to `anima-runtime` only with the corresponding implementation and parity evidence, tracked in [the feature checklist](./feature-parity-checklist.md) and [the architecture contract](../ARCHITECTURE.md). Preserve existing SQLite rows, identifiers, serialized formats, settings keys, user files and cache mappings; do not reseed or change schema solely for the UI port. There is no new RPC exposure, sync service or automatic device migration.

### Stage library and per-window overlays

The native preview reuses `airi.sqlite`’s `stickers` table, not the retired
web keys in §3.3. Each row holds `id`, `name`, image bytes in `data`,
`created_at` and `updated_at` in milliseconds, and optional `label`,
`character_id` and `mime_type`. Placing one image twice creates two temporary
instances, not two library rows. Coordinates, rotation, scale and expiry do
not survive a restart. Removing an instance does not delete its source image.

The same profile owns `settings/captions`, `settings/control-strip`,
`settings/stage-model` and `settings/user-profile` (fields in §4.22). The
caption text, active sentence and speech progress are not saved settings.
Editing a catalog label does not rename the model’s raw key, change a card’s
wardrobe or confer permission to load a file.

In the Rune preview, a display default is not permission to overwrite a
malformed `settings/general` or `settings/theme` row. A decode error blocks
only that section; Retry reads it again. A storage failure is not a missing
row. The stage caption switch updates `settings/captions.enabled` and
`settings/control-strip.captionOpen` in one transaction. Showing from `none`
selects `bottom`. Ordinary style edits do not mirror visibility into the dock.
The dock editor uses the existing `characterFavoritesGlobal` array (last three
card IDs, oldest first), not the per-character favorites maps.

A chosen setup swatch records `themeHue` (degrees, 0 inclusive to 360
exclusive) in the onboarding draft. Applying a pacing suggestion records
`pacingPreset`, not a timing log. These are choices for launch, not an
immediate edit of the active theme or character.

### Temporary screen access

The Screen step can save interest, delivery and analysis preferences. Neither a
saved draft nor a card grants access. The source choice, permission, active app
label and exclusion keywords for the preview are not written to the profile.

On supported Linux Wayland desktops, **Allow listing** can expose display details
and metadata for **all windows**, including their titles. This continues while
choosing, waiting and previewing. The selected source limits what is shown,
not what the compositor shares. Anima uses titles transiently for local filtering;
it does not display, log or save them. No screen images, model or network service
are involved. Pause ends the session rather than storing permission for later.

### Native Settings and model choices

- `settings/chat` stores two shortcuts and the stream idle timeout in milliseconds. Only Suggest can be disabled. Rune treats the old integer `30000` as `600000` without rewriting a read. An explicit save persists the effective value; `30000.0` is invalid. Zero disables the idle deadline.
- Desktop launch at login is a per-user OS registration for the exact preview executable and profile argument. The saved `settings/general.autostart` field is historical, not authority to register. An unrelated save must preserve retired keys and opaque values. Never transfer an OS entry in a backup or replace an entry for another profile.
- `settings/local-llm` stores GGUF preferences, not an active provider or a loaded model. Account selection, build support and model availability are separate.
- `settings/hearing` selects managed Whisper with `activeModel: "file:anima-managed/whisper"`, `activeCustomModel: ""` and `activeProvider` set to `whisper-local` or its retained qualified account. Only explicit use selects it. Setup drafts use `sttModel` and `sttProvider` until Launch. An omitted model can inherit the saved choice on the same local account; a deliberate reset or account change must not copy a private path. Cloud models cannot use the marker. A missing or changed managed file is unavailable, never a reason to substitute a manual file.
- A catalog import adds a model, not a stage default. Desktop files stay in place; a picked document without a reusable path uses profile storage. A starter’s explicit no-body selection suppresses only the profile fallback. Selecting a model on the card still works.

### Local-only `settings/chat-window`

Register one future `SettingsSection` key, **`settings/chat-window`**, in the existing SQLite `settings` table. Its owner is the in-process runtime; only local view actions update it. It is **not implemented at the baseline**, is **not** another member of the 27 legacy RPC-registered sections in §4.22, and must stay outside the legacy `settings.get`/`settings.set` allowlist. Do not add transport adapters, an internal JSON-RPC dispatcher or a duplicate preference file for it. These are device-local window preferences, not chat content or a manual-transfer domain.

Field names below are the persisted JSON contract, with defaults for a missing field. Loading a default is not evidence that it was persisted. Preserve untouched/unknown fields when updating the latest value; commit a mode change only once its target view is ready.

| Field | Values and meaning | Fresh/default value |
| :--- | :--- | :--- |
| `mode` | `floating` = compact companion chat; `legacy` = rail/session-column chat window; `fullscreen` = chat within the stage window, not another runtime | `floating` |
| `placement` | `attached` follows the stage and shares its pin; `free` uses a compositor-managed secondary window with its own bounds and pin | `attached` |
| `pinned` | Boolean saved pin preference for free floating chat; attached chat uses the stage pin instead. Apply only where the OS supports it; never emulate always-on-top or focus through compositor commands | `true` |
| `danmaku` | Boolean message-feed presentation toggle; not a transcript store, auto-send or background execution permission | `false` (feed off) |
| `floating` | Bounds object: `width`, `height` in logical pixels; optional `x`, `y` for free position and optional `attachedOffset: { x, y }` relative to the stage. No position is invented when the compositor withholds global geometry | `{ "width": 520, "height": 640 }`; positions/offset omitted |
| `legacySessionsCollapsed` | Boolean hiding the 240-logical-pixel session column; collapsed content is inert, not a second active conversation | `false` (expanded) |
| `fullscreenEnabled` | Boolean opt-in experimental gate. A saved `mode: "fullscreen"` resolves to Floating while this is false | `false` |

Reuse existing `ControlStripSettings.chat_open` (JSON `chatOpen`, `settings/control-strip`, default `false`) for visibility: fresh chat starts folded; restore an open chat only from that preference. Do not add another `open`/`folded` field. Restore bounds clamped to the available work area: Floating defaults to 520×640, minimum 440×360 where space permits; Legacy opens at 1000×700, minimum 760×480. On Wayland, attached chat is a panel within the enlarged stage window, or an in-bounds overlay when width is insufficient, always with a reachable fold action. Offer explicit Attach/Detach rather than pretending global drag/snap geometry is available. Saved optional free coordinates do not authorize global pointer observation or compositor control.

Mode switches are single-flight, sharing one runtime draft per session: allow pending attachment reads up to 10 seconds, then commit preferences and retire the old view only after target readiness. Failure/timeout retains the old mode, unsent text, selection, attachments and focus. Character-rail picks belong to that chat window; only explicit stage selection changes the persisted stage character. Do not store credentials, attachment bytes, transient focus/selection or another copy of messages in this section.

Interaction/default evidence is the pinned AIRI revision `e4874f8f8ac9860989603f1d9c50fb84931270bb`: [chat config and bounds](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/apps/stage-tamagotchi/src/main/windows/chat/index.ts), [floating placement](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/apps/stage-tamagotchi/src/main/windows/chat/floating.ts), and [Legacy session-column default](https://github.com/moeru-ai/airi/blob/e4874f8f8ac9860989603f1d9c50fb84931270bb/apps/stage-tamagotchi/src/renderer/pages/chat.vue). These are layout/behavior references, **not** an Electron config import or permission to restore its transport.

### Profile roots, ownership and upgrade protection

The native host will inject `ProfilePaths { data, support, cache }`; libraries must not rediscover global paths. Desktop preview requires `--profile <absolute-directory>` with distinct `data/`, `support/` and `cache/` beneath it, rejecting missing arguments, an existing production root and symlink escapes. Mobile preview uses a distinct `.preview` application ID and sandbox. Production and preview must never write the same profile concurrently or silently merge their data. Headless scenes/tests use temporary roots and injected provider/device access only: no ambient credentials, command discovery, real model cache, session bus or audio hardware.

**Production mapping is a cutover requirement, not verified installed-path evidence:** preserve old Flutter support/cache identity rather than deriving paths from the new `anima` executable name. Desktop `data` remains `dirs::data_dir()/airi-slint` for `airi.sqlite` and `acp.json`; mobile `data = support/airi-slint`. Never fall back to a temporary directory for user data.

| Host | Support / cache mapping to preserve at cutover |
| :--- | :--- |
| Linux | Existing XDG data/cache roots for `com.example.anima_control`; honor the existing `anima_control` fallback when the ID directory is absent |
| Windows | Existing Roaming/Local AppData roots for `com.example/anima_control` |
| macOS | Existing container Application Support/Caches mapping with `com.example.animaControl` |
| Android | Existing `filesDir` / `cacheDir` sandbox roots |
| iOS | Existing container Application Support/Caches roots directly |

Before adopting a profile on **each OS**, record the old host's actual path-provider results on the same disposable installation, with the original bundle ID, signing identity and sandbox. The table is an expected mapping; if measurements differ, use the measured original mapping. No directory scanning, cross-device copy, automatic merge of conflicting roots or accidental reseed. Never read the old `server-channel` credentials or certificates. An independently installed or previously paired phone has no implicit copy of a desktop database: offer local setup or explicit secret-free import, not an empty transcript labeled a successful migration.

Before adoption the user must close Flutter and, on Linux, stop/disable the old service and D-Bus activation. Show conflict instructions; do not manipulate an installed service. Open stable `data/anima.lock` read/write without truncation and hold an OS-exclusive `std::fs::File::try_lock` for the profile lifetime; never unlink the lock file. On Linux also hold the existing `anima_core::single_instance::acquire(&paths.data)` PID guard so an older daemon respects ownership; its `/proc` heuristic alone is not a mutex. Busy/unsupported locks, ambiguous old PID, permissions errors and second launches fail closed, never open another writer or forward to the running instance. Contention shows “Profile already in use” with Retry/Quit. Clean-shutdown and crash release still require disposable-profile proof.

Before enabling WAL or migrating an existing DB, read `PRAGMA user_version` and reject unreadable/future versions (baseline schema **15**). Preserve the existing busy timeout, foreign keys, WAL and transactional migrations. These stricter checks are required work, not a claim about baseline `Database::open` behavior.

On first adoption and before subsequent upgrades, require an owner-only rollback directory under `data`, **excluded from vault archives and all cloud backup/transfer**. Use SQLite's online backup API (`rusqlite` 0.31 `backup::Backup::new`), never a raw copy of a live WAL database. Snapshot existing `acp.json`, composer-draft and scene files alongside it and record absent files. Stage partial backups separately; verify integrity, schema and row counts before atomically renaming a completion marker. Never overwrite the last complete backup. A failed backup leaves originals alone, blocks writes and offers Retry/Quit. This recovery image **may contain secrets** and is not an export. Restore rehearsal uses a scratch clone with both applications stopped and old WAL/SHM excluded; preserve newer data separately and never auto-restore over it. No upgrade/rollback success is asserted until these proofs exist on the target OS.

### Drafts, scenes, model cache and transfer boundaries

| Durable item | Required preserved semantics in the runtime port |
| :--- | :--- |
| `support/composer_drafts.json` | Keep `{ "version": 1, "drafts": { "<sessionId>": "<text>", "": "<pre-session draft>" } }`, including the empty session key; empty text clears an entry. Reserve that key for New chat. An imported blank or whitespace-only ID must never select, replace or inherit this draft. Replay edits/clears made before load over the disk result. Debounce 200 ms; flush on session change, successful send, pause and close. Write/flush a sibling temp then atomically replace. Missing means empty; malformed/future data must not be overwritten on read. I/O errors retain unsaved text; close failure retains the window for retry or explicit discard. Do not depend on an exit callback for mobile durability. |
| `support/scenes.json` | Keep `entries`, `activeId`, `activeByCard`; resolve card selection before library selection, honor explicit `none`, do not erase local choices on unknown card references, and clear dangling selections on removal. Reuse both bundled JPEGs under the same `cozy-tea-corner` / `cute-streaming-room` built-in identities, seeding only when absent. Existing Flutter behavior is inventoried in §3.1's scene-library note; this row specifies the port, not another shipped store. |
| `support/models/` | Explicit mobile document imports only. The card's local file reference `model-asset:<uuid>.<ext>` resolves beneath this profile's support root, not an absolute sandbox path or a remote URL. Do not store a transient picker grant. The model bytes stay on-device, outside vault exports and ordinary cache eviction. Reject incomplete or oversized input before changing the selection. Desktop paths and upgrade-time references stay in place. |
| `cache/model-cache` | Preserve directory mapping, URL-to-cache filenames and content fingerprints from `apps/flutter/lib/features/stage/model_asset_resolver.dart`, including atomic cache writes. Keep extracted model bundles in the owning profile's cache, separate from durable imports and the legacy desktop data root. This is an application cache, not system temp or a new transfer domain. Missing assets show reselect/retry, never trigger an automatic upgrade-time network fetch. Referenced user files stay in place; do not copy them on upgrade. |
| `cache/managed-models/<profile>/` | Optional `ggml-tiny-q5_1.bin` (Whisper) and `model.safetensors` (Moondream) downloads. The namespace is lowercase hex SHA-256 of the canonical data directory path’s encoded OS bytes, not its contents. A private `.<filename>.part` is never a verified model. Check the pinned size and digest before replacement and inspect the file again on restart. No receipt sidecar, automatic fetch or vault export. Eviction does not authorize using a different model. |

Existing cards, sessions/messages, summaries, journal/echo/dating-sim rows, provider instances, settings, onboarding flags and opaque document fields retain their current storage and identity. Providers and secret-bearing settings stay private; views/events/logs receive only sanitized projections and write-only secret edits. Drafts, scenes and window preferences remain device-local. Credential-bearing data and local recovery snapshots must be excluded from cloud backup/transfer.

Retain only existing explicit **secret-free** manual transfers: vault selection remains `characters`, `chats`, `memory`, with the existing sanitized `settings/settings.json` companion; no providers, backgrounds, profile snapshots, locks or new domains. Reject archives advertising **or containing** provider rows, regardless of manifest claims. Never use unrestricted `VaultSelection::all()` for transfer. Preserve archive schemas and `INSERT OR IGNORE` restore behavior, not automatic synchronization or destructive replacement. Local document reads never persist a transient handle grant and enforce the format limit before inspection or confirmation; a cancelled picker or explicit Cancel, an empty or partial import, and a stale-length archive never become a completed backup, while a refused export write leaves the prior destination untouched. Existing gateway checks remain in force for as long as that host ships.

### Measurement and release claims

Profile adoption, installed paths, credentials remaining usable without disclosure, WAL-complete rollback, draft/scene retention and clean lock release must be proven with disposable fixtures before production adoption. Do not inspect or mutate the user's real profile as a development shortcut. Startup work on storage/migrations, model loading, network, audio, indexing and inference stays off the interactive frame. The Linux objective remains process start to **both first usable character presented and actual runtime subscription <200 ms**, measured on the reference host with a release build, provisioned disposable profile and fixed local VRM. Record initial/repeat launches separately plus UI-first, subscription and model-ready timestamps; a skeleton, onboarding page, black capture or unpresented frame is not success. Missing presentation timestamps or a missed target blocks cutover; no timing or upgrade pass is claimed here. Flutter remains the default until the replacement's per-target feature, upgrade and release gates pass.

## Storage Layer Architecture

**Current (operative during coexistence):**

| Layer | Backend | Use Case |
| :--- | :--- | :--- |
| **Daemon-owned structured data** | SQLite `airi.sqlite` under `<data_dir>/airi-slint/` (`crates/anima-store/src/lib.rs`, `crates/anima-daemon/src/core.rs`) | Cards, sessions/messages, memory, echo chips, dating-sim state, settings sections, provider instances |
| **Daemon settings** | SQLite `settings` table, one row per `settings/<section>` blob via `settings.get`/`settings.set` | The 27 typed daemon settings sections registered in `settings_sections!` (`crates/anima-daemon/src/core.rs`; the typed `local-llm` section is deliberately unregistered there — see §4.22) |
| **Flutter client-local state** | Small JSON files in the Flutter client's storage (e.g. `composer_drafts.json` via `path_provider`, `apps/flutter/lib/features/chat/composer_draft_store.dart`; `scenes.json` via `StageSceneStore` in `apps/flutter/lib/features/stage/stage_scene_manager.dart`) | Unsent drafts, view/client-local libraries (incl. stage scenes/backgrounds) — never daemon state, never uploaded, never in a vault archive |

**Daemon vault archive domains (2026-12-16, R01):** `vault.archive.collect` accepts only `characters`, `chats`, and `memory` (`VAULT_ARCHIVE_DOMAINS` + `vault_archive_selection` in `crates/anima-daemon/src/gateway.rs`). `backgrounds` is **not** a vault domain: backgrounds/scenes are Flutter client-local `scenes.json` with no daemon store, so the daemon rejects that domain explicitly (`unsupported vault archive domain: backgrounds`, covered by `vault_archive_selection_rejects_backgrounds_explicitly`) instead of emitting a silently empty archive marker. `providers` is likewise rejected at the gateway (credential-bearing rows must not cross the wire; `vault.status` reports only byte counts) even though `VaultSelection` in `crates/anima-core/src/vault.rs` can still parse it internally. Any older text implying backgrounds (or providers) export via the daemon vault is stale. Backgrounds export, if needed, is a client-local file copy — the daemon vault never carries them.

**Retired (historical reference only — deleted with the web/Electron tree):** IndexedDB via `unstorage` (`local:*` / `outbox:*` under `packages/stage-ui/src/database/storage.ts`), IndexedDB via `localforage` for blobs (`{prefix}-{id}`), and browser `localStorage` (`settings/{group}/{key}`). None of these backends exists in the shipped Rust+Flutter product; §1–§4 below inventory their deleted key shapes for migration archaeology only.


### Daemon-owned SQLite (Rust core)

The Rust daemon owns `<data>/airi-slint/airi.sqlite` (schema version tracked by
`PRAGMA user_version` in `crates/anima-store/src/lib.rs`). It is the single writer for
daemon mode. (Historical note: the deleted Vue client once mirrored `likes`/`bookmarks`
and provider catalog into `local:characters` / `local:providers`; those mirrors died
with the web tree — `packages/stage-ui/src/stores/characters.ts` and
`stores/provider-catalog.ts` are deleted paths, cited here only as history.)
**All other `local:*` keys are likewise retired TS state, not live mirrors** — notably
the IndexedDB chat session store (`local:chat/sessions/*`, `local:chat/index/*`) with
its BYOS outbox/`sync-engine.ts` reconciliation (§1, §6), memory lanes, and the
`local:airi-cards` cache. The daemon owns card CRUD via `cards.create`/`cards.get`/
`cards.list`/`cards.update`/`cards.delete`/`cards.import` (schema v7 `cards` table);
Flutter consumes daemon RPCs and keeps no `local:airi-cards` cache.

| Table | Shape | Repository | Sync |
| :--- | :--- | :--- | :--- |
| `card_metadata` (schema v6) | `card_id text primary key, liked int, bookmarked int, updated_at int` — one row per card; absent row = both flags false | `anima_store::CardMetadataRepo` (`crates/anima-store/src/lib.rs`) | none — daemon-owned local state; exposed to clients via `cards.metadata` / `cards.metadata.set` RPCs (`crates/anima-daemon/src/gateway.rs`) |
| `cards` (schema v7) | `id text primary key, name text, document text, created_at int, updated_at int` — one row per card; `document` is the verbatim full-fidelity AiriCard JSON (opaque to the daemon), `name` a denormalized copy for listing | `anima_store::CardRepo` (`crates/anima-store/src/lib.rs`) | none — daemon-owned local state; CRUD via `cards.create`/`cards.get`/`cards.list`/`cards.update`/`cards.delete`/`cards.import` RPCs (`crates/anima-daemon/src/gateway.rs`) |
| `sessions` (schema v1) | `id text primary key, title text not null default '', created_at int, updated_at int, metadata text not null default '{}'` — one row per chat session; `metadata` is opaque JSON (universe / fork / retag keys) | `anima_store::SessionRepo` (`crates/anima-store/src/lib.rs`, `StoredSession`) | none — daemon-owned local state; listed/exported/forked through `sessions.list` / `sessions.export` / `sessions.fork` / `sessions.activate` / `sessions.universe.set` / `sessions.delete` (`crates/anima-daemon/src/gateway.rs`), all keyset-paged by `{ updatedAt, rowId }` |
| `messages` (schema v1) | `id text primary key, session_id text not null references sessions(id) on delete cascade, role text not null, content text not null, created_at int, metadata text not null default '{}'` + indexes `idx_messages_session_created` (session and creation time, v14), `idx_messages_created_at` — one row per turn; `metadata` carries `attachments` on user turns and `turnOutcome` (`pending` \| `complete` \| `cancelled` \| `failed`, sealed by `anima-runtime` before terminal events) on assistant turns | `anima_store::MessageRepo` (`crates/anima-store/src/lib.rs`, `StoredMessage`) | none — daemon-owned local state; read through `chat.history` (keyset `{ createdAt, rowId }`, inline attachment payloads redacted) and appended by the chat turn path |
| `summaries` (schema v2) = STMM daily blocks | `id text primary key, day text not null, content text not null, source_session_ids text not null default '[]', token_estimate int not null default 0, created_at int` + index `idx_summaries_day` — one row per summarization run, `day` a local `YYYY-MM-DD` key | `anima_store::SummaryRepo` (`crates/anima-store/src/lib.rs`, `StoredSummary`) | none — daemon-owned local state; written by the gated `stmm.upsert` (100-block cap) and read by `stmm.list`, rebuilt by `stmm.rebuild`, dropped by `stmm.delete` (`crates/anima-daemon/src/gateway.rs`) |
| `journal_entries` (schema v2) | `id text primary key, kind text not null default 'note', content text not null, embedding text, created_at int, updated_at int, character_id text, universe_id text` + index `idx_journal_created` — append-only LTMM ledger; `kind` ∈ `note` \| `dream` \| `milestone` \| `summary`. Landed scoping (commit `bddcf4cda5`): nullable `character_id`/`universe_id` columns via additive migration; `journal.append`/`journal.search` accept optional `character_id`/`universe_id`. Sacred Journal Rule retained (append-only; delete user-initiated only). Journal scoping green triple (store+core+daemon) landed; TS local-cache removal (`local:memory/text-journal/*`) is now unblocked (owned by another lane). | `anima_store::JournalRepo` (`crates/anima-store/src/lib.rs`) | none — daemon-owned local state; `journal.append` / `journal.search` (`crates/anima-daemon/src/gateway.rs`) |
| `memory_embeddings` (schema v3, `summary` rows re-keyed at v5) | `id text primary key, kind text not null, content text not null, vector text not null, created_at int` + indexes `idx_mem_emb_kind`, `idx_mem_emb_created` (v14). Journal appends reuse supplied vectors or write `[]` for local keyword matching. | `anima_store::MemoryEmbeddingRepo` (`crates/anima-store/src/lib.rs`, `MemoryEmbeddingRecord`) | none — daemon-owned local state. Opted-in prompts require matching live journal or summary text and scope before ranking. Only NULL source dimensions are global. Unmatched legacy entries are excluded. |
| `scrub_runs` (schema v4) | `id text primary key, started_at int, sessions_scanned int default 0, images_extracted int default 0, bytes_extracted int default 0, backup_path text` + index `idx_scrub_runs_started` — one row per completed media scrub | `anima_store::ScrubRunRepo` (`crates/anima-store/src/lib.rs`, `StoredScrubRun`) | none — daemon-owned local state; recorded by `sessions.media.scrub` |
| `settings` (schema v1) | `key text primary key, value text not null, updated_at int` — one row per `settings/<section>` blob; `value` is the typed section JSON | `anima_store::SettingsRepo` (`crates/anima-store/src/lib.rs`) | none — daemon-owned local state; read/written only through `settings.get` / `settings.set` (`crates/anima-daemon/src/gateway.rs`), which resolve the section against `settings_sections!` (`crates/anima-daemon/src/core.rs`) |
| `providers` (created at schema v1; instance columns added at v9) | `id text primary key, kind text not null, config text not null, enabled int not null default 1, updated_at int` plus additive `instance_id text not null default ''`, `label text not null default ''`, `is_primary int not null default 0` (schema v9) — one row per provider id carrying its instance fields (`StoredProvider.instance_id` / `label` / `is_primary`; `''` instance = default); `config` is the JSON config blob and may hold credentials at rest — secret-stripping happens on the wire projection (`provider_info` / `redacted_config` in `crates/anima-daemon/src/core.rs` strip secret-shaped keys before `providers.list` replies, and `providers.save` never echoes the apiKey back). The instance model has landed (`ProviderRepo::upsert_instance` / `get_instance` / `set_primary` in `crates/anima-store/src/lib.rs`); there is no `local:providers` mirror — Flutter reads/writes providers only through daemon `providers.list` / `.save` / `.delete` (`providers_screen.dart` via `DaemonClient.providersList` / `providersSave` / `providersDelete`). | `anima_store::ProviderRepo` (`crates/anima-store/src/lib.rs`, `StoredProvider`) | none — daemon-owned local state; `providers.list` / `.save` / `.delete` (`crates/anima-daemon/src/gateway.rs`) |
| `dating_sim_state` | `key text primary key, value text not null` — one row per persisted dating-sim state key; `value` is the JSON state blob | `anima_store::DatingSimStateRepo` (`crates/anima-store/src/lib.rs:915`) | none — daemon-owned local state; read/written through `dating_sim.get` / `dating_sim.set` (plus `.evaluate` / `.generate_narrative`) (`crates/anima-daemon/src/gateway.rs:2779,2796,2826,2858`); Flutter consumer in `features/dating_sim/` |
| `echo_chips` | `id text primary key, character_id text not null default '', chip_json text not null, created_at integer not null default 0, universe_id text` + index `idx_echo_chips_character` — one row per echo chip; `universe_id` nullable scoping column (schema v13) | `anima_store::EchoChipRepo` (`crates/anima-store/src/lib.rs:979`) | none — daemon-owned local state; CRUD through `echo.upsert` / `echo.list` / `echo.delete` (`crates/anima-daemon/src/gateway.rs:2949,2993,3012`); Flutter consumer in `features/memory/memory_screen.dart` |

`settings/stage-model` (`StageModelSettings`) stores the profile default `modelId` and a `catalog` of `CatalogDescriptor` entries (`id`, `name`, `format`, `source`, `file`, `url`; formats `vrm`, `live2d-zip`, `live2d-directory`, `spine-zip`, `pmx-zip`, `pmx-directory`, `pmd`). Rune browses a projection through `crates/anima-runtime/src/models.rs`. Changing the default must not rewrite catalog metadata or a character’s own display choice. The legacy `display-model.resolve` operation is not part of the native lookup.

`settings/chat-provider` is daemon-owned (`ChatProviderSettings` in
`crates/anima-core/src/settings.rs`, registered in
`crates/anima-daemon/src/core.rs`) and stores `{ activeProvider: string,
activeModel: string }` — the provider/model selection used by daemon
`chat.send`. Flutter's chat composer reads this section through
`settings.get('chat-provider')` and must not send the selection fields inside
`chat.send`. There is no `local:*` mirror of this section.

`presence.changed` / `status.changed` are daemon-published, transient wire
payloads (not persisted keys and no `local:*` mirror): `PresenceChangedData`
`{ subject, state, seq, ts_ms }` and secret-free `StatusChangedData`
`{ core_available, store_available, store_health, seq, ts_ms }` in
`crates/anima-channel/src/wire.rs` (`PresenceChangedData` and `StatusChangedData`
structs, registered in `type_collection()`). Flutter decodes them in
`apps/flutter/lib/daemon_client/protocol.dart:110,144`, registers typed hooks at
`daemon_client.dart:274,283`, and renders them through
`apps/flutter/lib/features/stage/presence_event_state.dart` + `presence_status_chip.dart`
(`airi-pntk`, `airi-rs74`). `core.status` remains the read-only health probe; no
client may fabricate these values when a frame is missing.

`discord.status` is likewise a wire-only reply, not a persisted key and with no
`local:*` mirror: `DiscordStatusReply` `{ running, hasToken }`
(`DiscordStatusReply` struct in `crates/anima-channel/src/wire.rs`, registered via
`.register::<DiscordStatusReply>()` in `type_collection()`) reports only
lifecycle state plus a bot-token presence bit — no token value and no config
echo. `CoreService::discord_status` (`crates/anima-daemon/src/core.rs`) builds
the projection; the status handler stays ungated because the reply is
secret-free (`"discord.status"` handler in `crates/anima-daemon/src/gateway.rs`), while `discord.start`
and `discord.stop` are registered through `gated()` (`"discord.start"` / `"discord.stop"` handlers in `crates/anima-daemon/src/gateway.rs`)
(`airi-ro6o`, commit `bbdf37fa`). The stored credential itself remains the
write-only `settings/discord` field inventoried in §4.7.

Keyset list cursors are also daemon-owned wire values, not persisted state:
`cards.list`/`sessions.list` return `{ updatedAt, rowId }` and `chat.history`
returns `{ createdAt, rowId }` (`crates/anima-daemon/src/gateway.rs:1608-1609` for `chat.history`,
`:1975` for `cards.list`, `:2204` for `sessions.list`; `list_cursor` at `:3292`). `ListPage.nextCursor` in
`apps/flutter/lib/daemon_client/daemon_client.dart:36-49,732-745` forwards them
verbatim; only older daemons without a cursor fall back to a numeric offset
(`airi-dib9`). `stmm.upsert` writes short-term summary rows via the gated
`gateway.rs:1652-1665`; Flutter's typed wrapper is at `daemon_client.dart:1003-1065`
(`airi-bmt5`), while the TS `local:memory/short-term/*` lane (§1.7) remains a
migration reference, not a daemon mirror.

The daemon's `settings` table (§4.22) is the only store for the 27 typed
sections registered in `settings_sections!` (plus the deliberately
unregistered `local-llm` type, §4.22); the `local:*` keys in §4 are the TS
reference lane, not mirrors.

### Mobile release notice packaging (airi-kji9)

Rune **Settings → About Anima → Third-party notices** embeds the repository's [distribution notice](../THIRD_PARTY_NOTICES.md) and [license texts](../LICENSES/) at build time. These are not profile data. Distribution of Cubism Core is not authorized by the presence of a notice.

The retained Flutter AAB/IPA also needs its own notices. The About tab in `apps/flutter/lib/legacy/about/` displays the notice path and opens individual license texts through `rootBundle`. The hidden Settings catalog record is not another route. `apps/flutter/pubspec.yaml` declares verbatim copies of the license texts and a Markdown copy with two links rebased. Use the [bundle refresh instructions](../apps/flutter/assets/notices/README.md); do not edit a bundled license independently.

---


## 1. IndexedDB — Structured Data (`local:*`) — RETIRED TS/Vue inventory (historical reference only)

> Sections 1–4 in this document describe the deleted TypeScript/Vue persistence layer. They are kept verbatim as migration history; the operative stores are daemon SQLite (above) and Flutter client-local files.

All keys in this namespace go through `storage.setItemRaw` / `storage.getItemRaw` and are automatically tracked by the sync engine's outbox.

### 1.1 AIRI Cards

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:airi-cards` |
| **Repo** | `packages/stage-ui/src/database/repos/` (direct `storage.setItemRaw` in store) |
| **Store** | `packages/stage-ui/src/stores/modules/airi-card.ts` — `useAiriCardStore` |
| **Type** | `[string, AiriCard][]` — array of `[cardId, card]` tuples |
| **Sync** | **Merged** — `mergeAiriCards()` with per-card `updatedAt`/`createdAt` timestamp LWW |
| **Size** | Medium (~600 KB max for large collections) |

```typescript
// File: packages/stage-ui/src/types/character.ts (Card base)
// File: packages/stage-ui/src/stores/modules/airi-card.ts (AiriCard/AiriExtension)

interface AiriCard extends Card {
  extensions: {
    airi: AiriExtension
  } & Card['extensions']
  updatedAt?: number
  createdAt?: number
}

interface AiriExtension {
  modules: {
    consciousness: { provider: string, model: string, moduleConfigs?: Record<string, any> }
    speech: { provider: string, model: string, voice_id: string, pitch?: number, rate?: number, ssml?: boolean, language?: string }
    vrm?: { source?: 'file' | 'url', file?: string, url?: string }
    live2d?: {
      source?: 'file' | 'url'
      file?: string
      url?: string
      activeExpressions?: Record<string, number>
      modelParameters?: Record<string, number>
      motionMappings?: Record<string, string> // @deprecated - Moved to DisplayModel
      hiddenMotions?: string[] // @deprecated - Moved to DisplayModel
    }
    displayModelId?: string
    activeBackgroundId?: string | null
    selectedModelId?: string // legacy
    active_expressions?: Record<string, number>
  }
  imageJournal?: { selfie: boolean }
  artistry?: {
    provider?: string
    model?: string
    promptPrefix?: string
    widgetInstruction?: string
    spawnMode?: 'bg' | 'widget' | 'inline' | 'bg_widget'
    options?: Record<string, any>
    autonomousEnabled?: boolean
    autonomousThreshold?: number
    autonomousTarget?: 'user' | 'assistant'
    autonomousMonitorEnabled?: boolean
    autonomousHistoryDepth?: number
  }
  generation?: CharacterGenerationConfig
  acting?: ActingConfig
  outfits?: AiriOutfit[]
  agents: { [key: string]: { prompt: string, enabled?: boolean } }
  heartbeats?: HeartbeatConfig
  dreamState?: DreamStateConfig
  shortTermMemory?: ShortTermMemoryConfig
  screenWatching?: ScreenWatchingConfig
  eventLedger?: EventLedgerConfig
  groundingEnabled?: boolean
  visual_assets?: Record<string, {
    description: string
    prompt?: string
    isBase?: boolean
    artistry?: { provider?: string, model?: string, options?: Record<string, any> }
    manifestation?: { modelId?: string, mood?: string, backgroundId?: string, active_expressions?: Record<string, number> }
    idleAnimations?: string[]
    speech?: { provider: string, model: string, voice_id: string }
  }>
  eternal_record?: { relational_milestones?: string[], lore_bits?: string[] }
  proactivity_metrics?: { ttsCount: number, sttCount: number, chatCount: number, totalTurns: number }
  active_concepts?: string[]
  active_state?: {
    displayModelId?: string
    activeBackgroundId?: string | null
    active_expressions?: Record<string, number>
  }
}

interface ActingConfig {
  modelExpressionPrompt: string
  speechExpressionPrompt: string
  speechMannerismPrompt: string
  stickerDirectivesPrompt?: string
  activeStickerIds?: string[]
  stickerWidgetsEnabled?: boolean
  idleAnimations?: string[]
}
```

The native Settings editors patch `extensions.airi` on flat documents or `data.extensions.airi` on wrapped cards. They do not create a second copy at the root.

- Emotion Calibration saves `acting.emotionCalibrationModelId` and `acting.modelExpressionPrompt`. An edited expression (`smile`, `blush`, `pout`, `surprise`, `wink` or `shy`) is mirrored in `emotionMappings` and `acting.emotionMappings`. Clearing a slot removes its entries. The calibration model is not the stage default.
- The Dream State edits only the chosen `dreamState` fields: `enabled` and `strictAfkGating` (booleans), `journalingThreshold` (`minimal`, `balanced`, `lush`), `maxSessionsPerDay` (1–24), `sessionTimeoutMinutes` (1–1440) and `minConversationTurns` (1–100). This does not start a scheduler. Chat consumes a pending `pendingDreamChips` / `pendingDreamTimestamp` pair only if it still matches the pair used in the turn.

### 1.1.2 Base Card properties (Character Card Spec V2/V3)

The root properties of the character card structure extend the base specification:

```typescript
// File: packages/ccc/src/define/card.ts

interface Card {
  name: string // Display/character name
  nickname?: string // Custom user-defined display nickname
  version: string // Character version (e.g. "1.0.0")
  greetings?: string[] // greetings[0] is first_mes, greetings.slice(1) is alternate_greetings
  notes?: string // Creator notes
  description?: string // Short summary descriptions
  personality?: string // Character traits and tags
  scenario?: string // Current circumstance and setting
  systemPrompt?: string // Core LLM system instructions / prompts
  tags?: string[] // Filter tags (anime, video-game, etc)
  messageExample?: Message[][] // Array of sample chat messages
}
```

### 1.2 Characters (Community Catalog)

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:characters` |
| **Repo** | `packages/stage-ui/src/database/repos/characters.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/characters.ts` — `useCharacterStore` |
| **Type** | `Character[]` |
| **Sync** | Full LWW replacement |
| **Size** | Small (~KB per character) |

```typescript
// File: packages/stage-ui/src/types/character.ts

interface Character {
  id: string
  version: number
  coverUrl: string
  avatarUrl: string
  creatorRole: string
  priceCredit: number
  likesCount: number
  bookmarksCount: number
  interactionsCount: number
  forksCount: number
  creatorId: string
  ownerId: string
  characterId: string
  createdAt: string
  updatedAt: string
  deletedAt: string | null
  capabilities: string[]
  avatarModels: { id: string, avatarType: string, url: string, coverUrl?: string }[]
  i18n: { language: string, title: string, description: string, tagline?: string }[]
  prompts: { promptId: string, text: string }[]
  likes: { userId: string, createdAt: string }[]
  bookmarks: { userId: string, createdAt: string }[]
}
```

### 1.3 Providers Configuration

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:providers` |
| **Repo** | `packages/stage-ui/src/database/repos/providers.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/provider-catalog.ts` |
| **Type** | `Record<string, ProviderCatalogProvider>` |
| **Sync** | Full LWW replacement |
| **Size** | Small (~KB) |

```typescript
// File: packages/stage-ui/src/database/repos/providers.repo.ts

interface ProviderCatalogProvider {
  id: string
  definitionId: string
  name: string
  config: Record<string, any>
  validated: boolean
  validationBypassed: boolean
  enabled?: boolean
  daemonKind?: string
}
```

`daemonKind` is TS-local reconciliation metadata cached from the `providers.list`
reply (`kind` field) for daemon rows without a local definition. It is not a
`local:providers` wire field: Flutter's provider screen reads `kind` directly
from `providers.list` and sends it on `providers.save`, so no Flutter model
change is needed (verified 2026-11-26; `providers.repo.ts:13`,
`provider-catalog.ts:65,162`, `crates/anima-channel/src/wire.rs:218-232`,
`apps/flutter/lib/features/providers/providers_screen.dart:21-27,189-252`).

### 1.4 Chat Sessions Index

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:chat/index/{userId}` |
| **Repo** | `packages/stage-ui/src/database/chat-sessions-storage.ts` |
| **Store** | `packages/stage-ui/src/stores/chat/session-store.ts` — `useChatSessionStore` |
| **Type** | `ChatSessionsIndex` |
| **Sync** | **Merged** — `mergeChatIndices()` with per-character, per-session timestamp LWW |
| **Size** | Small (~KB) |

```typescript
// File: packages/stage-ui/src/database/chat-sessions-storage.ts

interface ChatSessionsIndex {
  userId: string
  characters: Record<string, {
    activeSessionId: string
    sessions: Record<string, ChatSessionMeta>
  }>
}

interface ChatSessionMeta {
  sessionId: string
  userId: string
  characterId: string
  title?: string
  messageCount?: number
  universeId?: string
  napPeerId?: string
  createdAt: number
  updatedAt: number
}
```

`universeId` scopes a session to a conversation universe (`napchat` for the
autonomous nap-chat dialog sessions). `napPeerId` identifies the dialog peer
of a per-pair nap-chat session, so the session can be found without loading
its message payload. Both are absent for ordinary chat sessions.

### 1.5 Chat Session Records (Messages)

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:chat/sessions/{sessionId}` |
| **Repo** | `packages/stage-ui/src/database/chat-sessions-storage.ts` |
| **Store** | `packages/stage-ui/src/stores/chat/session-store.ts` |
| **Type** | `ChatSessionRecord` |
| **Sync** | **Merge + conflict detection** — messages merged by `id` dedup + `updatedAt`/`createdAt` LWW through `mergeArraysById()`. Safety heuristics guard against >5x contraction. Conflicts stored for manual resolution. |
| **Size** | Potentially large (full chat logs, thousands of messages) |

```typescript
interface ChatSessionRecord {
  meta: ChatSessionMeta
  messages: ChatHistoryItem[]
}

// File: packages/stage-ui/src/stores/chat/session-store.ts

interface ChatHistoryItem {
  id: string
  role: string
  content: string
  slices?: any[]
  tool_results?: any[]
  categorization?: string
  createdAt: number
}
```

Daemon-persisted user turns may carry `metadata.attachments`: an array of
`AttachmentDescriptor` (`mimeType`, base64 `data`, optional `fileName` / `url`)
written by `AppCore::append_user_turn_with_attachments`
(`crates/anima-core/src/lib.rs`, `crates/anima-core/src/chat.rs:388,434-437`,
`crates/anima-daemon/src/gateway.rs:1325`). Bounds are at most 4 descriptors,
128 KiB decoded each, 384 KiB total, with an image-MIME allowlist
(`gateway.rs:87-140`); `chat.history` strips only `attachments[].data` before
replying so the frame stays under 1 MiB (`gateway.rs:145-158`). Attachments are
stored on the **user turn only** — the assistant reply has no metadata field
(`chat.rs:2518-2561`, `airi-x46r.5`, closed, commit `db694b8d`). The TS
`ChatHistoryItem` above is the pre-attachment migration reference.

### 1.6 Long-Term Memory (Text Journal)

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:memory/text-journal/{userId}` |
| **Repo** | `packages/stage-ui/src/database/repos/text-journal.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/memory-text-journal.ts` — `useTextJournalStore` |
| **Type** | `TextJournalEntry[]` |
| **Sync** | **Merged** — `mergeArraysById()` with ID dedup + timestamp LWW |
| **Size** | Medium (accumulates over time) |

```typescript
// File: packages/stage-ui/src/database/repos/text-journal.repo.ts

interface TextJournalEntry {
  id: string
  userId: string
  characterId: string
  characterName: string
  title: string
  content: string
  source: 'tool' | 'chat' | 'proactivity' | 'user' | 'seed' | 'episode'
  type?: string
  stability: number
  difficulty: number
  elapsed_days: number
  scheduled_days: number
  last_review: number
  surprise?: number
  embedding?: number[]
  version?: number
  createdAt: number
  updatedAt: number
}
```

### 1.7 Short-Term Memory

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:memory/short-term/{userId}` |
| **Repo** | `packages/stage-ui/src/database/repos/short-term-memory.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/memory-short-term.ts` — `useShortTermMemoryStore` |
| **Type** | `ShortTermMemoryBlock[]` |
| **Sync** | **Merged** — `mergeArraysById()` with ID dedup + timestamp LWW |
| **Size** | Small-Medium (~365 daily blocks max) |

```typescript
// File: packages/stage-ui/src/database/repos/short-term-memory.repo.ts

interface ShortTermMemoryBlock {
  id: string
  userId: string
  characterId: string
  characterName: string
  date: string // YYYY-MM-DD
  source: 'automatic' | 'rebuilt'
  summary: string
  estimatedTokens: number
  messageCount: number
  sessionCount: number
  createdAt: number
  updatedAt: number
}
```

### 1.8 Lifetime Memory Artifacts

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:memory/lifetime/{characterId}` |
| **Repo** | `packages/stage-ui/src/database/repos/lifetime-memory.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/memory-lifetime.ts` — `useMemoryLifetimeStore` |
| **Type** | `LifetimeMemoryArtifact` |
| **Sync** | Full LWW |
| **Size** | Small-Medium (~1-7 KB distilled, ~7 KB base archive) |

```typescript
// File: packages/stage-ui/src/database/repos/lifetime-memory.repo.ts

interface LifetimeMemoryArtifact {
  id: string
  characterId: string
  version: number
  chunkSummaries: any[]
  baseArchive?: LifetimeArchive
  baseContent: string
  distillPass1Pack?: DistilledPack
  distilledContent: string
  sourceManifest: {
    rawTurnCount: number
    stmmBlockCount: number
    ltmmEntryCount: number
  }
  createdAt: number
  updatedAt: number
  metadata: {
    model: string
    totalElapsedMs: number
    chunkCount: number
    targetTokens?: number
  }
}

interface LifetimeArchive {
  relationship_summary: string
  recurring_preferences: string[]
  recurring_topics: string[]
  relationship_dynamics: string[]
  user_mannerisms: string[]
  meaningful_old_moments: string[]
  inside_jokes_or_motifs: string[]
  archive_notes: string[]
}

interface DistilledPack {
  relationship_core: string[]
  user_patterns: string[]
  shared_rituals: string[]
  stable_topics: string[]
  meaningful_old_moments: string[]
  inside_jokes_or_motifs: string[]
  compression_notes: string[]
}
```

### 1.9 Provisioning Sessions (Lifetime Memory Build State)

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:memory/provisioning-session/{characterId}` |
| **Repo** | `packages/stage-ui/src/database/repos/provisioning-session.repo.ts` |
| **Store** | `useMemoryLifetimeStore` (intermediate state) |
| **Type** | `ProvisioningSession` |
| **Sync** | Full LWW, temporary (cleared on completion) |
| **Size** | Small, temporary |

```typescript
interface ProvisioningSession {
  characterId: string
  phase: 'idle' | 'aggregating' | 'chunking' | 'synthesizing' | 'distill_pass_1' | 'distill_pass_2' | 'success'
  chunkSummaries: any[]
  baseArchive?: any
  baseContent?: string
  distillPass1Pack?: any
  sourceDocCount: number
  totalChunks: number
  completedChunks: number
  updatedAt: number
  targetTokens?: number
  contextLimitTokens?: number
}
```

### 1.9a Sync Lease / Tombstones

> **Disposition (sync lease):** ARCHIVE as client-runtime bookkeeping (no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `settings/sync/lease-{kind}-{holder}` — `kind` ∈ `reconcile` \| `outbox` |
| **File** | `packages/stage-ui/src/stores/sync-lease.ts` |
| **Type** | `{ holder: string, expiresAt: number }` (holder = nanoid) |
| **Description** | Cooperative election among stage windows sharing localStorage: the greatest live `holder` wins; loser skips the pass. TTL 300 s; expired entries are collected on read; `release()` removes only the writer's own key. Best-effort, not a mutex (no atomic CAS); bounding factor is the lease TTL. |
| **Sync** | **Never synced** (`settings/sync/` is excluded from the localStorage bridge) |

### 1.10 Echo Chips

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:memory/echo-chips/{userId}` |
| **Repo** | `packages/stage-ui/src/database/repos/echo-chips.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/echo-chips.ts` — `useEchoesStore` |
| **Type** | `EchoChip[]` |
| **Sync** | **Merged** — `mergeArraysById()` with ID dedup + timestamp LWW |
| **Size** | Small (2-5 word semantic bursts) |

```typescript
interface EchoChip {
  id: string
  userId: string
  characterId: string
  date: string // YYYY-MM-DD
  content: string // 2-5 word burst
  type: 'mood' | 'flavor' | 'journal_candidate'
  relevanceScore: number // 0-1
  evidenceIndices?: number[]
  createdAt: number
}
```

### 1.11 Director Notes

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:director/sessions/{sessionId}` |
| **Repo** | `packages/stage-ui/src/database/repos/director-notes.repo.ts` |
| **Store** | Director notes system (referenced by autonomy stores) |
| **Type** | `DirectorNote[]` |
| **Sync** | Full LWW, conflict-protected (critical key) |
| **Size** | Small |

```typescript
interface DirectorNote {
  id: string
  sessionId: string
  type: 'director-note'
  content: string
  intensity: number
  title?: string
  prompt?: string
  target?: 'user' | 'assistant'
  state: 'pending' | 'done'
  selected_concepts?: string[]
  scratchpad?: string
  createdAt: number
  isArchived?: boolean
}
```

### 1.12 Event Log (System Event Ledger)

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:event-log` |
| **Store** | `packages/stage-ui/src/stores/event-log.ts` — `useEventLogStore` |
| **Type** | `AiriSystemEvent[]` |
| **Sync** | **Not synced** (structured-data store lives in `unstorage` but no merge rule wired yet) |
| **Size** | Small-to-medium |

```typescript
// packages/stage-ui/src/stores/event-log.ts:8

interface AiriSystemEvent<T = Record<string, unknown>> {
  id: string
  timestamp: number
  type: string
  source: 'user' | 'system' | 'agent'
  payload?: T
  inspectable?: boolean
}
```

The event log is the read-mostly audit trail for chat-related state events. Entries are written by the chat store and consumed by the Event Ledger workspace view inside the chat window.

### 1.13 Sync Metadata — Timestamps

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:sync-metadata/timestamps/{keyWithoutPrefix}` |
| **File** | `packages/stage-ui/src/database/storage.ts` (written), `packages/stage-ui/src/stores/sync-engine.ts` (read) |
| **Type** | `number` — Unix ms timestamp |
| **Description** | Written on every `storage.setItemRaw`/`removeItem` to track the last modification time of each key |
| **Sync** | **Skipped** by the sync engine (internal metadata) |

### 1.13b Sync Metadata — Tombstones

> **Disposition:** ARCHIVE as client-runtime bookkeeping (no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

### 1.13c Sync Lease — cross-window election

> **Disposition:** ARCHIVE as client-runtime bookkeeping (no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:sync/tombstones` |
| **File** | `packages/stage-ui/src/stores/sync-tombstones.ts` |
| **Type** | `Record<fullMergeableKey, string[]>` — e.g. `{ 'local:memory/text-journal/default': ['id1'] }` |
| **Description** | Device-local bookkeeping: ids deleted via wired delete paths (memory text journal, short-term memory, chat sessions/messages/index). `mergeArraysById`, `mergeChatSessions`/`mergeChatMessagesById`, and `mergeChatIndices` drop tombstoned ids regardless of side, so deletions survive sync. FIFO cap of 1000 ids **per key** (no TTL — payloads carry no trustworthy delete timestamp); `mergeByIdLww` is the shared merge primitive. |
| **Sync** | **Skipped** (device-local bookkeeping; `enqueueSync` excludes it) |

### 1.14 Sync Metadata — Conflicts

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:sync-metadata/conflicts/{localKey}` |
| **File** | `packages/stage-ui/src/stores/sync-engine.ts` |
| **Type** | Object with conflict metadata |
| **Sync** | **Skipped** (internal metadata) |

```typescript
interface SyncConflict {
  key: string
  localTimestamp: number
  remoteTimestamp: number
  localSize: number
  remoteSize: number
  remoteRelPath: string
  conflictTime: number
  sessionDetails?: any
}
```

### 1.15 Sync Metadata — Deleted Backgrounds

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:sync-metadata/deleted-backgrounds/{backgroundId}` |
| **File** | `packages/stage-ui/src/stores/background.ts` (lines 313, 348) |
| **Type** | `number` — `Date.now()` |
| **Sync** | **Skipped** (internal metadata) |

### 1.16 Sync Metadata — Deleted Models

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:sync-metadata/deleted-models/{modelId}` |
| **File** | `packages/stage-ui/src/stores/display-models.ts` (line 687) |
| **Type** | `true` (boolean) |
| **Sync** | **Skipped** (internal metadata) |

### 1.17 localStorage Bridge (Synced Settings)

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:localstorage/{settingsKey}` |
| **File** | `packages/stage-ui/src/stores/sync-engine.ts` |
| **Type** | `{ value: string }` — wraps the raw localStorage value |
| **Description** | Selected localStorage keys are mirrored into IndexedDB so they can be synced across devices. Written by `dumpLocalStorageToIndexedDb()`, restored by `restoreLocalStorageFromIndexedDb()`. |
| **Exclusions** | `airi-cards`, `scene/backgrounds`, `airi_cc_*`, `settings/sync/*`, `settings/cloudflare/*` |
| **Sync** | Full LWW |

### 1.18 Peers Roster

> **Disposition:** ARCHIVE (TS-reference-only, no daemon port) — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Key** | `local:peers/roster` |
| **Repo** | `packages/stage-ui/src/database/repos/peers.repo.ts` |
| **Store** | `packages/stage-ui/src/stores/peers.ts` — `usePeersStore` |
| **Type** | `Peer[]` — the local peers roster (same-account devices + external friends) |
| **Sync** | Full LWW (whole-array replacement) |
| **Size** | Small (~KB) |

```typescript
// File: packages/stage-shared/src/peers.ts

type Peer = SameAccountDevice | ExternalFriend

interface BasePeer {
  id: string
  alias: string
  characterName: string
  relationship: 'same-account' | 'external-friend'
  trustState: 'pending' | 'trusted' | 'restricted' | 'blocked'
  lastSeenTimestamp: number
  endpoints: { cloudflareWorkerUrl?: string, libp2pMultiaddrs?: string[] }
}

// external-friend only
interface ExternalFriend extends BasePeer {
  relationship: 'external-friend'
  shareHandle: string
  allowedCapabilities: { canNapChat: boolean, canShareMemories: boolean, canStreamSensory: boolean, customPromptGuidance?: string }
  allowedCompanionIds?: string[]
}

// same-account only
interface SameAccountDevice extends BasePeer {
  relationship: 'same-account'
  machineId: string
  deviceType: 'desktop' | 'laptop' | 'pocket-mobile'
}
```

---

## 2. IndexedDB — Sync Outbox Queue (`outbox:*`)

### 2.1 Outbox Queue

| Attribute | Value |
| :--- | :--- |
| **Key** | `outbox:queue/{keyWithoutPrefix}` |
| **Mount** | `storage.mount('outbox', indexedDbDriver({ base: 'airi-sync-queue' }))` |
| **File** | `packages/stage-ui/src/database/storage.ts` (written), `sync-engine.ts` (processed) |
| **Type** | `SyncQueueEntry` |
| **Lifecycle** | Written on every local mutation, read/processed by `processOutbox()`, then deleted |
| **Size** | Tiny, ephemeral |

```typescript
interface SyncQueueEntry {
  key: string // e.g. "local:chat/sessions/abc123"
  action: 'upsert' | 'delete'
  timestamp: number
}
```

---

## 3. IndexedDB (localforage) — Binary/Blob Assets

This layer bypasses `unstorage` and writes directly to `localforage` (a separate IndexedDB instance). Because these keys are NOT tracked by the `storage` monkey-patch, **the sync engine reconciles them separately** via dedicated reconciliation functions (`reconcileBackgrounds()`, `reconcileModels()`).

### 3.1 Background Images

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/stores/background.ts` |
| **Key Pattern** | `bg-{nanoid}` (current), `builtin:{id}` (built-in), `image-journal-{nanoid}` (legacy, migrated) |
| **Type** | `BackgroundEntry` |
| **Sync** | Via `reconcileBackgrounds()` — metadata JSON + raw PNG under `assets/backgrounds/{id}.json` / `assets/backgrounds/{id}.png` |
| **Size** | Large (image binaries, MBs each) |

```typescript
// File: packages/stage-ui/src/stores/background.ts

interface BackgroundEntry {
  id: string
  type: 'builtin' | 'scene' | 'journal' | 'selfie'
  characterId: string | null
  title: string
  blob: Blob
  url?: string
  prompt?: string
  remixId?: string
  createdAt: number
}
```

There is also a second background store in `packages/stage-layouts/src/stores/background.ts` with key pattern `background-{id}` (`STORAGE_PREFIX = 'background-'`) for user-uploaded backgrounds.

#### Flutter client-local scene library parity

`apps/flutter/lib/features/stage/stage_scene_manager.dart` persists user-added
scenes in the application-support file `scenes.json` (`entries`, `activeId`,
`activeByCard`); it never writes daemon or IndexedDB state. This file is
client-local only: it is **not** a daemon vault archive domain (see
"Daemon vault archive domains" above) — `vault.archive.collect` with
`backgrounds` is rejected with `unsupported vault archive domain: backgrounds`. `load()` seeds the
same two `builtin:*` ids Vue defines in
`packages/stage-ui/src/stores/background.ts:33-44` when absent, materializing
visual JPEG exports of the Vue AVIF assets from
`apps/flutter/assets/backgrounds/*.jpg` (the bundled Flutter engine has no AVIF
codec) into the `builtins/` subdirectory. Removal and per-card activation are
local file operations; no daemon verb is involved.

### 3.1.2 Custom Voice Profiles (MOSS TTS Nano Local)

> **Disposition:** blobs stay client-local; metadata already daemon-backed — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/stores/providers.ts` |
| **Databases** | `localforage.createInstance({ name: 'moss-voice-profiles-metadata' })`, `localforage.createInstance({ name: 'voice-profile-blobs' })` |
| **Key Pattern** | `voice-profile-{timestamp}-{id}` |
| **Type** | `{ id: string, name: string, createdAt: number, sourceFilename: string, sha256: string }` + `Blob` (audio/wav reference file) |
| **Sync** | Via `reconcileVoiceProfiles()` — metadata JSON under `assets/voice-profiles/{id}.json`, raw audio under `assets/voice-profiles/{id}.wav` |
| **Size** | Medium (reference audio blobs, ~800 KB each) |

### 3.1.3 Custom Voice Profiles (Pocket TTS Local)

> **Disposition:** blobs stay client-local; metadata already daemon-backed — see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md).

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/composables/use-local-voice-clone.ts`, `packages/stage-ui/src/stores/providers/registry/speech.ts` |
| **Databases** | `localforage.createInstance({ name: 'pocket-voice-profiles-metadata' })`, `localforage.createInstance({ name: 'pocket-voice-profiles-blobs' })` |
| **Key Pattern** | `voice-profile-{timestamp}-{id}` |
| **Type** | `{ id: string, name: string, createdAt: number, provider: string, sourceFilename?: string, promptVoiceEmbedding?: PocketTtsVoiceEmbedding }` + `Blob` (audio/wav reference file) |
| **Sync** | Local IndexedDB storage; cloned waveforms dynamically resampled to 24kHz mono and encoded via Mimi |
| **Size** | Medium (reference audio blobs, ~800 KB each) |

### 3.2 Display Models (VRM / Live2D / Spine / MMD)

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/stores/display-models.ts` |
| **Key Pattern** | `display-model-{nanoid}` (file models), `{id}-textures` (MMD textures), keys by raw `{id}` (URL models) |
| **Type** | `DisplayModelFile` / `DisplayModelURL` |
| **Sync** | Via `reconcileModels()` — manifest at `assets/models/manifest.json`, binaries at `assets/models/{id}.bin`, textures at `assets/models/{id}-textures.json`, previews at `assets/models/{id}-preview.png` |
| **Size** | Very Large (model binaries, MBs-GBs each) |

```typescript
// File: packages/stage-ui/src/stores/display-models.ts

enum DisplayModelFormat {
  Live2dZip = 'live2d-zip',
  Live2dDirectory = 'live2d-directory',
  VRM = 'vrm',
  SpineZip = 'spine-zip',
  PMXZip = 'pmx-zip',
  PMXDirectory = 'pmx-directory',
  PMD = 'pmd',
}

interface DisplayModelFile {
  id: string
  format: DisplayModelFormat
  type: 'file'
  file: File
  name: string
  previewImage?: string
  importedAt: number
  nsfw?: boolean
  groups?: string[]
  tags?: string[]
  expressions?: string[]
  motions?: string[]
  emotionMappings?: Record<string, string>
  motionMappings?: Record<string, string>
  hiddenExpressions?: string[]
  hiddenMotions?: string[]
  favoriteExpressions?: string[]
}

interface DisplayModelURL {
  id: string
  format: DisplayModelFormat
  type: 'url'
  url: string
  name: string
  previewImage?: string
  importedAt: number
  nsfw?: boolean
  groups?: string[]
  tags?: string[]
  expressions?: string[]
  motions?: string[]
  emotionMappings?: Record<string, string>
  motionMappings?: Record<string, string>
  hiddenExpressions?: string[]
  hiddenMotions?: string[]
  favoriteExpressions?: string[]
}

type DisplayModel = DisplayModelFile | DisplayModelURL
```

### 3.3 Stickers

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui/src/stores/stickers.ts` |
| **Key Pattern** | `sticker-data-{id}` |
| **Type** | `Blob` (image binary) |
| **Sync** | **Not synced** via BYOS |
| **Size** | Medium (image files) |

```typescript
// File: packages/stage-ui/src/stores/stickers.ts

interface StickerMetadata {
  id: string
  label: string
  addedAt: number
  originalName: string
  mimeType: string
  characterId?: string
}

interface StickerPlacement {
  instanceId: string
  stickerId: string
  x: number
  y: number
  rotation: number
  scale: number
  createdAt: number
  expiresAt?: number
}
```

Metadata is stored per-card in `card.extensions.airi.stickers` (and globally in localStorage under `stickers/library-v2` for the standalone library); binary image blobs are persisted in localforage under `sticker-data-{id}`.

### 3.4 Custom VRM Animations

| Attribute | Value |
| :--- | :--- |
| **Store** | `packages/stage-ui-three/src/stores/custom-vrm-animations.ts` |
| **Key Pattern** | `custom-vrma-animation-{id}` |
| **Type** | `StoredCustomVrmAnimation` |
| **Sync** | **Not synced** via BYOS |
| **Size** | Medium (animation files) |

```typescript
// File: packages/stage-ui-three/src/stores/custom-vrm-animations.ts

interface StoredCustomVrmAnimation {
  id: string
  name: string
  description?: string
  blob: Blob
  importedAt: number
  duration?: number
  tags?: string[]
}
```

### 3.5 Retro Arcade Storage (Bundles, Savestates & Tuning Prompts)

| Attribute | Value |
| :--- | :--- |
| **Store** | `apps/stage-tamagotchi/src/renderer/components/chat/chat_arcade.vue` |
| **Databases** | `localforage.createInstance({ name: 'airi-arcade-cache', storeName: 'games' })`<br>`localforage.createInstance({ name: 'airi-arcade-savestates', storeName: 'states' })`<br>`localforage.createInstance({ name: 'airi-arcade-prompts', storeName: 'prompts' })` |
| **Key Pattern** | `{gameIdentifier}` (e.g. `msdos_SimCity_1989`, `CIVILIZATION_201902`, `custom_*`) |
| **Type** | `ArrayBuffer` (game bundles), `Uint8Array` (delta savestates), `string` (custom prompt addendum) |
| **Sync** | **Not synced** via BYOS (local offline preservation cache and per-device state) |
| **Size** | Medium to Large (game bundles: 1MB–30MB; savestates: 10KB–2MB; prompts: <5KB) |

---

## 4. localStorage — Settings, Preferences & UI State

### 4.1 General / App Settings

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/language` | `string` | `''` | `stores/settings/general.ts` |
| `settings/disable-transitions` | `boolean` | `true` | `stores/settings/general.ts` |
| `settings/use-page-specific-transitions` | `boolean` | `true` | `stores/settings/general.ts` |
| `settings/privacy/remote-sync-enabled` | `boolean` | `false` | `stores/settings/general.ts` |
| `settings/websocket/secure-enabled` | `boolean` | `false` | `stores/settings/general.ts` |
| `settings/stage-enabled` | `boolean` | `true` | `stores/settings/control-strip.ts` |
| `settings/chat-open` | `boolean` | `false` | `stores/settings/control-strip.ts` |
| `settings/caption-open` | `boolean` | `false` | `stores/settings/control-strip.ts` |
| `settings/allow-visible-on-all-workspaces` | `boolean` | `true` | `stores/settings/controls-island.ts` |
| `settings/always-on-top` | `boolean` | `true` | `stores/settings/controls-island.ts` |

### 4.2 Theme

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/theme/colors/hue` | `number` | `220.44` | `stores/settings/theme.ts` |
| `settings/theme/colors/hue-dynamic` | `boolean` | `false` | `stores/settings/theme.ts` |
| `settings/theme/colors/chroma-multiplier` | `number` | `1.0` | `stores/settings/theme.ts` |
| `settings/theme/background/gallery-options` | `Record<string, { id, blur }>` | — | `packages/stage-layouts/src/stores/background.ts` |
| `settings/theme/background/gallery-active` | `string` | — | `packages/stage-layouts/src/stores/background.ts` |

### 4.2b Global Faculty Defaults & Fallbacks

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/faculties/defaults` | `GlobalFacultyDefaultsState` | `FACTORY_SAFE_DEFAULTS` | `stores/faculty-defaults.ts` |

### 4.2c Chat provider selection (daemon-owned)

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/chat-provider/activeProvider` | `string` | `''` | `ChatProviderSettings` in `crates/anima-core/src/settings.rs` — daemon section `settings/chat-provider`, field `activeProvider`; Flutter editor `apps/flutter/lib/features/providers/providers_screen.dart` |
| `settings/chat-provider/activeModel` | `string` | `''` | `ChatProviderSettings` in `crates/anima-core/src/settings.rs` — daemon section `settings/chat-provider`, field `activeModel`; same Flutter editor |

Read via `settings.get('chat-provider')` and written via the gated
`settings.set` verb. Rationale (2026-11-26): daemon `chat.send` resolves the
selection from this section; `activeProvider`/`activeModel` are no longer chat
request fields.

### 4.3 Consciousness (LLM)

All three persisted keys below are now **daemon-backed** in one typed blob,
`settings/consciousness` (`ConsciousnessSettings` in
`crates/anima-core/src/settings.rs`; registered in
`crates/anima-daemon/src/core.rs`; Flutter editor in
`apps/flutter/lib/features/modules/modules_screen.dart`). No credentials are
stored in this section.

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/consciousness/active-provider` | `string` | `''` | `stores/modules/consciousness.ts` — daemon section `settings/consciousness`, field `activeProvider` |
| `settings/consciousness/active-model` | `string` | `''` | `stores/modules/consciousness.ts` — daemon section `settings/consciousness`, field `activeModel` |
| `settings/consciousness/active-custom-model` | `string` | `''` | `stores/modules/consciousness.ts` — daemon section `settings/consciousness`, field `activeCustomModel` |

Skipped (client-runtime only, not daemon settings): `expandedDescriptions`
and `modelSearchQuery` are plain refs that reset on reload.

### 4.4 Speech (TTS)

The keys below describe the historical web store. The Rust app uses one
profile-owned `settings/speech` section (`SpeechSettings`, camelCase fields).
Voice edits the existing `voiceProfiles` array, not a second profile database.
`activeProvider` and `voice` select playback. The separate `voiceProfileId`
in `settings/user-profile` is an identity reference; changing it does not
switch the active voice. Preserve unedited options and unknown fields in
storage without exposing them to the editor. Playground text is a draft,
not a setting or a reason to open a device.

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/speech/active-provider` | `string` | `'speech-noop'` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `activeProvider` |
| `settings/speech/active-model` | `string` | `''` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `activeModel` |
| `settings/speech/voice` | `string` | `''` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `voice` |
| `settings/speech/output-volume` | `number` | `1.0` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `outputVolume` |
| `settings/speech/enabled` | `boolean` | `true` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `enabled` |
| `settings/speech/pitch` | `number` | `0` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `pitch` |
| `settings/speech/rate` | `number` | `1` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `rate` |
| `settings/speech/ssml-enabled` | `boolean` | `false` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `ssmlEnabled` |
| `settings/speech/language` | `string` | `'en-US'` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `language` |
| `settings/speech/voice-profiles` | `VoiceProfile[]` | `[]` | `stores/modules/speech.ts` — daemon section `settings/speech`, field `voiceProfiles` (opaque JSON objects) |
| `settings/audio/output` | `string` | `''` | `stores/settings/audio-device.ts` — daemon section `settings/audio-device` |

```typescript
// File: packages/stage-ui/src/stores/providers/types.ts

interface VoiceProfile {
  id: string
  name: string
  baseProvider: string
  baseModel: string
  baseVoice: string
  effects: {
    pitch: number
    rate: number
    volume: number
    equalizer?: { bass: number, mid: number, treble: number }
    asmr: number
    radio: number
    robot: number
    reverb: number
    spatial: number
  }
  ust: {
    enabled: boolean
    mode: 'mute' | 'flatten' | 'custom'
    customStripChars: string
    stripEmojis: boolean
    stripSymbols: boolean
    tildeReplacement: string
    customReplacements: CustomReplacementRule[]
  }
}

interface CustomReplacementRule {
  id: string
  type: 'text' | 'regex'
  pattern: string
  replacement: string
  caseSensitive: boolean
  wholeWord: boolean
}
```

`ust.customReplacements` is an ordered rule list
(`packages/stage-ui/src/stores/providers/types.ts:173-180,229`); Flutter decodes
the same shape with bounded rules (32 rules, 128-char pattern, 4096-char input)
in `apps/flutter/lib/speech/ust_transform.dart:25-45,163` (`airi-f2xw`). It stays
inside the opaque `settings/speech.voiceProfiles` JSON — no daemon field was
added.

Flutter's speech audio cache is **retired** (w7383): the former pure Dart
mirror `apps/flutter/lib/speech/audio_cache.dart` (key builder
`createSpeechAudioCacheKey`, in-process LRU `SpeechAudioCache`, bounds
200 entries / 50 MB) was deleted in w7378 D2 with its exclusive tests. It
was client-local only — no `local:*` mirror and no daemon key ever existed
(`airi-rr2l`, commit `2b249cd3`). The surviving Rust `SpeechAudioCache` in
`crates/anima-speech/src/cache.rs` is a separate library type.

### 4.5 Hearing (STT)

The primary persisted keys below are now **daemon-backed** in one typed blob,
`settings/hearing` (`HearingSettings`, camelCase fields; enum literals `vad` /
`manual` and `dictation` / `voice-message`). Provider device maps stay opaque
JSON objects. Playground/runtime refs are not persisted.

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/hearing/active-provider` | `string` | `''` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `activeProvider` |
| `settings/hearing/active-model` | `string` | `''` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `activeModel` |
| `settings/hearing/active-custom-model` | `string` | `''` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `activeCustomModel` |
| `settings/hearing/auto-send-enabled` | `boolean` | `true` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `autoSendEnabled` |
| `settings/hearing/auto-send-delay` | `number` | `2000` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `autoSendDelay` |
| `settings/hearing/detection-mode` | `'vad' \| 'manual'` | `'vad'` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `detectionMode` |
| `settings/hearing/tap-to-talk` | `boolean` | `true` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `tapToTalk` |
| `settings/hearing/voice-input-mode` | `'dictation' \| 'voice-message'` | `'dictation'` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `voiceInputMode` |
| `settings/hearing/vad-threshold` | `number` | `0.6` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `vadThreshold` |
| `settings/hearing/speech-provider-settings` | `Record<string, { deviceId, sampleRate }>` | `{}` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `speechProviderSettings` (opaque JSON) |
| `settings/hearing/transcription-provider-settings` | `Record<string, { deviceId, sampleRate }>` | `{}` | `stores/modules/hearing-store.ts` — daemon section `settings/hearing`, field `transcriptionProviderSettings` (opaque JSON) |
| `settings/audio/input` | `string` | `''` | `stores/settings/audio-device.ts` — daemon section `settings/audio-device` |
| `settings/audio/input/enabled` | `boolean` | `false` | `stores/settings/audio-device.ts` — daemon section `settings/audio-device` |

Skipped as ephemeral/runtime state (no daemon field): `settings/audio/input/owner`
(`micOwner`) is a live mic-capture ownership marker cleared at store setup;
`pendingVoiceDraft`, `isTranscribing`, and the model list/search refs are
in-memory only.

### 4.6 Vision (VLM)

The persisted keys below are now **daemon-backed** in one typed blob,
`settings/vision` (`VisionSettings`, camelCase fields; enum literals `direct` /
`forward`). The long prompt defaults are reproduced verbatim from the Vue
store. Rune exposes only `activeAdvanced.temperature` for editing. The rest of
that object stays private and survives a temperature change. An invalid value
needs correction, not a write of the displayed default.

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/vision/strategy` | `'direct' \| 'forward'` | `'direct'` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `strategy` |
| `settings/vision/active-provider` | `string` | `''` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `activeProvider` |
| `settings/vision/active-model` | `string` | `''` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `activeModel` |
| `settings/vision/context-window` | `number` (images in context) | `1` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `contextWindow` |
| `settings/vision/active-advanced` | `Record<string, unknown>` | `{}` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `activeAdvanced` (opaque JSON) |
| `settings/vision/prompt-shim` | `string` | Vue `promptShimDirect` default | `stores/modules/vision.ts` — daemon section `settings/vision`, field `promptShim` |
| `settings/vision/prompt-shim-forward` | `string` | Vue `promptShimForward` default | `stores/modules/vision.ts` — daemon section `settings/vision`, field `promptShimForward` |
| `settings/vision/witness-enabled` | `boolean` | `false` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `witnessEnabled` |
| `settings/vision/witness-prompt` | `string` | Vue `witnessPrompt` default | `stores/modules/vision.ts` — daemon section `settings/vision`, field `witnessPrompt` |
| `settings/vision/respect-schedule` | `boolean` | `true` | `stores/modules/vision.ts` — daemon section `settings/vision`, field `respectSchedule` |
| `settings/vision/last-heartbeat` | `number` | `0` | `stores/modules/vision.ts` — **skipped**: ephemeral cross-window capture throttle, no daemon field |

Skipped as ephemeral/runtime state: `lastHeartbeat` (heartbeat cooldown),
`status`, `lastWitnessTime`, `lastWitnessAnalysis` and cached display
metadata are plain refs, not durable settings.

### 4.7 Discord

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/discord/enabled` | `boolean` | `false` | `stores/modules/discord.ts` |
| `settings/discord/token` | `string` | `''` | `stores/modules/discord.ts` |
| `settings/discord/executionMode` | `'local' \| 'remote'` | `'local'` | `stores/modules/discord.ts` |
| `settings/discord/ownerUsername` | `string` | `''` | `stores/modules/discord.ts` |
| `settings/discord/ownerUserId` | `string` | `''` | `stores/modules/discord.ts` |
| `settings/discord/cloudRelayInstances` | `Record<string, CloudRelayInstance>` | `{}` | `stores/modules/discord.ts` |
| `settings/discord/lastRegisteredVersion` | `number` | `0` | `stores/modules/discord.ts` |
| `settings/discord/chatMode` | `'followup' \| 'steer' \| 'collect'` | `'followup'` | `stores/modules/discord.ts` |
| `settings/discord/voiceMode` | `'puppet' \| 'voicenote' \| 'none'` | `'puppet'` | `stores/modules/discord.ts` |
| `settings/discord/voiceCall` | `'classic' \| 'gemini' \| 'off'` | `'off'` | `stores/modules/discord.ts` |
| `settings/discord/visionEnabled` | `boolean` | `true` | `stores/modules/discord.ts` |
| `settings/discord/dmsEnabled` | `boolean` | `false` | `stores/modules/discord.ts` |

The daemon also owns a typed `settings/discord` section (`DiscordSettings`,
`crates/anima-core/src/settings.rs:1876`, key at `:1930`, registered in the
`settings_sections!` `discord` entry (`DiscordSettings`) in `crates/anima-daemon/src/core.rs`;
reads at `gateway.rs:966` (Discord projection at `:986-992`) and
`core.rs:331-335,733-758`). It mirrors the typed fields above except
`cloudRelayInstances`, which stays client-local; camelCase names are used on the
daemon wire. `token` is **write-only**: no read reply contains it. The read
projection is `DiscordSettingsView` (`settings.rs:1943-1983`), which replaces the
secret with a wire-only boolean `hasToken` (serde `has_token`). A `settings.set`
PATCH that omits `token`, nulls it, or echoes the mask keeps the stored secret;
only an explicit new token rotates it (`core.rs:231-243`, test at `:1607`).
Commit `1bbe6942`, bead `airi-bav5` (closed). Token-free lifecycle verbs landed
in `bbdf37fa`, bead `airi-ro6o` (closed 2026-11-27); their wire-only
`DiscordStatusReply` is inventoried above. See
`docs/decision-token-safe-settings-projection.md`.

### 4.8 Artistry (Image Generation)

| Key | File |
| :--- | :--- |
| `artistry-provider` | `stores/modules/artistry.ts` |
| `artistry-model` | `stores/modules/artistry.ts` |
| `artistry-prompt-prefix` | `stores/modules/artistry.ts` |
| `artistry-provider-options` | `stores/modules/artistry.ts` |
| `artistry-comfyui-server-url` | `stores/modules/artistry.ts` |
| `artistry-comfyui-saved-workflows` | `stores/modules/artistry.ts` |
| `artistry-comfyui-active-workflow` | `stores/modules/artistry.ts` |
| `artistry-replicate-api-key` | `stores/modules/artistry.ts` |
| `artistry-replicate-default-model` | `stores/modules/artistry.ts` |
| `artistry-replicate-aspect-ratio` | `stores/modules/artistry.ts` |
| `artistry-replicate-inference-steps` | `stores/modules/artistry.ts` |
| `artistry-nanobanana-api-key` | `stores/modules/artistry.ts` |
| `artistry-nanobanana-model` | `stores/modules/artistry.ts` |
| `artistry-nanobanana-resolution` | `stores/modules/artistry.ts` |

### 4.9 Sync Engine

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/sync/enabled` | `boolean` | `false` | `stores/sync-engine.ts` |
| `settings/sync/interval` | `number` | `30` (min) | `stores/sync-engine.ts` |
| `settings/sync/conflict-strategy` | `'lww' \| 'remote-wins'` | `'lww'` | `stores/sync-engine.ts` |
| `settings/sync/active-provider` | `string` | `'local-fs'` | `stores/sync-engine.ts` |
| `settings/sync/fs-path` | `string` | OS-default | `stores/sync-engine.ts` |
| `settings/sync/s3-endpoint` | `string` | `''` | `stores/sync-engine.ts` |
| `settings/sync/s3-bucket` | `string` | `''` | `stores/sync-engine.ts` |
| `settings/sync/s3-region` | `string` | `'us-east-1'` | `stores/sync-engine.ts` |
| `settings/sync/s3-access-key-id` | `string` | `''` | `stores/sync-engine.ts` |
| `settings/sync/s3-secret-access-key` | `string` | `''` | `stores/sync-engine.ts` |
| `settings/sync/last-time` | `number` | `0` | `stores/sync-engine.ts` |
| `settings/sync/per-device-appearance` | `boolean` | `false` | `stores/sync-engine.ts` |

### 4.9.1 Cloudflare (Device-Local)

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/cloudflare/cfOAuthTokens` | `CloudflareOAuthTokens \| null` | `null` | `stores/modules/cloudflare.ts` |
| `settings/cloudflare/cfAccountId` | `string` | `''` | `stores/modules/cloudflare.ts` |
| `settings/cloudflare/cfApiToken` | `string` | `''` | `stores/modules/cloudflare.ts` |
| `settings/cloudflare/cfSubdomain` | `string` | `''` | `stores/modules/cloudflare.ts` |

### 4.10 Chat

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/chat/send-mode` | `'enter' \| 'ctrl-enter' \| 'double-enter'` | `'enter'` | `stores/settings/chat.ts` |
| `settings/chat/stream-idle-timeout-ms` | `number` | `600000` | `stores/settings/chat.ts` |
| `settings/chat/show-director-notes` | `boolean` | `true` | `stores/settings/chat.ts` |
| `settings/chat/combine-system-messages` | `boolean` | `false` | `stores/settings/chat.ts` |
| `settings/chat/suggest-mode` | `string` | — | `stores/settings/chat.ts` |
| `chat/messages/v2` | (chat history) | — | `stores/chat/constants.ts` |
| `chat/active-session` | `string` | — | `stores/chat/constants.ts` |
| `airi:chat:grounding-preview-expanded` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:left-panel-open` | `boolean` | — | `apps/stage-tamagotchi/.../pages/chat.vue` |
| `airi:chat:right-panel-open` | `boolean` | — | `apps/stage-tamagotchi/.../pages/chat.vue` |
| `airi:chat:media-collapsed` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:memories-collapsed` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:memories-preview-expanded` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:scratchpad-preview-expanded` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:topics-preview-expanded` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:rp-current-scene-collapsed` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:rp-media-collapsed` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `airi:chat:rp-memories-collapsed` | `boolean` | — | `apps/stage-tamagotchi/.../InteractiveArea.vue` |

#### Flutter client-local composer drafts

`apps/flutter/lib/features/chat/composer_draft_store.dart` persists unsent
composer text in the application-support file
`<getApplicationSupportDirectory()>/composer_drafts.json`, shaped
`{ "version": 1, "drafts": { "<sessionId>": "<text>", "": "<pre-session draft>" } }`.
Writes are debounced (200 ms) and atomic (`.tmp` sibling + rename); empty text
removes the entry, including on a committed send. This is **client-local only**:
no daemon verb, no IndexedDB/`local:*` mirror and no cross-window channel; a
missing platform channel degrades to an in-memory store.

### 4.11 Control Strip

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/control-strip/orientation` | `'vertical' \| 'horizontal'` | `'vertical'` | `stores/settings/control-strip.ts` |
| `settings/control-strip/stage-mode` | `'positionMode' \| 'dragMode' \| 'tactileMode' \| 'orbitMode'` | `'tactileMode'` | `stores/settings/control-strip.ts` |
| `settings/control-strip/advanced-positioning-open` | `boolean` | `false` | `stores/settings/control-strip.ts` |
| `settings/control-strip/background-tint` | `string` (hex) | `'#171717'` | `stores/settings/control-strip.ts` |
| `settings/control-strip/collapsed` | `boolean` | `false` | `stores/settings/control-strip.ts` |
| `settings/control-strip/selfie-include-bg` | `boolean` | `true` | `stores/settings/control-strip.ts` |
| `settings/control-strip/buttons` | `ControlStripButton[]` | default catalog | `stores/settings/control-strip.ts` |
| `settings/control-strip/buttons-version` | `string` | `'v5'` | `packages/stage-ui/src/stores/settings/control-strip.ts`; Rust canonical button catalog in `crates/anima-core/src/settings.rs` (`airi-zjkw`) |
| `settings/control-strip/docked-edge` | `'left' \| 'right' \| 'top' \| 'bottom'` | `'right'` | `stores/settings/control-strip.ts` |
| `settings/control-strip/position` | `{ x: number, y: number }` | `{ x: 20, y: 150 }` | `scenarios/layout/ControlStrip.vue` |
| `settings/control-strip/avatarFavoritesByChar` | `Record<string, string[]>` | `{}` | daemon-owned `ControlStripSettings.avatar_favorites_by_char` (`crates/anima-core/src/settings.rs:593,642`) — per-card avatar model ids, `global` key when no card is active |
| `settings/control-strip/voiceFavorites` | `string[]` | `[]` | daemon-owned `settings.rs:645` — `provider:voiceId` keys, oldest first, FIFO cap 3 |
| `settings/control-strip/characterFavoritesGlobal` | `string[]` | `[]` | daemon-owned `settings.rs:648` — globally favorited card ids, FIFO cap 3 |
| `settings/controls-island/icon-size` | `'auto' \| 'large' \| 'small'` | `'auto'` | `stores/settings/controls-island.ts` |
| `controls-island/fade-on-hover-enabled` | `boolean` | `false` | `stores/settings/controls-island.ts` |

### 4.12 Captions

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/captions/enabled` | `boolean` | `true` | `stores/settings/captions.ts` |
| `settings/captions/font-size` | `number` | `100` | `stores/settings/captions.ts` |
| `settings/captions/opacity` | `number` | `20` | `stores/settings/captions.ts` |
| `settings/captions/docking` | `CaptionDocking` | `'none'` | `stores/settings/captions.ts` |
| `settings/captions/follow-stage-visibility` | `boolean` | `true` | `stores/settings/captions.ts` |
| `settings/captions/follow-stage-position` | `boolean` | `true` | `stores/settings/captions.ts` |
| `settings/captions/layout-mode` | `CaptionLayoutMode` | `'single'` | `stores/settings/captions.ts` |
| `settings/captions/reset-trigger` | `number` | `0` | `stores/settings/captions.ts` |
| `settings/captions/head-tethered/enabled` | `boolean` | `false` | `stores/settings/captions.ts` |
| `settings/captions/head-tethered/offset` | `{ x: number, y: number }` | `{ x: 0, y: -15 }` | `stores/settings/captions.ts` |
| `settings/captions/head-tethered/follow-strength` | `number` | `100` | `stores/settings/captions.ts` |

All eleven keys are now carried by the daemon section `settings/captions`
(`CaptionsSettings` in `crates/anima-core/src/settings.rs`, registered in
`crates/anima-daemon/src/core.rs`), using camelCase field names on the wire and
`#[serde(default)]` for legacy blobs. The TS store still writes its flat
`localStorage` keys and has not migrated to the daemon bridge. Head-tethered
captions render as a floating PIXIRenderer panel pointing at the model head
(Live2D-only MVP); they are separate from the windowed caption flow, and their
rendering stays client-local pending native Live2D head tracking.

### 4.13 Live2D

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/live2d/disable-focus` | `boolean` | `false` | `stores/settings/live2d.ts` |
| `settings/live2d/follow-speed` | `number` | `0.5` | `stores/settings/live2d.ts` |
| `settings/live2d/idle-animation-enabled` | `boolean` | `true` | `stores/settings/live2d.ts` |
| `settings/live2d/auto-blink-enabled` | `boolean` | `true` | `stores/settings/live2d.ts` |
| `settings/live2d/force-auto-blink-enabled` | `boolean` | `false` | `stores/settings/live2d.ts` |
| `settings/live2d/shadow-enabled` | `boolean` | `true` | `stores/settings/live2d.ts` |
| `settings/live2d/max-fps` | `number` | `0` | `stores/settings/live2d.ts` |
| `settings/live2d/scale` | `number` | `1` | `stores/settings/live2d.ts` |

### 4.14 Spine

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/spine/premultiplied-alpha` | `boolean` | `true` | `stores/settings/spine.ts` |
| `settings/spine/default-mix` | `number` | `0.2` | `stores/settings/spine.ts` |
| `settings/spine/idle-enabled` | `boolean` | `true` | `stores/settings/spine.ts` |
| `settings/spine/max-fps` | `number` | `0` | `stores/settings/spine.ts` |
| `settings/spine/render-scale` | `number` | `1` | `stores/settings/spine.ts` |
| `settings/spine/scale` | `number` | `1` | `stores/settings/spine.ts` |

### 4.15 MMD

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/mmd/idle-enabled` | `boolean` | `true` | `stores/settings/mmd.ts` |
| `settings/mmd/render-scale` | `number` | `1` | `stores/settings/mmd.ts` |
| `settings/mmd/scale` | `number` | `1` | `stores/settings/mmd.ts` |
| `settings/mmd/rotationY` | `number` | `0` | `stores/settings/mmd.ts` |

### 4.16 Model Positioning

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/positioning/models` | `Record<string, PositionScale>` | `{}` | `stores/settings/positioning.ts` |

### 4.17 Stage (Three.js) Camera & Environment

Persisted Three.js scene state — camera rig, model transform, lighting, and skybox. Read/written by `packages/stage-ui-three/src/stores/model-store.ts` and components `ThreeScene.vue` / `VRMModel.vue`.

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `settings/stage-ui-three/cameraDistance` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/cameraFOV` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/camera-position` | `{x,y,z}` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/trackingMode` | `string` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/eyeHeight` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/followSpeed` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/modelSize` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/modelOffset` | `{x,y,z}` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/modelOrigin` | `{x,y,z}` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/modelRotationY` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/lookAtTarget` | `{x,y,z}` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/lastModelSrc` | `string` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/lastModelIdentity` | `string` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/renderScale` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/scale` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/multisampling` | `boolean` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/envEnabled` | `boolean` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/skyBoxUrl` | `string` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/skyBoxIntensity` | `number` | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/scenes/scene/ambient-light/*` | number/color | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/scenes/scene/directional-light/*` | number/color/vec | — | `stage-ui-three/src/stores/model-store.ts` |
| `settings/stage-ui-three/scenes/scene/hemisphere-light/*` | number/color | — | `stage-ui-three/src/stores/model-store.ts` |

### 4.18 Provider Credentials & State

| Key | Type | File |
| :--- | :--- | :--- |
| `settings/credentials/providers` | `Record<string, Record<string, unknown>>` | `stores/providers.ts` |
| `settings/providers/added` | `Record<string, boolean>` | `stores/providers.ts` |
| `settings/providers/runtime` | `Record<string, ProviderRuntimeState>` | `stores/providers.ts` |

Flutter has **no persisted mirror** of these TS provider rows. The former pure
Dart helper library `apps/flutter/lib/speech/provider_instance.dart`
(`providerInstancesStorageKey`, `primaryInstanceInfix`, `cleanInfix`,
`toStorageKey`, `normalizeInstance`, `healInstanceRows`, `listInstances`)
retired in w7378 D2 with its tests; instance shape now comes from the daemon
`providers.*` replies (`features/providers/providers_engine.dart`). It never
held storage writes, credentials proxy, HMAC mint, network or UI — not a
Flutter `local:*` key (`airi-bzu3`, commit `2b249cd3`).

### 4.19 Onboarding

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `onboarding/completed` | `boolean` | `false` | `stores/onboarding.ts` |
| `onboarding/skipped` | `boolean` | `false` | `stores/onboarding.ts` |
| `onboarding/v2-draft` | `OnboardingV2DraftState` | `{}` | `dialogs/onboarding/v2/draft-store.ts` |
| `onboarding/v2-state` | `{ stepId, path }` | `'welcome'` / `'new'` | `dialogs/onboarding/v2/onboarding-v2.vue` |
| `onboarding/v2-skipped` | `boolean` | `false` | `dialogs/onboarding/v2/onboarding-v2.vue` |
| `onboarding/v2-completed` | `boolean` | `false` | `dialogs/onboarding/v2/onboarding-v2.vue` |
| `onboarding/v3-draft` | `OnboardingV3DraftState` | store defaults | `components/scenarios/dialogs/onboarding/v3/stores/useOnboardingV3Draft.ts:227` (TS reference); daemon-backed via `settings.get/set('onboarding')`, storage key `settings/onboarding`, `OnboardingSettings::draft` (`crates/anima-core/src/settings.rs:2363`) — opaque JSON so wizard-owned fields round-trip; known credential fields are scrubbed in both directions (`airi-vcxy.2`) |
| `onboarding/v3-completed` | `boolean` | `false` | `stores/onboarding.ts:22` (TS reference); daemon-backed via the typed `settings/onboarding` section (`OnboardingSettings::completed`, `crates/anima-core/src/settings.rs:2366`), written atomically with the starter card by the gated daemon verb `onboarding.commit_starter` (`v3-completed=true`, `v3-skipped=false`, single SQLite transaction) |
| `onboarding/v3-skipped` | `boolean` | `false` | `stores/onboarding.ts:23` (TS reference); daemon-backed via `settings.get/set('onboarding')`, `OnboardingSettings::skipped` (`crates/anima-core/src/settings.rs:2369`) |
| `airi:onboarding:magic-wand-seen` | `boolean` | `false` | `apps/stage-tamagotchi/.../InteractiveArea.vue` |

Rune uses the existing profile section `settings/onboarding`. The draft records edited choices, not a copy of every displayed default. An absent profile field preserves the saved value; a deliberate clear or explicit choice of the default is an edit. A step change must not turn inherited voice, model or module defaults into overrides. Unknown extensions survive; credential fields do not belong in the draft. `Setup Later` saves dismissal without a card. Launch commits the starter card, preferences, active selection and completion flags together. An ignored write is a failure, not a completed setup.

A catalog choice stores `vesselDisplayModelId` and an opaque 64-character `vesselDisplayModelRevision` in `onboarding/v3-draft`. If the entry changes, select it again. Manual IDs, starter defaults and no-body choices have no revision. Optional numeric `ttsRate` (0.25–4) and `ttsPitch` (−20 to 20) become `rate` and `pitch` in `settings/speech` on Launch. Null and omitted tuning values leave saved settings unchanged. Listening checks never save microphone consent.

The TS keys above are historical; `onboarding/completed` and `onboarding/skipped` are not V3 flags. The remaining Flutter flow goes from `FirstRunGate` to `OnboardingFlow`. It uses `OnboardingDraftStore.markSkipped` for dismissal and `StarterCardCommit.commit()` for the gated `onboarding.commit_starter` call, not a separate completion write.

### 4.20 Dating Sim / Producer

| Key | Type | Default | File |
| :--- | :--- | :--- | :--- |
| `airi:producer:context-depth` | `number` | `6` | `stores/dating-sim.ts` |
| `airi:producer:auto-send` | `boolean` | — | `composables/use-producer.ts` |
| `airi:producer:auto-play-all` | `boolean` | — | `composables/use-producer.ts` |
| `airi:producer:short-replies` | `boolean` | — | `composables/use-producer.ts` |
| `airi:producer:cache-aligned` | `boolean` | `true` | `composables/use-producer.ts` |
| `airi:producer:cache-aligned-migrated-v1` | `string` | `'true'` | `composables/use-producer.ts` |
| `airi:producer:suggestion-count` | `number` | — | `composables/use-producer.ts` |
| `airi:producer:system-prompt-template:{cardId}` | `string` | — | `composables/use-producer.ts` |
| `airi:dating-sim:game-mode` | `'open_ended' \| 'goal_driven'` | `'goal_driven'` | `stores/dating-sim.ts` |
| `airi:dating-sim:show-choice-weights` | `boolean` | `false` | `stores/dating-sim.ts` |
| `airi:dating-sim:max-score` | `number` | `15` | `stores/dating-sim.ts` |
| `airi:dating-sim:max-turns-temp` | `number` | `18` | `stores/dating-sim.ts` |
| `airi:dating-sim:scenery-route` | `'background' \| 'widget' \| 'bg_widget' \| 'inherit'` | `'inherit'` | `stores/dating-sim.ts` |

### 4.21 Other localStorage Keys

| Key | Type | File |
| :--- | :--- | :--- |
| `airi-card-active-id` | `string` (default `'default'`) | `stores/modules/airi-card.ts` |
| `airi-card/is-model-sync-prevented` | `boolean` | `stores/modules/airi-card.ts` |
| `stickers/library-v2` | `StickerMetadata[]` | `stores/stickers.ts` |
| `stickers/standalone-mode` | `boolean` | `stores/stickers.ts` |
| `settings/stage/view-controls-enabled` | `boolean` | `stores/settings/stage-model.ts` |
| `settings/stage/gunslinger-stance` | `'off' \| 'cat' \| 'blk' \| 'gray'` | `stores/settings/stage-model.ts` |
| `settings/mcp/server-cmd` | `string` | `stores/mcp.ts` |
| `settings/mcp/server-args` | `string` | `stores/mcp.ts` |
| `mcp/connected` | `boolean` | `stores/mcp.ts` |
| `settings/backup/enabled` | `boolean` | `stores/backup.ts` |
| `settings/backup/path` | `string` | `stores/backup.ts` |
| `settings/backup/last-time` | `number` | `stores/backup.ts` |
| `settings/server-channel/hostname` | `string` (mirror of daemon `hostname`; fallback `127.0.0.1`) | `apps/stage-tamagotchi/src/renderer/stores/settings/server-channel.ts` |
| `settings/server-channel/auth-token` | `string` (mirror of daemon `authToken`) | `apps/stage-tamagotchi/src/renderer/stores/settings/server-channel.ts` |
| `settings/connection/websocket-url` | `string` (empty = derive from gateway settings via `resolveWebSocketUrl`; non-empty wins verbatim. Resolution: override → `ws(s)://` + `settings/server-channel/tls-enabled`/`port` → `ws://localhost:6121/ws`. Stage-web has no daemon, so this is the only way to point it at a gateway.) | `packages/stage-ui/src/stores/mods/api/channel-server.ts`, `packages/stage-pages/.../ConnectionSettings.vue` |
| `settings/server-channel/tls-enabled` | `'true' \| 'false'` (mirror of daemon `tlsEnabled`; written by the Tamagotchi daemon-Get watcher) | `apps/stage-tamagotchi/src/renderer/stores/settings/server-channel.ts` |
| `settings/server-channel/port` | `string` (mirror of daemon `port`; empty = default) | `apps/stage-tamagotchi/src/renderer/stores/settings/server-channel.ts` |
| `settings/connection/auth-token` | `string` | `packages/stage-pages/.../ConnectionSettings.vue` |
| `settings/connection/hf-token` | `string` | `packages/stage-pages/.../ConnectionSettings.vue` |
| `settings/gemini/voice-tokens` | `number` (all-time Gemini Live Bidi tokens) | `stores/modules/live-session.ts` |
| `settings/gemini/inference-tokens` | `number` (all-time inference tokens, full context + output) | `stores/modules/live-session.ts` |
| `settings/gemini/inference-prompt-tokens` | `number` (all-time inference prompt/input tokens) | `stores/modules/live-session.ts` |
| `settings/gemini/inference-completion-tokens` | `number` (all-time inference completion/output tokens) | `stores/modules/live-session.ts` |
| `settings/system-one/active-provider` | `string` (default `'openrouter-ai'`) | `stores/modules/system-one.ts` |
| `settings/system-one/active-model` | `string` (default `'typesafe/jev-1.13'`) | `stores/modules/system-one.ts` |
| `settings/system-one/tokens-cloud` | `number` (all-time System 1 cloud tokens: OpenRouter / TypeSafe) | `stores/modules/system-one.ts` |
| `settings/system-one/tokens-local` | `number` (all-time System 1 local tokens: Laya) | `stores/modules/system-one.ts` |
| `settings/system-one/decisions-count` | `number` (all-time System 1 decisions executed) | `stores/modules/system-one.ts` |
| `airi:context-width-map` | `string` (JSON) | `packages/stage-pages/.../CardCreationTabGeneration.vue` |
| `airi-chatbox-draft` | `string` | `apps/stage-tamagotchi/.../InteractiveArea.vue` |
| `settings/system/update-checker` | `DesktopUpdateCache` (JSON string) | `packages/stage-pages/.../use-desktop-release-checker.ts` |
| `vhack_gemini_api_key` | `string` | `stores/vhack.ts` |
| `vhack_gemini_model` | `string` | `stores/vhack.ts` |
| `vhack_gemini_res` | `string` | `stores/vhack.ts` |
| `lhack_gemini_api_key` | `string` | `stores/lhack.ts` |
| `lhack_gemini_model` | `string` | `stores/lhack.ts` |
| `lhack_gemini_res` | `string` | `stores/lhack.ts` |
| `airi_cc_{sha256hash}` | `string` (JSON, cached color data) | `libs/character-media-resolver.ts` |
| `airi:debug` | `'1'` (string flag) | `stores/providers/helpers.ts` |
| `local:peers/device-keypair` | `{ publicKeyHex, privateKeyJwk, createdAt }` (JSON string); **Disposition (device keypair):** ARCHIVE (TS-reference-only, no daemon port), see [`decision-indexeddb-memory-disposition.md`](./decision-indexeddb-memory-disposition.md) | `packages/stage-ui/src/composables/use-peer-embassy.ts` |

The daemon also owns a typed `settings/mcp` section keyed by server name
(`McpSettings = HashMap<String, McpServerSettings>` at
`crates/anima-core/src/settings.rs:1839`, registered in the `settings_sections!`
`mcp` entry in `crates/anima-daemon/src/core.rs`; verbs `mcp.config.get`/`.set` at
`crates/anima-daemon/src/gateway.rs:2528-2548`). Each server carries `transport`
(`stdio` default or `http`), `command`, `cwd`, `url`, `args`, `env`, `headers`,
`token` and `enabled`. `env`, `headers` and credential-shaped fields including
`token` are masked by `mcp.config.get` (`core.rs:29-84,831-842`), and a
mask-echo or omitted-secret PATCH preserves the stored value (`core.rs:150-231`).
The `settings/mcp/server-*` and `mcp/connected` rows above are the TS
localStorage behaviour reference, not the daemon section.

### 4.22 Daemon settings sections (`settings/*`, typed)

27 of the sections below are registered in `settings_sections!`
(`crates/anima-daemon/src/core.rs`) and defined in
`crates/anima-core/src/settings.rs` (except `voices` and `model-favorites`,
daemon-local types in `crates/anima-daemon/src/core.rs`). The remaining row,
`settings/local-llm`, is typed in `crates/anima-core/src/settings.rs` but
deliberately **not** registered there: the daemon builds without anima-core's
`local-llm` feature, and `settings.get` / `settings.set("local-llm")` then
fails closed as an unknown section (comment above the `settings_sections!`
list in `crates/anima-daemon/src/core.rs`). The table therefore lists 28 rows:
the 27 registered sections plus that unregistered type. They live in the daemon `settings` table
(“Daemon-owned SQLite” above) under `settings/<name>`; there is **no** `local:*` mirror. Reads go
through `settings.get`, writes through the gated `settings.set`, which is a
recursive PATCH: a client that sends one field cannot wipe its siblings, and
undeclared keys already in the stored blob are re-injected after the typed
round-trip. Wire field names are camelCase (`#[serde(rename_all = "camelCase")]`).

| Section key | Type | Shape (wire field names) | Default | Flutter editor |
| :--- | :--- | :--- | :--- | :--- |
| `settings/general` | `GeneralSettings` | `language`, `disableTransitions`, `usePageSpecificTransitions`, `remoteSyncEnabled`, `websocketSecureEnabled`, `autostart` | `''`, `true`, `true`, `false`, `false`, `false` | `settings_screen.dart:52` (enum `general`), read/write at `:243`, `:456` |
| `settings/chat` | `ChatSettings` | `sendMode` (`enter` \| `ctrl-enter` \| `double-enter`), `suggestMode` (same choices plus `disabled`), `streamIdleTimeoutMs` | `enter`, `double-enter`, `600000` | Rune: Chat preferences and the composer. Flutter comparison: `legacy/settings/chat_values.dart` and `chat_composer_controller.dart`. |
| `settings/theme` | `ThemeSettings` | `hue`, `hueDynamic`, `chromaMultiplier`, `dark` | `220.44`, `false`, `1.0`, `true` | `settings_screen.dart:53` (enum `theme`), read/write at `:243`, `:456`; startup read `app.dart:94` |
| `settings/control-strip` | `ControlStripSettings` | `orientation`, `stageMode`, `advancedPositioningOpen`, `stageEnabled`, `chatOpen`, `captionOpen`, `backgroundTint`, `collapsed`, `selfieIncludeBg`, `dockedEdge`, `position`, `buttons`, `buttonsVersion`, `enabledButtons`, `avatarFavoritesByChar`, `voiceFavorites`, `characterFavoritesGlobal` | see `Default for ControlStripSettings` | `settings_screen.dart:57` (enum `controlStrip`), read/write at `:243`, `:456` |
| `settings/cards` | `CardsSettings` | `activeCardId` (`''` = none) | `''` | Rune uses this ID for character preferences. Flutter comparison: `navigation_shell.dart` and `legacy/settings/memory_signals_screen.dart`. |
| `settings/stage-model` | `StageModelSettings` | `modelId`, `catalog` (`CatalogDescriptor[]`) | `''`, `[]` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor` in `apps/flutter/lib/features/settings/`, `_kSectionKeys` includes `stage-model`; mounted from `settings_screen.dart`'s `area-models` node); ids also resolve through `display-model.resolve` |
| `settings/captions` | `CaptionsSettings` | `enabled`, `fontSize`, `opacity`, `docking` (`top` \| `bottom` \| `head` \| `none`), `followStageVisibility`, `followStagePosition`, `layoutMode`, `resetTrigger`, `headTetheredCaptionEnabled`, `headTetheredCaptionOffset`, `headTetheredCaptionFollowStrength` | see `Default for CaptionsSettings` | Rune: `apps/anima/src/stage/caption_settings.rs`. Flutter: `settings_screen.dart` and `stage_screen.dart`, with editor, values and bar in `apps/flutter/lib/legacy/captions/`. |
| `settings/stage-window` | `StageWindowSettings` | `visible` | `true` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor`, `_kSectionKeys` includes `stage-window`; mounted from `settings_screen.dart`'s `area-models` node) |
| `settings/positioning` | `PositioningSettings` | `models: Record<modelId, { x, y, scale }>` | `{}` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor`, `_kSectionKeys` includes `positioning`) |
| `settings/spine` | `SpineSettings` | `maxFps`, `renderScale`, `mixDuration`, `animationSpeed`, `idleAnimationEnabled`, `scalePos` | `0`, `1.0`, `0.2`, `1.0`, `true`, `{0,0,1}` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor`, `_kSectionKeys` includes `spine`) |
| `settings/mmd` | `MmdSettings` | `mmdIdleAnimationEnabled`, `mmdRenderScale` | `true`, `1.0` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor`, `_kSectionKeys` includes `mmd`) |
| `settings/live2d` | `Live2dSettings` | `live2dDisableFocus`, `live2dFollowSpeed`, `live2dIdleAnimationEnabled`, `live2dAutoBlinkEnabled`, `live2dForceAutoBlinkEnabled`, `live2dShadowEnabled`, `live2dMaxFps` | `false`, `0.5`, `true`, `true`, `false`, `true`, `0` | `avatar_model_settings_editor.dart` (`AvatarModelSettingsEditor`, `_kSectionKeys` includes `live2d`) |
| `settings/audio-device` | `AudioDeviceSettings` | `selectedInputDevice`, `selectedOutputDevice`, `inputEnabled` | `''`, `''`, `false` | `modules_screen.dart:62` (section `audio-device`); `audio_llm_settings_screen.dart:72,73`, write at `:133` |
| `settings/user-profile` | `UserProfileSettings` | `name`, `description`, `prompt`, `voiceProfileId` | `"Richy"`, seeded description, `''`, `''` | `settings_screen.dart` owns the section and pending writes. The retained fields and validation are under `apps/flutter/lib/legacy/user_profile/`. Rune edits the section in `apps/anima/src/settings/profile.rs`. |
| `settings/local-llm` | `LocalLlmSettings` | `modelPath`, `contextSize`, `temperature`, `maxTokens`, `gpuLayers` | `''`, `2048`, `0.8`, `512`, `0` | `modules_screen.dart` (section `local-llm`) and `audio_llm_settings_screen.dart` (section `local-llm`) exist as Flutter surfaces, but the section is **not registered** in `settings_sections!` (see intro above), so daemon `settings.get` / `settings.set("local-llm")` fails closed as unknown in builds without anima-core's `local-llm` feature |
| `settings/consciousness` | `ConsciousnessSettings` | `activeProvider`, `activeModel`, `activeCustomModel` | `''` ×3 | `modules_screen.dart:108` (section `consciousness`, §4.3); `audio_llm_settings_screen.dart:72,73`, write at `:133` |
| `settings/chat-provider` | `ChatProviderSettings` | `activeProvider`, `activeModel` | `''` ×2 | `providers_screen.dart:91` (section `chat-provider`), write at `:314`; read `chat_composer_controller.dart:338` (§4.2c) |
| `settings/speech` | `SpeechSettings` | primary TTS keys + opaque `voiceProfiles` | see `Default for SpeechSettings` | `modules_screen.dart:126` (section `speech`, §4.4); startup read `main.dart:160` |
| `settings/hearing` | `HearingSettings` | STT keys + `speechProviderSettings` / `transcriptionProviderSettings` | see `Default for HearingSettings` | `modules_screen.dart:152` (section `hearing`, §4.5) |
| `settings/vision` | `VisionSettings` | `strategy`, provider/model keys, witness/schedule flags | see `Default for VisionSettings` | `modules_screen.dart:195` (section `vision`, §4.6) |
| `settings/mcp` | `McpSettings` = `Record<name, McpServerSettings>` | `transport`, `command`, `cwd`, `url`, `args`, `env`, `headers`, `token`, `enabled` | `{}` | read/write console `mcp_config_screen.dart` (`McpConfigScreen` over `mcp.config.get` / `mcp.status` / `mcp.list_servers` / `mcp.tools_list`; its `_McpEditDialog` writes through the gated `mcp.config.set` via `DaemonClient.mcpConfigSet`) (§4.21) |
| `settings/discord` | `DiscordSettings` | token + `hasToken` (read-only bit) | see `Default for DiscordSettings` | `modules_screen.dart:1029` (read), write at `:1075`; `discord_settings_patch.dart:3` (§4.7) |
| `settings/onboarding` | `OnboardingSettings` | `draft` (opaque JSON), `completed`, `skipped` | `{}`, `false`, `false` | `draft_store.dart` (`onboardingSettingsSection = 'onboarding'` at `:17`; `OnboardingDraftStore.load` reads at `:313`, `save` PATCHes the draft at `:327`, `markSkipped` at `:331`); `first_run_gate.dart:36` (`FirstRunGate.decide()` reads the flags) gates `app.dart:115` (`OnboardingFlow`); Flutter runs `StarterCardCommit.commit()` (`apps/flutter/lib/legacy/onboarding/use_starter_card_commit.dart`), which calls only the gated daemon verb `onboarding.commit_starter`: one SQLite transaction creates the starter card and writes `onboarding/v3-completed=true` / `onboarding/v3-skipped=false` (§4.19) |
| `settings/dating-sim` | `DatingSimSettings` | `intimacyGating`, `autoTicks`, `branchingChoices`, `lightningRounds`, `inlineCaption`, `contextDepth`, `gameMode`, `showChoiceWeights`, `maxScore`, `maxTurns`, `sceneryRoute` | `true`, `true`, `true`, `false`, `true`, `6`, `goal_driven`, `false`, `15`, `18`, `inherit` | no editor — daemon-only (`DatingSimSettings` in `crates/anima-core/src/settings.rs`; the Flutter dating screen uses the `dating_sim.*` state verbs, not this section) |
| `settings/voices` | `VoiceDesignsSettings` (daemon-local, `crates/anima-daemon/src/core.rs`) | `designs: Record<providerId, opaque JSON[]>` | `{}` | no generic settings editor — reached through the `providers.voices` / voice-design verbs (`providers_engine.dart`) |
| `settings/model-favorites` | `ModelFavoritesSettings` (daemon-local, `crates/anima-daemon/src/core.rs`) | `favorites` (opaque JSON records), `deletedKeys` | `[]`, `[]` | `providers_screen.dart` (`_favoritesSection = 'model-favorites'`, via `settings.get` / `settings.set`) |
| `settings/factorio` | `FactorioSettings` | `enabled`, `serverAddress`, `serverPort`, `username` | `false`, `''`, `34197`, `''` | `modules_screen.dart` (section `factorio`) |
| `settings/twitter` | `TwitterSettings` | `enabled` + write-only `apiKey`, `apiSecret`, `accessToken`, `accessTokenSecret` | `false`, `''` ×4 | `modules_screen.dart` (token-safe `twitter` editor: `settings.get` returns the secret-free `has*` view, writes go through `settings.set`) |

Every section key above is the literal `KEY` of its type (`crates/anima-core/src/settings.rs`,
except `voices` and `model-favorites`, whose daemon-local types live in
`crates/anima-daemon/src/core.rs`), and the 27 registered names are exactly the
`settings_sections!` list in `crates/anima-daemon/src/core.rs`; `local-llm` is the
sole row in this table not in that list. No key in this table is invented: each is
copied from the `KEY` constant of the type in the Type column.

The Flutter editor column above is the whole-row verdict, and every cell carries either a
caller or an explicit `no editor` reason. The six companion-avatar sections
(`settings/stage-model`, `settings/live2d`, `settings/spine`, `settings/mmd`,
`settings/positioning`, `settings/stage-window`) are edited by
`AvatarModelSettingsEditor` (`avatar_model_settings_editor.dart`, mounted from
`settings_screen.dart`'s `area-models` node), and `settings/mcp` is a read/write
console over `mcp.config.get` / `mcp.status` with writes through `mcp.config.set`.
The section with no Flutter settings editor is
`settings/dating-sim` (daemon-only); `settings/voices` has
no generic settings editor but is reached through the `providers.voices` /
voice-design verbs, and `local-llm` has Flutter surfaces but its daemon section is
unregistered (see intro). Per-section detail is in the §4.x subsections
cross-referenced above. `settings.cards` and `settings.stage-model` are
additionally read by the shell for the active card and model restore.

### 4.23 Daemon storage schemas — `sessions` / `stmm`

The `local:*` rows in §1.4 / §1.5 (chat sessions) and §1.7 (short-term memory) are the
TypeScript reference lane. The daemon persists the same two concepts in its own SQLite file
under different table names, and there is **no** `local:*` mirror of either table.

| Attribute | Value |
| :--- | :--- |
| **Table** | `sessions` (schema v1) |
| **Shape** | `id text primary key, title text not null default '', created_at int, updated_at int, metadata text not null default '{}'` (`create table` at `crates/anima-store/src/lib.rs:102-108`) |
| **Repository** | `anima_store::SessionRepo` (`crates/anima-store/src/lib.rs`, `StoredSession`) |
| **Metadata** | Opaque JSON: universe id, fork lineage and retag keys; the daemon never interprets it |
| **Verbs** | `sessions.list` / `.export` / `.import` / `.fork` / `.activate` / `.universe.set` / `.delete` (`crates/anima-daemon/src/gateway.rs`), all keyset-paged by `{ updatedAt, rowId }` |
| **Sync** | None — daemon-owned local state |
| **Size** | Small (one row per session) |

| Attribute | Value |
| :--- | :--- |
| **Table** | `summaries` (schema v2) — the STMM daily blocks |
| **Shape** | `id text primary key, day text not null, content text not null, source_session_ids text not null default '[]', token_estimate int not null default 0, created_at int` + index `idx_summaries_day` (`create table` at `crates/anima-store/src/lib.rs:125-133`) |
| **Repository** | `anima_store::SummaryRepo` (`crates/anima-store/src/lib.rs`, `StoredSummary`) |
| **Grain** | One row per summarization run, keyed by a local `YYYY-MM-DD` `day` |
| **Verbs** | Written by the gated `stmm.upsert` (100-block cap), read by `stmm.list`, rebuilt by `stmm.rebuild`, dropped by `stmm.delete` (`crates/anima-daemon/src/gateway.rs`) |
| **Sync** | None — daemon-owned local state |
| **Size** | Small-Medium (~365 daily blocks max) |

The daemon `sessions` row is the session index plus its metadata; the turn payloads live in the
`messages` table (`crates/anima-store/src/lib.rs:109-118`, `session_id` foreign key with
`on delete cascade`), which is the third daemon table in this group and is inventoried with the
daemon-owned SQLite tables above. None of the three is reachable from the `local:*` sync engine:
the TS `local:chat/sessions/*` + `local:chat/index/*` pair (§1.4, §1.5) remains the migration
reference, and `stmm.upsert` writes only the `summaries` table
(`crates/anima-daemon/src/gateway.rs`).

---

## 5. IndexedDB — Search Index (Separate DB)

| Attribute | Value |
| :--- | :--- |
| **Key** | `snapshot` |
| **Database** | `airi-search-index` (separate IndexedDB instance, not `unstorage`) |
| **File** | `packages/stage-ui/src/libs/search/layered-memory.ts` |
| **Type** | Search index snapshot |
| **Sync** | **Not synced** |
| **Size** | Varies |

This is a local-only search index for memory retrieval and is rebuilt on each device independently.

---

## 6. Sync Engine — Merge Strategies

All sync logic lives in `packages/stage-ui/src/stores/sync-engine.ts`.

### Strategy Types

| Strategy | Behavior |
| :--- | :--- |
| `'lww'` | Last-Writer-Wins — compares `mtime` timestamps |
| `'remote-wins'` | Remote always overwrites local |

### Mergeable Keys (custom merge logic)

These keys are merged rather than blindly replaced:

| Key | Merge Function | Strategy |
| :--- | :--- | :--- |
| `local:airi-cards` | `mergeAiriCards()` | Per-card `updatedAt`/`createdAt` timestamp LWW |
| `local:chat/index/{userId}` | `mergeChatIndices()` | Per-character, per-session timestamp LWW |
| `local:memory/short-term/{userId}` | `mergeArraysById()` | Array merge by `id`, timestamp LWW |
| `local:memory/text-journal/{userId}` | `mergeArraysById()` | Array merge by `id`, timestamp LWW |
| `local:memory/echo-chips/{userId}` | `mergeArraysById()` | Array merge by `id`, timestamp LWW |
| `local:chat/sessions/{sessionId}` | `mergeArraysById()` + `resolveConflict()` | Message-level merge with contraction safety |
| `local:localstorage/settings/speech/voice-profiles` | `mergeVoiceProfiles()` | Array merge by profile `id`, timestamp LWW |
| `local:localstorage/settings/live2d/available-motions` | `mergeAvailableMotions()` | Keyed motion merge by model+group+index |

### Safety Heuristics

- **Contraction detection**: If a replace would reduce a >10 KB dataset by >5x or below 2 KB, the operation is **blocked** and a conflict is created
- **Conflict storage**: `local:sync-metadata/conflicts/{key}` — manual resolution via UI (Keep Local / Keep Remote / Merge)
- **Monitored keys**: `local:chat/sessions/`, `local:characters`, `local:localstorage/`, `local:director/sessions/`, `local:chat/index/`

### Binary Asset Reconciliation

These bypass the `storage` outbox and are reconciled by dedicated functions:

| Function | Asset Type | Remote Path |
| :--- | :--- | :--- |
| `reconcileBackgrounds()` | Background images | `assets/backgrounds/{id}.json` + `assets/backgrounds/{id}.png` |
| `reconcileModels()` | Display models | `assets/models/manifest.json`, `assets/models/{id}.bin`, `assets/models/{id}-textures.json`, `assets/models/{id}-preview.png` |

---

## 7. Sync Backend Contract

### Remote File Structure

```text
db/{namespace}/{path}.json            (e.g. db/chat/index/local.json)
assets/backgrounds/{id}.json
assets/backgrounds/{id}.png
assets/models/manifest.json
assets/models/{id}.bin
assets/models/{id}-textures.json
assets/models/{id}-preview.png
sync-engine-debug.log
```

### StorageClient Interface

```typescript
// File: packages/stage-ui/src/stores/sync-engine.ts

interface StorageClient {
  validate: () => Promise<{ success: boolean, error?: string }>
  listFiles: () => Promise<{ success: boolean, files?: Array<{ relPath: string, mtime: number, size: number }>, error?: string }>
  readFile: (relPath: string, encoding?: 'utf-8' | 'base64') => Promise<{ success: boolean, content?: string, error?: string }>
  writeFile: (relPath: string, content: string, encoding?: 'utf-8' | 'base64', append?: boolean) => Promise<{ success: boolean, mtime?: number, error?: string }>
  deleteFile: (relPath: string) => Promise<{ success: boolean, error?: string }>
}
```

Providers implementing this interface:
- **Local filesystem** (`ElectronFSClient`) — Electron-only, uses IPC to main process
- **S3-compatible** (`S3StorageClient`) — browser + Electron, uses native `fetch` + `DOMParser`

---

## 8. Cross-Store Reference Relationships

When the selective sync UI builds a "select by character" tree, it needs to walk semantic links between stores at runtime — **not** by storing redundant foreign keys, but by following existing reference chains. Below is every relationship chain that matters for selective sync, with the traversal path and any lookups needed to resolve labels → IDs.

### 8.1 Character → AIRI Card

This is the root of the tree — selecting a character filters everything below it.

```text
charactersRepo (local:characters)                    → Character[].id
airiCardStore  (local:airi-cards)                    → AiriCard.id matches characterId
```

**Lookup:** `AiriCard` has no direct `characterId` — the `AiriCard.id` serves as the character identifier. Cards can exist without a matching `local:characters` entry (user-created vs. community catalog).

### 8.2 Character → Chat Sessions

```text
characterId
  → local:chat/index/{userId}.characters[characterId].sessions[*]
    → local:chat/sessions/{sessionId}
```

**Lookup:** The session index already organizes sessions by `characterId` — this is the cheapest relationship to resolve.

### 8.3 Character → Memory (Short-Term, Text Journal, Echo Chips)

```text
characterId
  → local:memory/short-term/{userId}[*].characterId === characterId
  → local:memory/text-journal/{userId}[*].characterId === characterId
  → local:memory/echo-chips/{userId}[*].characterId === characterId
```

**Lookup:** Every memory entry stores `characterId` directly. Iteration required (filter by characterId).

### 8.4 Character → Lifetime Memory

```text
characterId
  → local:memory/lifetime/{characterId}   (keyed by characterId)
```

**Lookup:** Direct key access — the key itself is the characterId.

### 8.5 Character → Display Model

```text
airiCard.extensions.airi.modules.displayModelId
  → localforage display-model-{modelId}
  → OR localforage {modelId}   (URL-based models stored by raw ID)
```

**Lookup:** The card's `displayModelId` is optional. If set, it can resolve to either a `DisplayModelFile` (imported file) or a `DisplayModelURL` (remote URL). The current `DisplayModel` interface has no `characterId` field — the only link is through the card.

**Note for selective sync:** Models can be shared across characters. The sync tree should display them once and mark them as "also used by: [other chars]" rather than duplicating.

### 8.6 Character → Background Images

```text
airiCard.extensions.airi.modules.activeBackgroundId
  → localforage bg-{backgroundId}
```

Or via `visual_assets`:

```text
airiCard.extensions.airi.visual_assets[*].manifestation.backgroundId
  → localforage bg-{backgroundId}
```

And from the image journal:

```text
airiCard.extensions.airi.imageJournal.selfie
  → BackgroundEntry[].characterId === characterId   (type: 'selfie')
```

**Lookup:** Backgrounds also store `characterId` directly on the `BackgroundEntry`, so selfies and character-generated scenes can be found by direct filter.

### 8.7 Character → Voice Profile → Cloned Audio (The Full Chain)

This is the chain you're most concerned about for selective sync. It requires multiple hops and a **provider-level label lookup**, but no model changes.

```text
Step 1: character → card → speech config
  airiCard.extensions.airi.modules.speech.voice_id
    → VoiceProfile.id  (from localStorage: settings/speech/voice-profiles[])

Step 2: resolve the profile
  VoiceProfile {
    id: string
    name: string           ← user-facing label
    baseProvider: string   ← e.g. 'moss-nano-local'
    baseModel: string
    baseVoice: string      ← this stores the voice CLONE LABEL for MOSS
    ...
  }

Step 3: resolve provider-side audio reference
  IF baseProvider === 'moss-nano-local':
    baseVoice (a label string like "My Voice Clone")
    → MOSS provider internal map: label → referenceAudioId
      (this map lives in provider metadata, not in the VoiceProfile model)
    → local:voice-profiles/{referenceAudioId}  (metadata)
    → localforage/{referenceAudioId}            (audio blob)
```

**Why no model change is needed:**

| What | Stores | How resolved |
| :--- | :--- | :--- |
| Label | `VoiceProfile.baseVoice` (already a string) | Comes from the provider's `listVoices()` output |
| referenceAudioId | MOSS provider's internal registry | `provider.getVoiceMeta(label).referenceAudioId` |
| Blob | `local:voice-profiles/{id}` | BYOS-tracked, keyed by referenceAudioId |
| Name | Profile name | User-set when uploading |

The selective sync UI would:
1. Load all `VoiceProfile` entries
2. Filter to those with `baseProvider === 'moss-nano-local'`
3. Call the MOSS provider's metadata API to get `label → audioId` mapping
4. Walk `airiCard → voice_id → baseVoice → audioId` for each card
5. Build the tree: character ☑ → voice profile ☑ → audio file ☑

This is all **derived at query time** — no stale references, no model migration.

### 8.8 Character → Visual Assets (Artistry-Generated)

```text
airiCard.extensions.airi.visual_assets[*]
  → Each asset has a `manifestation` with optional:
    - modelId         → display-model-{modelId}
    - backgroundId    → bg-{backgroundId}
    - active_expressions
```

**Lookup:** Visual assets are embedded in the card itself — no additional store traversal needed for the metadata. If the referenced `backgroundId` or `modelId` is an imported asset, it would be in localforage.

### 8.9 Stickers → Character

```text
stickerMetadata.characterId === characterId
  → localforage sticker-data-{stickerId}
```

**Lookup:** `StickerMetadata` already has an optional `characterId` field. If set, stickers are directly filterable by character.

### 8.10 Summary: The "Select by Character" Tree

When a user selects a character in the selective sync UI, the runtime tree builder would walk these chains and pre-check these store categories:

```text
☐ Character "Asuka"
  ├── ☐ AIRI Card (local:airi-cards — always synced, small)
  ├── ☐ Chat Sessions (local:chat/sessions/* — filtered by characterId)
  ├── ☐ Long-Term Memory (local:memory/text-journal/*)
  ├── ☐ Short-Term Memory (local:memory/short-term/*)
  ├── ☐ Lifetime Memory (local:memory/lifetime/{characterId})
  ├── ☐ Echo Chips (local:memory/echo-chips/*)
  ├── ☐ Director Notes (local:director/sessions/*)
  ├── ─── ─── ASSETS ─── ───
  ├── ☐ Display Model  (via card.displayModelId → localforage)   [large]
  │     └── Also used by: [character A, character B]
  ├── ☐ Background Images (via card.activeBackgroundId + visual_assets → localforage)  [large]
  ├── ☐ Stickers (stickerMetadata.characterId → localforage)     [medium]
  ├── ─── ─── VOICE ─── ───
  ├── ☐ Voice Profile (settings/speech/voice-profiles[])
  │     └── ☐ Cloned Audio File (via MOSS label lookup → localforage)  [large]
  └── ─── ─── DERIVED ─── ───
      └── (Search Index — always rebuilt locally, never synced)
```

The derived category is the key insight — it's marked as always excluded because the search index (`airi-search-index`) is rebuilt per-device and has no value in being synced.

### 8.11 Runtime Lookup Cost

| Chain | Lookups Required | Cost |
| :--- | :--- | :--- |
| character → card | 1 (keyed by id) | O(1) |
| character → sessions | 1 (index already grouped) | O(1) per character |
| character → memory | filter by characterId | O(n) per store |
| character → display model | 1 keyed lookup | O(1) |
| character → backgrounds | 1 keyed + optional filter | O(1) + O(n) |
| character → voice → audio | 1 profile lookup + 1 provider API call | O(1) both |
| character → stickers | filter by characterId | O(n) |

The heaviest operation would be iterating memory stores by characterId, but that's already something the memory stores do internally. The tree builder can cache the map once and re-use it across the session.

---

## 9. Not-Yet-Synced (Future Selective Sync Candidates)

These stores exist but are NOT currently tracked by BYOS. They would need new entries in the Data Inventory and dedicated reconciliation logic (or be added to the existing outbox-based pattern):

| Store | Location | Reason Not Synced |
| :--- | :--- | :--- |
| **Stickers** (`sticker-data-*`) | `localforage` + localStorage | Binary assets, no reconciliation function yet |
| **Custom VRM Animations** (`custom-vrma-animation-*`) | `localforage` | Niche feature, no sync demand yet |
| **Search Index** (`airi-search-index`) | Separate IndexedDB | Rebuildable per-device, no value in syncing |
| **Dating Sim / Producer State** | localStorage | Ephemeral session state |
| **MCP Config** | localStorage | Machine-specific paths |
| **V-Hack / L-Hack Keys** | localStorage | Credentials, not intended for sync |

### Proposed: Voice Profiles Store

When implementing MOSS-TTS-Nano voice cloning, the voice profile store should follow the existing BYOS asset pattern:

| Component | Pattern | Example |
| :--- | :--- | :--- |
| **Metadata** | `local:voice-profiles/{profileId}` | JSON with `id`, `name`, `createdAt`, `durationMs`, `sampleRate`, `sourceFilename`, `sha256` |
| **Blob** | `assets/voice-profiles/{profileId}.{ext}` | Raw audio file (e.g. .ogg, .wav) |
| **Sync** | Via `storage` outbox (metadata) + dedicated reconciliation (binary) | Follows Background/Display Model pattern |
| **Selective Sync** | Flag as a selectively-syncable category (can be large) | User opt-in during sync |

---

## 10. Index of Key Files

### Persistence Layer
| File | Role |
| :--- | :--- |
| `packages/stage-ui/src/database/storage.ts` | Core `unstorage` setup + outbox monkey-patch |
| `packages/stage-ui/src/database/repos/characters.repo.ts` | Character catalog repo |
| `packages/stage-ui/src/database/chat-sessions-storage.ts` | Chat session index + records (storage-direct helper) |
| `packages/stage-ui/src/database/repos/text-journal.repo.ts` | Long-term memory repo |
| `packages/stage-ui/src/database/repos/short-term-memory.repo.ts` | Short-term memory repo |
| `packages/stage-ui/src/database/repos/lifetime-memory.repo.ts` | Lifetime memory artifact repo |
| `packages/stage-ui/src/database/repos/provisioning-session.repo.ts` | Provisioning session repo |
| `packages/stage-ui/src/database/repos/echo-chips.repo.ts` | Echo chips repo |
| `packages/stage-ui/src/database/repos/director-notes.repo.ts` | Director notes repo |
| `packages/stage-ui/src/database/repos/providers.repo.ts` | Provider catalog repo |

### Sync Engine
| File | Role |
| :--- | :--- |
| `packages/stage-ui/src/stores/sync-engine.ts` | Sync orchestrator, merge logic, `StorageClient` interface |

### Daemon RPC / event wire sources (not persisted keys)
| File | Role |
| :--- | :--- |
| `crates/anima-channel/src/wire.rs` | `PresenceChangedData` / `StatusChangedData` structs (registered in `type_collection()`); `CueKind` enum (registered in `type_collection()`) |
| `crates/anima-channel/src/wire.rs` | `DiscordStatusReply` `{running, hasToken}` struct and its `.register::<DiscordStatusReply>()` entry in `type_collection()`; wire-only, no `local:*` mirror |
| `crates/anima-daemon/src/core.rs` | `CoreService::discord_status` token-free projection and `CoreService::discord_set_running` state write |
| `crates/anima-daemon/src/gateway.rs` | Ungated `"discord.status"` read; `gated()` `"discord.start"` / `"discord.stop"` handlers |
| `crates/anima-daemon/src/gateway.rs:1608-1609,1975,2204` | Keyset cursors for `chat.history`, `cards.list`, `sessions.list` (`list_cursor` at `:3292`); `stmm.upsert` handler at `:1652-1665` |
| `apps/flutter/lib/daemon_client/daemon_client.dart:36-49,267-288,732-745` | `ListPage.nextCursor` verbatim cursor forwarding, typed presence/status hooks, `stmmUpsert` at `:1003-1065` |
| `apps/flutter/lib/features/stage/presence_event_state.dart:65-173` | Seq-deduped presence/health snapshot and typed hook binding |
| `apps/flutter/lib/features/stage/presence_status_chip.dart:17-120` | Stage consumer of daemon-published presence/health |

### Stores (non-exhaustive, key stores only)
| File | Namespace |
| :--- | :--- |
| `packages/stage-ui/src/stores/modules/airi-card.ts` | AIRI cards |
| `packages/stage-ui/src/stores/modules/consciousness.ts` | Consciousness settings |
| `packages/stage-ui/src/stores/modules/speech.ts` | Speech settings |
| `packages/stage-ui/src/stores/modules/hearing.ts` | Hearing settings |
| `packages/stage-ui/src/stores/modules/vision.ts` | Vision settings |
| `packages/stage-ui/src/stores/modules/discord.ts` | Discord settings |
| `packages/stage-ui/src/stores/modules/artistry.ts` | Artistry settings |
| `packages/stage-ui/src/stores/memory-text-journal.ts` | Text journal store |
| `packages/stage-ui/src/stores/memory-short-term.ts` | Short-term memory store |
| `packages/stage-ui/src/stores/memory-lifetime.ts` | Lifetime memory store |
| `packages/stage-ui/src/stores/echo-chips.ts` | Echo chips store |
| `packages/stage-ui/src/stores/background.ts` | Background images (localforage) |
| `packages/stage-ui/src/stores/display-models.ts` | Display models (localforage) |
| `packages/stage-ui/src/stores/stickers.ts` | Stickers (localforage + localStorage) |
| `packages/stage-ui/src/stores/providers.ts` | Provider registry & credentials |
| `packages/stage-ui/src/stores/chat/session-store.ts` | Chat sessions |
| `packages/stage-ui/src/stores/dating-sim.ts` | Dating sim state |

### Types
| File | Key Types |
| :--- | :--- |
| `packages/stage-ui/src/types/character.ts` | `Character`, `Card` |
| `packages/stage-ui/src/stores/modules/airi-card.ts` | `AiriCard`, `AiriExtension`, `HeartbeatConfig`, `DreamStateConfig`, `ActingConfig`, `AiriOutfit`, `CharacterGenerationConfig` |
| `packages/stage-ui/src/stores/providers/types.ts` | `ProviderMetadata`, `ModelInfo`, `VoiceInfo`, `VoiceProfile`, `ProviderRuntimeState` |
| `packages/stage-ui/src/stores/display-models.ts` | `DisplayModelFormat`, `DisplayModelFile`, `DisplayModelURL` |
| `packages/stage-ui/src/stores/background.ts` | `BackgroundEntry` |
| `packages/stage-ui/src/stores/stickers.ts` | `StickerMetadata`, `StickerPlacement` |
| `packages/stage-ui/src/stores/sync-engine.ts` | `StorageClient`, conflict types |

---

> **Maintainer note**: This document should be updated whenever a new `local:*` namespace, `localforage` key pattern, or significant localStorage key is added to the codebase. When implementing selective sync, reference Section 6 (Merge Strategies) to determine how each key should be handled, and Section 8 (Cross-Store Reference Relationships) for the runtime tree-building chains, and Section 9 (Not-Yet-Synced) for candidates needing reconciliation logic.

## Relevant Skills

- [[airi-comfyui-provider-bridge]]
- [[airi-data-persistence]]
- [[airi-memory-chat-sessions]]
- [[airi-memory-echo-chips]]
- [[airi-memory-image-journal]]
- [[airi-memory-lifetime]]
- [[airi-memory-provisioning]]
- [[airi-memory-short-term]]
- [[airi-memory-systems]]
- [[airi-memory-text-journal]]
- [[airi-provider-core-registry]]
