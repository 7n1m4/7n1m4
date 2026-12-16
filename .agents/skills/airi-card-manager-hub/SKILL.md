---
name: airi-card-manager-hub
description: >-
  Build/debug character-card library and import: Flutter card list paging, detail open, create/update/delete, JSON/PNG import, export, liked/bookmarked metadata, outfit selection. Format parsing uses airi-card-schema; field editing uses airi-card-editor-wizard; outfit storage uses airi-modular-outfits-system.
---

# Card Manager Hub

Daemon owns card storage; Flutter renders and calls it.

## Anchors

- `apps/flutter/lib/features/cards/cards_screen.dart` — `CardsScreen`,
  `CardFileSelection`, `_CardsScreenState` (`_load`, `_loadMore`, `_open`,
  `_runImport`, `_setMetadata`, `_selectOutfit`, `_decodeDocument`).
- `apps/flutter/lib/daemon_client/daemon_client.dart` — `cardsListPage`,
  `cardsGet`, `cardsExport`, `cardsCreate`, `cardsUpdate`, `cardsMetadata`,
  `cardsMetadataSet`, `cardsImport`, `cardsDelete`, `cardsOutfitsSet`.
- `crates/anima-daemon/src/gateway.rs` — `cards.list|get|export|import|create|
  update|delete|metadata|metadata.set|outfits.set`.
- `crates/anima-core/src/cards.rs` — `parse_card_json`,
  `extract_card_from_png`. Parsing rules: `airi-card-schema`.

## Library

1. **Paging is keyset.** `_load` calls `cardsListPage()`, stores
   `_cardCursor`/`_cardsTruncated`; `_loadMore` passes cursor back, stops
   when null. `_loadGeneration` drops stale list replies — load path only.
2. **Deep link = tap.** `initialCardId` runs `_load` then `_open(id)`;
   empty/unknown leaves list usable.
3. **Detail stamps id.** Daemon stores document verbatim (no `id` inside);
   `_open` does `{...fetched, 'id': id}`. Row id is the only join key.
4. **_open guards `mounted` only** — no generation check. It awaits
   `cardsGet` then `cardsMetadata`, seeds `_outfits`/`_activeOutfitId`
   from `extensions.airi.outfits` (fallback top-level `outfits`), fills
   `_documentController` and typed fields via `_populateTypedFields`.
   Failures set `_error`.
5. **Create/update serialize raw document.** `_decodeDocument` requires a
   JSON object; invalid JSON blocks RPC locally.

## Import: exactly one source

`cardsImport` takes either `card:` document **or** `pngBase64:`, never
both. Pick one source per import:

- **Pasted JSON** (`_parseImport`) and `.json` files both go through
  `_decodeImportObject`, in this preference order: string `pngBase64`
  first (`card: null`, `pngBase64: png`), then nested `card` object if
  it is a `Map`, else the decoded object itself as the bare document.
  Non-object/invalid JSON is a local error, no RPC.
- **File** (`_importFile` via injectable `pickCardFile` /
  `CardFileSelection(name, bytes)`): picker allows `json|png`. `.png` →
  `base64Encode(bytes)` as `pngBase64`; `.json` → UTF-8 object, shared
  `_decodeImportObject` handling. Picker/parse failures set `_error`, no RPC.
- `_runImport` sends exactly one source, shows daemon-assigned `id` and
  `renamed` flag, reloads list on success. Binary rules: `airi-binary-safety`.

## Metadata vs active selection

- **Liked/bookmarked**: daemon-owned (`cards.metadata.set`, both flags
  always sent), not in card document. `_setMetadata` uses
  `identical(selection, _detail)` — replies dropped after reopening.
- **_selectOutfit** (`cards.outfits.set`): before persisting
  `defaultEnabled` flags it rejects when persisted outfits are unreadable
  (`_outfitList(_detail)` length ≠ filtered `_outfits` length), draft is
  malformed (null list or a non-`Map` entry), or selected id is not
  unique in draft **and** persisted list. No list-equality check. Draft
  JSON edits stay local until explicit save.
- Saved `defaultEnabled` is metadata only; stage playback is runtime
  (`airi-modular-outfits-system`), not `_activeOutfitId`.

## Symptoms

- Stops after page 1 → `_cardCursor`/`cardsListPage` reply shape.
- Wrong detail after fast switching → `_open` has no generation guard;
  only `_setMetadata` identity-checks.
- Import rejected → wrong single source, or `.json` not a JSON object.
- Outfit select refuses → unreadable persisted entry, malformed draft,
  or duplicate/missing selected id (see above).

## Verification

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/cards_file_import_test.dart` for import, `cargo test -p anima-core cards` for core parsing) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter`: `flutter test test/cards_file_import_test.dart test/cards_metadata_test.dart test/cards_crud_test.dart`
— PNG/JSON import, metadata, CRUD green. Root: `cargo test -p anima-core cards`.
