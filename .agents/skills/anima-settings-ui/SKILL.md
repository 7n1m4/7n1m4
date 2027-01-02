---
name: anima-settings-ui
description: >-
  Trace Rune Settings search, General Preferences and Appearance through apps/anima/src/settings.rs and typed RuntimeHandle reads and updates, and build accessible Rune controls and adaptive layouts with theme.rs, settings.rs and adaptive.rs: OKLCH contrast, dynamic hue, reduced motion, keyboard focus, phone insets, tablet reflow and modal Back handling. Trace interface copy, requested language codes, English fallback, setup step labels and accessible names. Diagnose stale drafts, missing results, failed saves, extension loss, mirrored selections, unsafe settings projections and GeneralSettings language saves; distinguish interface language from speech or historical Flutter translations.
---

# Settings in one local Rust app

Start at `apps/anima/src/settings.rs` for the user action and `crates/anima-runtime/src/settings.rs` for the profile operation. Follow [AGENTS.md](../../../AGENTS.md) and [the migration contract](../../../AGENTS.md#12-repository-and-dependency-direction). Use direct Rust types; neither a name-based request router nor a second settings store belongs in the view.

## Trace a missing result or wrong destination

- `settings/catalog.rs` and `settings/search.rs` use fixed destinations. Preserve card and exact account IDs through navigation. Match accounts by displayed identifiers, public names, models and supported roles. Do not index protocol, private options, arbitrary category or task strings, or credentials. A removed hit cannot redirect a held press to its replacement.
- The tool result opens External Tools (MCP), never a server connection. Check an unfinished agent draft before changing editors. Back restores the original query and result.
- `open_stage` opens Captions, Stage controls, Models, Stickers or Your profile within Settings. Back from a search result restores its origin; a direct stage action must not strand the user in the hub. On a phone dismiss input before the editor. Keep a confirmed save visible to the shutdown drain after leaving.
- In Chat preferences, Local inference and Rendering options, distinguish an unsubmitted edit from a submitted write. Exercise Save → Back → Quit as well as a failed save followed by another editor’s success. A rejected submission needs a path back to the correct draft; a later success elsewhere must not clear it.
- `settings/discover.rs` browses the local catalog. `settings/display.rs` changes the stage default; a character override still wins. Do not equate a listed descriptor with installed or playable media. Back from a nested choice should restore the browsing context. The only catalog formats are VRM and Inochi2D; the format filter and its labels must not advertise Live2D, Spine or MMD, and an unsupported row reports "This catalog includes a format Anima does not support. Use VRM or Inochi2D."
- Rendering options saves each group separately. Verify the group you changed, then check for a rejected or dirty sibling. Stage visibility is not a selection. Per-kind render options cover the active VRM and Inochi2D paths only; a scale or option change takes effect on the next model load, not in the current frame. The deleted `settings/spine`, `settings/mmd` and `settings/live2d` sections are never read or written, and old rows survive through ignored-unknown-keys without a passive rewrite.
- `settings/emotions.rs` and `settings/signals.rs` edit the active character through `cards/preferences.rs`. Check the target again when saving. Flush pending numeric edits before leaving or draining the runtime. A failure keeps the draft; a stale receipt must not move it to another card.
- `settings/vision.rs` exposes temperature only. Do not copy the rest of the advanced object into a form. About’s `settings/health.rs` requests a profile-local read, not a provider check or a daemon ping.
- [`settings/profile.rs`](../../../apps/anima/src/settings/profile.rs) edits the **user**, not the current character. Absence is different from explicitly saving defaults. Reset changes the draft only. Save only touched fields and preserve extensions. Malformed saved values must block replacement; distinguish invalid values from a failed read. A rejected save keeps the draft, including when quitting.
- `voiceProfileId` is a private reference, not a playback command or part of a prompt. Match an exact ID without displaying private options. A missing ID and a failed lookup are different states. `theme::id_field` preserves pasted line breaks so validation can reject them instead of joining two fragments into a different valid ID. Use [Voice](../anima-voice-pipeline/SKILL.md) to manage profiles and change the active selection.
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

The rendering-options editor touches only the live VRM and Inochi2D groups.
Inochi2D availability reflects the pure-Rust `inox2d` backend (pinned rev
`d4dd9dd7f16b775042cbda44370570abf9a8cf81`, BSD-2-Clause); its attribution is
the `INOCHI2D_NOTICE` literal in `apps/anima/src/settings.rs`, shown by About.

Exercise a real edit and read back the typed result. Include a concurrent sibling change, malformed persisted row, failed paired write or masked projection when touching those paths. A runtime round trip alone does not establish that an editor exists: verify the live view action separately. See [language](../anima-settings-ui/SKILL.md) and [Rune controls](../anima-settings-ui/SKILL.md).

## Merged from anima-ui-design-conventions

## Rune controls, color and adaptive layout

Start with `apps/anima/src/theme.rs` (`Theme`, `action`, `field_changed`, `Selected`) and `apps/anima/src/adaptive.rs` (`view`, `overlay`, `dismiss`). Follow [AGENTS.md](../../../AGENTS.md) and [the local app contract](../../../AGENTS.md#12-repository-and-dependency-direction). Use the shared Rune kit, not a second palette or Material widget layer.

### Choose the control for the task

- Use `theme::primary` for the main action, `button` for alternatives and `tx_button` for focus or native effects. Keep stable keys, visible focus and Return/Space activation. Shared actions have a 48-point minimum touch target. Label a switch and expose `.checked(...)`; `Selected::selected` announces the choice in a group. Hide decorative shapes from accessibility, not the name or the action.
- `field` provides a labelled input; `field_changed` receives the edited value before its callback, useful for invalidating stale results. `area` is a bounded multiline document editor whose Return inserts a newline. Do not reuse it for a chat submit shortcut. Pair color with descriptive text, announce success as status and actionable failures as alerts. Avoid exposing a skeleton's hidden content or stacking stale messages.
- `Theme::at_millis` maps `ThemeSettings` into gamut-mapped OKLCH, corrects contrast on opaque `bg`, `surface` and `subtle`, and chooses black or white `on_accent`. Keep reading surfaces opaque over imagery. Target 4.5:1 for normal text/action labels and 3:1 for focus. Test both polarities and zero chroma; a corrected output color is not a persisted hue.

### Diagnose motion and appearance

`apps/anima/src/shell.rs` applies the profile snapshot and schedules dynamic color updates. `Theme::new` avoids a clock read for fixed or reduced palettes. Dynamic hue rotates once per hour without changing storage. Respect reduced motion from General Preferences and the host; avoid forced animations inside a reduced scope. Test the actual feedback as well as the theme calculation.

`apps/anima/src/settings/appearance.rs` previews a draft. The 24 choices in `SWATCHES` retain exact hue values; picking one disables dynamic hue. Dynamic mode disables manual hue but not vibrancy. Reset restores the palette from `ThemeSettings::default()` without changing brightness. Only **Save theme** commits. See [settings](../anima-settings-ui/SKILL.md) for persistence. `apps/flutter/lib/theme/app_theme.dart` is a behavior reference, not the native color algorithm.

### Diagnose clipped controls or lost edits

- `adaptive::view` owns the mobile Stage/Chat layout. Keep the keyed conversation and composer through reflow. Tablet starts at 768 points only if safe width fits the 56-point rail, 240-point stage and at least 320 points of chat. Constrain resize to the remaining space. Use the larger of the keyboard inset and bottom safe area, never their sum. Settings, Appearance and About use `settings::view`, not the Stage overlay.
- A committed horizontal right swipe of at least 56 points opens contacts. Only the drawer handle accepts the downward dismissal drag; scrolling and cancellation must not dismiss. Sibling overlays replace each other, pause the stage and restore the originating focus on dismissal. Back closes the top layer before leaving the conversation; do not duplicate the draft or session to manage layout.

### Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test theme --test adaptive
cargo test --locked -p anima-app --features ui-test --test settings-legacy-d all_twenty_four_swatches
cargo test --locked -p anima-app --features ui-test --lib theme::tests
```

These headless tests exercise production views, not a live compositor. Inspect keyboard navigation, text scaling, contrast over real imagery and motion manually on the user's Wayland compositor. Do not infer visual or screen-reader parity from an accessibility tree alone.


## Merged from anima-i18n-localization

## Rune language preferences and interface copy

Start at `apps/anima/src/settings.rs` (`general_preferences`, `GeneralEditor`, `valid_locale`, `save_general`) and `apps/anima/src/onboarding.rs` (`STEPS`, `step_label`, `content`, `view`). Follow [AGENTS.md](../../../AGENTS.md) and [the local app contract](../../../AGENTS.md#12-repository-and-dependency-direction).

**Requested language is not a translation catalog.** Rune currently renders English literals. A saved `ja` or `fr-FR` is a preference, not evidence of translated menus. Keep the fallback visible; do not replace a valid request with `en` just because no matching translation ships.

### Trace the preference

- Search Settings for **locale** to reach **General Preferences → Language code**. The editor trims an explicit edit on Save. Blank requests the system default; otherwise use 2–3 ASCII letters followed by zero or more hyphen-separated 2–8 character ASCII alphanumeric subtags (for example `zh-Hant` or `es-419`). This is the retained editor rule, not a complete BCP 47 parser. Reject invalid input before scheduling a write and keep it editable.
- `GeneralSettings::language` in `crates/anima-core/src/settings.rs` is the stored string. `RuntimeHandle::update::<GeneralSettings>` in `crates/anima-runtime/src/settings.rs` edits the latest section. Do not normalize stored values on read or overwrite unrelated preferences. `shell.rs` reads the profile snapshot; `settings::apply_snapshot` reconciles untouched controls without replacing an unsaved language edit.
- **Language & Appearance** offers named requests, not translations. Check the selected code and the English fallback both before and after collapsing the choices. Launch applies the draft `language` to `GeneralSettings`; Setup Later does not. `voice-language` in `apps/anima/src/voice.rs` edits speech synthesis, not the interface.

### Change words, not identities

- Keep display text, accessible names/descriptions, keyboard hints and visible search aliases consistent. Preserve `Destination.id`, `Screen`, field keys, setup step IDs and persisted values. In `settings/search.rs`, `SearchItem::new` folds the title, description, category and keywords; internal route text alone cannot create a match.
- Format progress from the actual visible step sequence. Keep `Step … of …`, the named shortcut and the selected step aligned after pruning; never show literal placeholders. Keep user names, language codes and license text intact. Exercise long labels at phone widths and with assistive technology.
- For comparison only, `apps/flutter/lib/l10n/app_en.arb` is the English template and `app_localizations*.dart` is generated Flutter output. Neither supplies Rune strings. Do not regenerate Dart, copy retired connection labels or add a second language store to change native copy.

### Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test settings language
cargo test --locked -p anima-app --features ui-test --test settings-legacy-d general_language
```

Check invalid input produces no write, blank resets the request, valid codes survive a refresh, and English remains honestly identified. For copy-only changes review the actual visible and accessible labels; a saved locale alone is not translation or layout evidence.

