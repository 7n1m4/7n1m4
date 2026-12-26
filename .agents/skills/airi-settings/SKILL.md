---
name: airi-settings
description: >-
  Trace Rune Settings search, General Preferences and Appearance through apps/anima/src/settings.rs and typed RuntimeHandle reads and updates. Diagnose stale drafts, missing results, failed saves, extension loss, mirrored selections or unsafe settings projections.
---

# Settings in one local Rust app

Start at `apps/anima/src/settings.rs` for the user action and `crates/anima-runtime/src/settings.rs` for the profile operation. Follow [AGENTS.md](../../../AGENTS.md) and [the migration contract](../../../ARCHITECTURE.md). Use direct Rust types; neither a name-based request router nor a second settings store belongs in the view.

## Trace a missing result or wrong destination

- `settings/catalog.rs` and `settings/search.rs` use fixed destinations. Preserve card and exact account IDs through navigation. Match accounts by displayed identifiers, public names, models and supported roles. Do not index protocol, private options, arbitrary category or task strings, or credentials. A removed hit cannot redirect a held press to its replacement.
- The tool result opens External Tools (MCP), never a server connection. Check an unfinished agent draft before changing editors. Back restores the original query and result.
- `open_stage` opens Captions, Stage controls, Models, Stickers or Your profile within Settings. Back from a search result restores its origin; a direct stage action must not strand the user in the hub. On a phone dismiss input before the editor. Keep a confirmed save visible to the shutdown drain after leaving.
- In Chat preferences, Local inference and Rendering options, distinguish an unsubmitted edit from a submitted write. Exercise Save → Back → Quit as well as a failed save followed by another editor’s success. A rejected submission needs a path back to the correct draft; a later success elsewhere must not clear it.
- `settings/discover.rs` browses the local catalog. `settings/display.rs` changes the stage default; a character override still wins. Do not equate a listed descriptor with installed or playable media. Back from a nested choice should restore the browsing context.
- Rendering options saves each group separately. Verify the group you changed, then check for a rejected or dirty sibling. Stage visibility is not a selection. MMD scale takes effect on the next model load, not in the current frame.
- `settings/emotions.rs` and `settings/signals.rs` edit the active character through `cards/preferences.rs`. Check the target again when saving. Flush pending numeric edits before leaving or draining the runtime. A failure keeps the draft; a stale receipt must not move it to another card.
- `settings/vision.rs` exposes temperature only. Do not copy the rest of the advanced object into a form. About’s `settings/health.rs` requests a profile-local read, not a provider check or a daemon ping.
- [`settings/profile.rs`](../../../apps/anima/src/settings/profile.rs) edits the **user**, not the current character. Absence is different from explicitly saving defaults. Reset changes the draft only. Save only touched fields and preserve extensions. Malformed saved values must block replacement; distinguish invalid values from a failed read. A rejected save keeps the draft, including when quitting.
- `voiceProfileId` is a private reference, not a playback command or part of a prompt. Match an exact ID without displaying private options. A missing ID and a failed lookup are different states. `theme::id_field` preserves pasted line breaks so validation can reject them instead of joining two fragments into a different valid ID. Use [Voice](../airi-speech-runtime/SKILL.md) to manage profiles and change the active selection.
- `SearchIndex::new` deduplicates by route (ID for an empty route). `search` trims and folds a literal query; blank returns up to eight suggestions. Account matches exclude descriptive help and phrases assembled across fields. Rank title, then ID/route, keyword, other; preserve source order for ties and cap results at twelve. Check aliases as well as visible text before changing ordering.
- The platform primary modifier + K belongs to the visible hub, not another text editor or hidden screen. A fresh Enter selects the first hit. A repeat in the focused field may be consumed by Rune without submitting. Escape restores a reachable origin; Back from a result restores the search. Do not restore connection or remote-sync controls.

## Trace a save or reload

1. `apps/anima/src/shell.rs` reconciles the authoritative snapshot with editor drafts. Malformed General and Appearance values block writes in that section, not access to its siblings. Retry after correction. Do not turn a storage error or an invalid required setup row into a fresh profile. A notification invalidates a read; it is not the new value.
2. `GeneralEditor` tracks requested language and reduced motion independently. `save_general` validates before scheduling the edit. `settings/appearance.rs` previews changes only in Appearance and builds a touched-field `ThemePatch`; saving updates the latest settings. A swatch also disables dynamic hue; a palette reset does not choose light or dark. Show saved feedback only on success, clear it on edit, and keep failed drafts recoverable.
   Launch at login is a separate explicit desktop action backed by `crates/anima-runtime/src/login.rs`. Read the registration, not `autostart`. A change must not commit or discard another draft. Test reload, denied access and a conflicting profile using the isolated target only.
3. Use `RuntimeHandle::settings::<S>()` for defaults on **absence**, `saved_settings::<S>()` to distinguish absence, and `update::<S>(change)` for explicit writes. `PublicSection` is sealed. Keep MCP, Discord and Twitter out of it; use their redacted integration paths. Preserve projection of opaque options before they reach editors. Never include stored values, SQL or paths in errors.
4. Runtime `changed_fields` and `merged_section` prepare the write. Preserve existing extensions without accepting arbitrary new fields. Onboarding has recursive merge/null removal. `preserve_button_extensions` matches surviving strip buttons by ID, not position; never apply that rule to arbitrary arrays or resurrect a removed button.
5. `preserve_favorite_options` restores hidden fields in storage only for uniquely matched provider/model/ID records. Missing IDs need a unique pair. Never transfer secrets across accounts, restore a removed favorite or guess an ambiguous array position. `ModelFavoritesSettings` reads, edit closures and results stay projected.
6. `SettingsStore` in `crates/anima-core/src/settings.rs` uses the existing `SettingsSection::KEY`. Shared provider/model edits mirror `ChatProviderSettings` and `ConsciousnessSettings` through `save_pair`. Notify only after commit. Consult [the data catalog](../../../docs/data-catalog.md) before changing durable formats.

## Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test settings --test user_profile --test chat_preferences --test local_inference --test render_options
cargo test --locked -p anima-runtime --test settings
cargo test --locked -p anima-runtime --test app-settings-legacy
```

Exercise a real edit and read back the typed result. Include a concurrent sibling change, malformed persisted row, failed paired write or masked projection when touching those paths. A runtime round trip alone does not establish that an editor exists: verify the live view action separately. See [language](../airi-i18n-localization/SKILL.md) and [Rune controls](../airi-ui-design-conventions/SKILL.md).
