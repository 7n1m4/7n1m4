---
name: airi-card-editor-wizard
description: >-
  Create/edit/import character cards in Flutter CardsScreen: raw JSON document,
  typed identity and generation fields, extensions.airi writes, save versus
  draft, metadata and outfit toggles. Format wire uses airi-card-schema; library
  listing uses airi-card-manager-hub.
---

# Card Editor and Create Flows (Flutter sole UI, Rust daemon owns cards)

## Owned surface

- UI: `apps/flutter/lib/features/cards/cards_screen.dart` (`CardsScreen`,
  `_create`, `_saveDetail`, `_import`, `_importFile`, `_open`, `_populateTypedFields`).
- Client: `cardsListPage`, `cardsGet`, `cardsCreate`, `cardsUpdate`, `cardsDelete`,
  `cardsImport`, `cardsExport`, `cardsMetadataSet`, `cardsOutfitsSet` in
  `apps/flutter/lib/daemon_client/daemon_client.dart`.
- Daemon: `cards.list|get|create|update|delete|import|export|metadata.set|outfits.set`
  in `crates/anima-daemon/src/gateway.rs`; model in
  `crates/anima-core/src/cards.rs` (`CharacterCard`, `AiriExtension`, `parse_card_json`).
- Onboarding starter create: `buildStarterCardDocument` in
  `apps/flutter/lib/features/onboarding/starter_cards.dart` +
  `StarterCardCommit.commit` in
  `apps/flutter/lib/features/onboarding/use_starter_card_commit.dart` -> `cardsCreate`.

## Create flow

1. `_create` requires `Name` + `Card JSON document`; `_decodeDocument` requires JSON object.
2. Calls `cardsCreate(name:, document:)`; on success clears fields, `_load()`, `_open(result.id)`.

## Edit flow

1. `_open(id)` fetches `cardsGet` + `cardsMetadata`, stamps row `id` onto detail map,
   `_populateTypedFields` fills typed controllers.
2. Layers share one document: raw JSON text plus typed `description`,
   `system_prompt|systemPrompt`, `personality`, `scenario`, greetings/`first_mes`,
   `extensions.airi.generation.known.*`, `generation.compaction.strategy`.
3. Precedence: `_saveDetail` decodes raw JSON, then non-blank typed identity values
   overwrite matching document keys (`_identityTarget` prefers wrapped `data.*`), so
   typed wins when non-empty; blank identity typed fields leave document value unchanged.
   Name is special: `document['name'] = name` at document root (not identity target)
   and must be non-blank. Generation fields are not identity-precedence fields; see 4.
4. Blank generation fields remove `maxTokens|temperature|topP|contextWidth` keys and
   `compaction` entirely (not null). Non-blank generation parses `num`; invalid
   number or `compactionStrategy` outside `{none,prune,winnow,distill}` aborts save.
5. Re-encodes JSON, calls `cardsUpdate(id:, name:, document:)`, reloads and reopens.

## Invariants

- JSON draft persists only on Save. `cardsMetadataSet` and `cardsOutfitsSet` are
  immediate separate RPCs and do not save the draft.
- `_selectOutfit` refuses only malformed lists or a missing/nonunique selected id
  (`Fix and save the outfit list...`): draft outfits must be maps with exactly one
  entry matching the selected id. Other unsaved JSON edits do not block outfit
  selection; they stay local until Save.
- `extensions.airi` on identity target (`data.extensions.airi` if wrapped, else top-level);
  created only when generation input or existing `airi` block exists. Preserve unknown keys.
- Import creates a new card (daemon may rename), never overwrites open card; accepts
  bare JSON, `{"card":...}`, `pngBase64`, `.json` file, `.png` bytes.
- `_busy` guards during RPCs; completions check `mounted` (detail identity for metadata).

## Peers

- `airi-card-schema` for fields/PNG/golden export. `airi-card-manager-hub` for list presentation.

## Verify

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/cards_crud_test.dart`, cwd `apps/flutter`) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

```bash
cd apps/flutter && flutter test test/cards_crud_test.dart
```

Expected: create/import(JSON+pngBase64)/update/delete pass through production
`CardsScreen` and `DaemonClient` wrappers.
