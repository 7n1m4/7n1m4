---
name: airi-settings
description: >-
  Trace Rune Settings search, General Preferences and Appearance through apps/anima/src/settings.rs and typed RuntimeHandle reads and updates. Diagnose stale drafts, missing results, failed saves, extension loss, mirrored selections or unsafe settings projections.
---

# Settings in one local Rust app

Start at `apps/anima/src/settings.rs` for the user action and `crates/anima-runtime/src/settings.rs` for the profile operation. Follow [AGENTS.md](../../../AGENTS.md) and [the migration contract](../../../ARCHITECTURE.md). Use direct Rust types; neither a name-based request router nor a second settings store belongs in the view.

## Trace a missing result or wrong destination

- `hub` renders `DESTINATIONS` and the inline General Preferences editor. `catalog` adds `sys-general`; `refresh` builds the visible index from saved cards, catalog items and sanitized provider accounts. A search hit must lead to a working control. `pick` dispatches `Target::Screen`, `General`, `Card` or `Provider`; preserve the card ID or provider ID **and instance** as typed values, not URL fragments. Do not index credentials.
- `SearchIndex::new` deduplicates by route (ID for an empty route). `search` trims and folds a literal query; blank returns up to eight suggestions. `SearchItem::tier` requires a title, category, description or keyword match. Rank title, then ID/route, keyword, other; preserve source order for ties and cap results at twelve. Check aliases as well as visible text before changing ordering.
- The command-K chord belongs to the visible hub, not a text editor or hidden screen. Enter selects the first hit. `back` dismisses search; `activate` restores row position and focus without immediately reopening suggestions. `apps/flutter/lib/features/settings/settings_search.dart` is comparison evidence, not a route registry to port. Do not restore connection or remote-sync controls.

## Trace a save or reload

1. `apps/anima/src/shell.rs` reads `Snapshot` on a worker. `settings::apply_snapshot` reconciles authoritative `GeneralSettings` and `ThemeSettings`; do not issue a competing view load. A notification is an invalidation, not the current value. Preserve dirty drafts across unrelated refreshes; never seed a profile on read failure.
2. `GeneralEditor` tracks requested language and reduced motion independently. `save_general` validates before scheduling the edit. `ThemeEditor` previews changes only in Appearance and builds a touched-field `ThemePatch`; `persist_theme` updates the latest settings. A swatch also disables dynamic hue; a palette reset does not choose light or dark. Show saved feedback only on success, clear it on edit, and keep failed drafts recoverable.
3. Use `RuntimeHandle::settings::<S>()` for defaults on **absence**, `saved_settings::<S>()` to distinguish absence, and `update::<S>(change)` for explicit writes. `PublicSection` is sealed. Keep MCP, Discord and Twitter out of it; use their redacted integration paths. Preserve projection of opaque options before they reach editors. Never include stored values, SQL or paths in errors.
4. Runtime `changed_fields` and `merged_section` prepare the write. Preserve existing extensions without accepting arbitrary new fields. Onboarding has recursive merge/null removal. `preserve_button_extensions` matches surviving strip buttons by ID, not position; never apply that rule to arbitrary arrays or resurrect a removed button.
5. `preserve_favorite_options` restores hidden fields in storage only for uniquely matched provider/model/ID records. Missing IDs need a unique pair. Never transfer secrets across accounts, restore a removed favorite or guess an ambiguous array position. `ModelFavoritesSettings` reads, edit closures and results stay projected.
6. `SettingsStore` in `crates/anima-core/src/settings.rs` uses the existing `SettingsSection::KEY`. Shared provider/model edits mirror `ChatProviderSettings` and `ConsciousnessSettings` through `save_pair`. Notify only after commit. Consult [the data catalog](../../../docs/data-catalog.md) before changing durable formats.

## Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test settings
cargo test --locked -p anima-runtime --test settings
cargo test --locked -p anima-runtime --test app-settings-legacy
```

Exercise a real edit and read back the typed result. Include a concurrent sibling change, malformed persisted row, failed paired write or masked projection when touching those paths. A runtime round trip alone does not establish that an editor exists: verify the live view action separately. See [language](../airi-i18n-localization/SKILL.md) and [Rune controls](../airi-ui-design-conventions/SKILL.md).
