---
name: airi-i18n-localization
description: >-
  Trace Rune interface copy, requested language codes, English fallback, setup step labels and accessible names in apps/anima. Diagnose GeneralSettings language saves and distinguish interface language from speech or historical Flutter translations.
---

# Rune language preferences and interface copy

Start at `apps/anima/src/settings.rs` (`general_preferences`, `GeneralEditor`, `valid_locale`, `save_general`) and `apps/anima/src/onboarding.rs` (`STEPS`, `step_label`, `content`, `view`). Follow [AGENTS.md](../../../AGENTS.md) and [the local app contract](../../../ARCHITECTURE.md).

**Requested language is not a translation catalog.** Rune currently renders English literals. A saved `ja` or `fr-FR` is a preference, not evidence of translated menus. Keep the fallback visible; do not replace a valid request with `en` just because no matching translation ships.

## Trace the preference

- Search Settings for **locale** to reach **General Preferences → Language code**. The editor trims an explicit edit on Save. Blank requests the system default; otherwise use 2–3 ASCII letters followed by zero or more hyphen-separated 2–8 character ASCII alphanumeric subtags (for example `zh-Hant` or `es-419`). This is the retained editor rule, not a complete BCP 47 parser. Reject invalid input before scheduling a write and keep it editable.
- `GeneralSettings::language` in `crates/anima-core/src/settings.rs` is the stored string. `RuntimeHandle::update::<GeneralSettings>` in `crates/anima-runtime/src/settings.rs` edits the latest section. Do not normalize stored values on read or overwrite unrelated preferences. `shell.rs` reads the profile snapshot; `settings::apply_snapshot` reconciles untouched controls without replacing an unsaved language edit.
- **Language & Appearance** offers named requests, not translations. Check the selected code and the English fallback both before and after collapsing the choices. Launch applies the draft `language` to `GeneralSettings`; Setup Later does not. `voice-language` in `apps/anima/src/voice.rs` edits speech synthesis, not the interface.

## Change words, not identities

- Keep display text, accessible names/descriptions, keyboard hints and visible search aliases consistent. Preserve `Destination.id`, `Screen`, field keys, setup step IDs and persisted values. In `settings/search.rs`, `SearchItem::new` folds the title, description, category and keywords; internal route text alone cannot create a match.
- Format progress from the actual visible step sequence. Keep `Step … of …`, the named shortcut and the selected step aligned after pruning; never show literal placeholders. Keep user names, language codes and license text intact. Exercise long labels at phone widths and with assistive technology.
- For comparison only, `apps/flutter/lib/l10n/app_en.arb` is the English template and `app_localizations*.dart` is generated Flutter output. Neither supplies Rune strings. Do not regenerate Dart, copy retired connection labels or add a second language store to change native copy.

## Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test settings language
cargo test --locked -p anima-app --features ui-test --test settings-legacy-d general_language
```

Check invalid input produces no write, blank resets the request, valid codes survive a refresh, and English remains honestly identified. For copy-only changes review the actual visible and accessible labels; a saved locale alone is not translation or layout evidence.
