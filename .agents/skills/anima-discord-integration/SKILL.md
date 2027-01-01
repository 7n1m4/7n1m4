---
name: anima-discord-integration
description: >-
  Diagnose Rune Discord preference edits, write-only bot tokens, local
  invalidation and unavailable status. Use the typed anima-runtime projection,
  not the old lifecycle flag; no Discord connection or relay exists.
---

# Discord preferences, not a connection

Start with `discord_view` in `apps/anima/src/integrations.rs` and `RuntimeHandle::{discord_settings,save_discord,discord_status}` in `crates/anima-runtime/src/integrations.rs`. Follow [AGENTS.md](../../../AGENTS.md). No bot, gateway, voice, slash-command or remote execution engine is present.

## Trace a change

- Selecting `Page::Discord` loads local settings and status. `DiscordForm` edits the shared `DiscordSettingsView` from `crates/anima-core/src/settings.rs`. `DiscordSettings::public_view` constructs that projection field by field: `has_token` is a hint, not a credential or a writable preference. Do not add the secret-bearing section to the runtime's generic public settings interface.
- `save_discord` takes `DiscordEdit`. A blank or masked secure field keeps the existing token; a newly typed value replaces it; **Forget saved bot token** explicitly clears it. `take_secret` retires the input on submission. The runtime ignores the projection's `has_token`, validates choices and merges onto the stored object, preserving unknown siblings. Never log the patch, token or private storage errors.
- The four choice sets are execution `local/remote`, chat `followup/steer/collect`, voice `puppet/voicenote/none` and calls `classic/off`. Treat an older call mode as stored data, not a selectable provider. All are local preferences only. Neither `remote` nor `enabled` starts a relay or authorizes messaging, microphone or image access.
- On unexpected rollback, inspect `refresh`, `load_generation`, `discord_changed` and `discord_revision`. A stale load must not replace a dirty draft. The current `DiscordStatus.has_token` can update independently. A save blocks duplicate submissions and rereads authoritative settings on success. Confirm the token field is empty after saving, including after a second blank save.
- `save_discord_if_current` checks the revision before overwriting a draft’s source. Keep a rejected edit available after Back, but require a new secret decision. After a commit, a failed readback needs a read-only retry, not a second save. Compare the receipt with the authoritative status before showing success.

## Availability and comparison

`discord_status` reports `available: false`, `running: false` even with a token. `discord_start` consumes explicit local confirmation and returns `IntegrationError::Unavailable`; `discord_stop` revokes pending starts. Show the unavailable explanation, not a connected badge or working Start button.

For regression comparison only, `apps/flutter/lib/features/modules/discord_settings_patch.dart` defines `discordChoiceValues` and `buildDiscordPatch`; `modules_screen.dart` hosts `DiscordSectionEditor`. `crates/anima-daemon/src/core.rs::discord_set_running` toggled a flag, not a login. Never treat a legacy `discordRunning` key as proof of connectivity or restore an internal control channel.

Coordinator checks (temporary profile; no real token or external service):

- `cargo test --locked -p anima-app --features ui-test --test integrations discord_`
- `cargo test --locked -p anima-runtime --test integrations-legacy-b discord_`
- `cargo test --locked -p anima-runtime --test integrations-legacy-d discord_`
