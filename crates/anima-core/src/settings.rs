// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Typed settings sections with SQLite persistence.
//!
//! Each section is stored as a single JSON blob under the `airi-store`
//! settings table, keyed with the Electron app's `settings/<group>` namespace
//! (e.g. `settings/chat`, `settings/theme`, `settings/control-strip`). The
//! blob fields use the Electron/TS camelCase names so the shapes stay
//! recognizable to the original codebase.
//!
//! The Electron app persisted each setting under a flat key
//! (`settings/chat/send-mode`, ...); the desktop port stores one typed blob
//! per section instead. A 1:1 flat-key migration is intentionally out of
//! scope (desktop-only port). Missing fields use the defaults below. A
//! display projection is not a replacement for validating the stored row
//! before an edit; the runtime preserves existing extensions on writes.
//!
//! Saving emits [`crate::CoreEvent::SettingsChanged`] on the core broadcast
//! bus so Slint/UI layers can react without polling.

use anima_store::{Database, SettingsRepo};
use anyhow::Result;
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

use crate::CoreEvent;

/// A typed settings section persisted as one JSON blob under a single key.
pub trait SettingsSection: Serialize + DeserializeOwned + Default + Send + Sync {
    /// Storage key (Electron `settings/<group>` namespace).
    const KEY: &'static str;
}

/// Typed settings store wrapping [`SettingsRepo`].
///
/// Cheap to clone (shares the database and the event bus).
#[derive(Clone)]
pub struct SettingsStore {
    db: Database,
    repo: SettingsRepo,
    bus: broadcast::Sender<CoreEvent>,
}

impl SettingsStore {
    /// Create a settings store backed by `db`, broadcasting changes on `bus`.
    pub fn new(db: Database, bus: broadcast::Sender<CoreEvent>) -> Self {
        Self {
            db: db.clone(),
            repo: SettingsRepo::new(db),
            bus,
        }
    }

    /// Load a typed value by key; `Ok(None)` when unset.
    pub fn load_opt<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.repo.get(key)
    }

    /// Load a typed value by key, falling back to `T::default()` when unset.
    pub fn load<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T> {
        Ok(self.repo.get(key)?.unwrap_or_default())
    }

    /// Save a typed value under `key` and emit [`CoreEvent::SettingsChanged`].
    pub fn save<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.repo.set(key, value)?;
        self.notify_changed(key);
        Ok(())
    }

    /// Emit [`CoreEvent::SettingsChanged`] for `key` without writing.
    ///
    /// For callers that already persisted the section inside their own
    /// transaction (e.g. `onboarding.commit_starter`): re-saving here would
    /// be a redundant second write, so only the event is published.
    pub fn notify_changed(&self, key: &str) {
        let _ = self.bus.send(CoreEvent::SettingsChanged {
            key: key.to_string(),
        });
    }

    /// Load a typed section using its [`SettingsSection::KEY`].
    pub fn load_section<S: SettingsSection>(&self) -> Result<S> {
        self.load(S::KEY)
    }

    /// Save a typed section using its [`SettingsSection::KEY`].
    pub fn save_section<S: SettingsSection>(&self, value: &S) -> Result<()> {
        self.save(S::KEY, value)
    }

    /// Save two sections in one SQLite transaction and emit both change events.
    ///
    /// Used by the daemon's mirrored provider selection: a failed second write
    /// must not leave one view committed and the other stale.
    pub fn save_pair<T: Serialize, U: Serialize>(
        &self,
        first: (&str, &T),
        second: (&str, &U),
    ) -> Result<()> {
        let first_json = serde_json::to_string(first.1)?;
        let second_json = serde_json::to_string(second.1)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        self.db.with_connection(|conn| {
            let tx = conn.unchecked_transaction()?;
            for (key, json) in [(first.0, &first_json), (second.0, &second_json)] {
                let affected = tx.execute(
                    "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
                     on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at
                     where excluded.updated_at >= settings.updated_at",
                    rusqlite::params![key, json, now],
                )?;
                anyhow::ensure!(
                    affected > 0,
                    "setting `{key}` was not written: a newer value already exists"
                );
            }
            tx.commit()?;
            Ok(())
        })?;
        let _ = self.bus.send(CoreEvent::SettingsChanged {
            key: first.0.to_string(),
        });
        let _ = self.bus.send(CoreEvent::SettingsChanged {
            key: second.0.to_string(),
        });
        Ok(())
    }

    /// Delete a setting by key, emitting [`CoreEvent::SettingsChanged`]
    /// when a row was removed. Returns `true` when a row was removed.
    pub fn delete(&self, key: &str) -> Result<bool> {
        let removed = self.repo.delete(key)?;
        if removed {
            let _ = self.bus.send(CoreEvent::SettingsChanged {
                key: key.to_string(),
            });
        }
        Ok(removed)
    }

    /// List all setting keys, optionally filtered by prefix.
    pub fn list_keys(&self, prefix: Option<&str>) -> Result<Vec<String>> {
        self.repo.list_keys(prefix)
    }
}

fn default_mcp_transport() -> String {
    "stdio".to_string()
}

fn default_true() -> bool {
    true
}

// Externally tagged unit enums also accept objects such as {"single":null}.
// A stored choice is a string, not a nested object that an edit can flatten.
fn string_choice<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    struct Choice<T>(std::marker::PhantomData<T>);
    impl<'de, T: DeserializeOwned> serde::de::Visitor<'de> for Choice<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a settings choice string")
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<T, E> {
            T::deserialize(serde::de::value::StrDeserializer::new(value))
        }
    }
    deserializer.deserialize_str(Choice::<T>(std::marker::PhantomData))
}

// ============================================================================
// General
// ============================================================================

/// General app settings (`settings/general`).
///
/// Maps the flat Electron keys `settings/language`, `settings/disable-transitions`,
/// `settings/use-page-specific-transitions`, `settings/privacy/remote-sync-enabled`,
/// and `settings/websocket/secure-enabled` into one typed blob.
///
/// `autostart` (P8 lane 1) is an additive mirror of the OS-level autostart
/// state (XDG autostart `.desktop` on Linux, registry Run key on Windows,
/// LaunchAgent on macOS). The OS entry itself is managed by the desktop shell
/// (`DesktopController.setAutostart`); this field only persists the last
/// applied preference. It is deliberately not a new settings section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralSettings {
    /// Interface language; empty string means "use system default".
    #[serde(default)]
    pub language: String,
    /// Disable all page transition animations.
    #[serde(default = "default_true")]
    pub disable_transitions: bool,
    /// Use page-specific transitions instead of global ones.
    #[serde(default = "default_true")]
    pub use_page_specific_transitions: bool,
    /// Allow privacy-sensitive diagnostics to be synced remotely.
    #[serde(default)]
    pub remote_sync_enabled: bool,
    /// Use `wss://` (instead of `ws://`) for the built-in websocket server.
    #[serde(default)]
    pub websocket_secure_enabled: bool,
    /// Whether the app launches at OS login. Mirrors the OS-level entry;
    /// applied through the desktop shell, not by the settings store.
    #[serde(default)]
    pub autostart: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            language: String::new(),
            disable_transitions: true,
            use_page_specific_transitions: true,
            remote_sync_enabled: false,
            websocket_secure_enabled: false,
            autostart: false,
        }
    }
}

impl SettingsSection for GeneralSettings {
    const KEY: &'static str = "settings/general";
}

// ============================================================================
// Chat
// ============================================================================

/// How the chat input sends messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatSendMode {
    /// Plain `Enter` sends.
    #[default]
    Enter,
    /// `Ctrl+Enter` sends.
    CtrlEnter,
    /// Double-tap `Enter` sends.
    DoubleEnter,
}

/// How suggested/ghost prompts are accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatSuggestMode {
    /// Accept suggestion with `Enter`.
    Enter,
    /// Accept suggestion with `Ctrl+Enter`.
    CtrlEnter,
    /// Accept suggestion with a double `Enter`.
    #[default]
    DoubleEnter,
    /// Never suggest.
    Disabled,
}

/// Chat settings (`settings/chat`).
///
/// Maps the Electron keys `settings/chat/send-mode`,
/// `settings/chat/suggest-mode`, and
/// `settings/chat/stream-idle-timeout-ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSettings {
    /// Send shortcut.
    #[serde(default)]
    pub send_mode: ChatSendMode,
    /// Suggestion-accept shortcut.
    #[serde(default)]
    pub suggest_mode: ChatSuggestMode,
    /// Abort a streaming response after this many milliseconds of silence.
    #[serde(default = "default_stream_idle_timeout_ms")]
    pub stream_idle_timeout_ms: u64,
}

fn default_stream_idle_timeout_ms() -> u64 {
    600_000
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            send_mode: ChatSendMode::Enter,
            suggest_mode: ChatSuggestMode::DoubleEnter,
            stream_idle_timeout_ms: default_stream_idle_timeout_ms(),
        }
    }
}

impl SettingsSection for ChatSettings {
    const KEY: &'static str = "settings/chat";
}

// ============================================================================
// Theme
// ============================================================================

fn default_hue() -> f64 {
    220.44
}

fn default_chroma_multiplier() -> f64 {
    1.0
}

/// Theme color settings (`settings/theme`).
///
/// Maps the Electron keys `settings/theme/colors/hue`,
/// `settings/theme/colors/hue-dynamic`, and
/// `settings/theme/colors/chroma-multiplier`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    /// Primary accent hue in OKLCH degrees.
    #[serde(default = "default_hue")]
    pub hue: f64,
    /// Derive the accent hue dynamically from the active background image.
    #[serde(default)]
    pub hue_dynamic: bool,
    /// Chroma multiplier applied to the generated OKLCH colors (0.0–2.0).
    #[serde(default = "default_chroma_multiplier")]
    pub chroma_multiplier: f64,
    /// Dark mode (P2 Wave A additive; Electron keeps dark-only defaults).
    #[serde(default = "default_true")]
    pub dark: bool,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            hue: default_hue(),
            hue_dynamic: false,
            chroma_multiplier: default_chroma_multiplier(),
            dark: default_true(),
        }
    }
}

impl SettingsSection for ThemeSettings {
    const KEY: &'static str = "settings/theme";
}

impl ThemeSettings {
    /// Recover individual palette components for display from a decoded object.
    /// Never use this projection as an editable or restorable section: a bad
    /// stored member must still fail strict deserialization before a write.
    pub fn for_display(fields: &serde_json::Map<String, serde_json::Value>) -> Self {
        use serde_json::Value;

        let defaults = Self::default();
        Self {
            hue: fields
                .get("hue")
                .and_then(Value::as_f64)
                .unwrap_or(defaults.hue),
            hue_dynamic: fields
                .get("hueDynamic")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.hue_dynamic),
            chroma_multiplier: fields
                .get("chromaMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(defaults.chroma_multiplier),
            dark: fields
                .get("dark")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.dark),
        }
    }
}

// ============================================================================
// Control strip
// ============================================================================

/// Orientation of the control strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlStripOrientation {
    /// Horizontal strip.
    Horizontal,
    /// Vertical strip (default).
    #[default]
    Vertical,
}

/// Interaction mode of the stage when the control strip is in control.
///
/// Wire values match the Electron literals (`'positionMode'`, `'dragMode'`,
/// `'tactileMode'`, `'orbitMode'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ControlStripStageMode {
    /// Drag-positioning mode.
    #[serde(rename = "positionMode")]
    Position,
    /// Free-drag mode.
    #[serde(rename = "dragMode")]
    Drag,
    /// Tactile (default) mode.
    #[default]
    #[serde(rename = "tactileMode")]
    Tactile,
    /// Orbit-camera mode.
    #[serde(rename = "orbitMode")]
    Orbit,
}

/// Edge the strip docks to when collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlStripDockedEdge {
    /// Left edge.
    Left,
    /// Right edge (default).
    #[default]
    Right,
    /// Top edge.
    Top,
    /// Bottom edge.
    Bottom,
}

// A derived struct also accepts positional arrays. A strip edit must not
// silently turn these into objects and then write them back to the profile.
fn strip_object<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a control strip object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    deserializer.deserialize_map(Object::<T>(std::marker::PhantomData))
}

fn strip_buttons<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ControlStripButton>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Button(#[serde(deserialize_with = "strip_object")] ControlStripButton);

    Ok(Vec::<Button>::deserialize(deserializer)?
        .into_iter()
        .map(|button| button.0)
        .collect())
}

/// Free-floating strip position in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStripPosition {
    /// Horizontal offset in pixels.
    pub x: f64,
    /// Vertical offset in pixels.
    pub y: f64,
}

impl Default for ControlStripPosition {
    fn default() -> Self {
        Self { x: 20.0, y: 150.0 }
    }
}

/// One button in the control strip catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStripButton {
    /// Stable button id (e.g. `chat`, `actor-characters`).
    pub id: String,
    /// Whether the button is shown.
    pub enabled: bool,
    /// User-facing label.
    pub label: String,
    /// Icon class (Iconify).
    pub icon: String,
}

/// One entry in the canonical desktop control-strip button catalog.
///
/// This uses `&'static str` so the catalog can live in a `static`; the
/// persisted [`ControlStripButton`] owns its strings and is derived from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlStripButtonDef {
    /// Stable button id (e.g. `chat`, `actor-characters`).
    pub id: &'static str,
    /// User-facing label.
    pub label: &'static str,
    /// Icon class (Iconify).
    pub icon: &'static str,
    /// Whether the button is on the strip by default.
    pub enabled: bool,
}

impl ControlStripButtonDef {
    const fn new(id: &'static str, label: &'static str, icon: &'static str, enabled: bool) -> Self {
        Self {
            id,
            label,
            icon,
            enabled,
        }
    }
}

/// Catalog version written by the Electron app for `settings/control-strip/buttons`.
///
/// This is only for incompatible schema changes, not for catalog edits: the
/// TS store's `mergeButtons` treats any version other than v4/v5 as invalid
/// and resets every user's button arrangement to defaults (see the
/// `BUTTONS_CATALOG_VERSION` comment in the deleted
/// `packages/stage-ui/src/stores/settings/control-strip.ts`, web-death C3,
/// `f40c2d277`). The keyed merge appends/prunes defaults without wiping user
/// layouts, so do not bump this when adding buttons or changing defaults.
pub const CONTROL_STRIP_BUTTONS_VERSION: &str = "v5";

/// Canonical desktop control-strip button catalog, in display order.
///
/// Rust is the source of truth. The TS mirrors (`DEFAULT_BUTTONS` in the
/// deleted `packages/stage-ui/src/stores/settings/control-strip.ts` and
/// `DEFAULT_ORDER` in the deleted
/// `apps/stage-tamagotchi/src/renderer/pages/customizer.vue`, web-death
/// C1–C3) were retired with the Vue web tree; this catalog is now the only
/// copy. [`default_control_strip_buttons`] derives the persisted defaults
/// from this catalog, so its order and enabled flags are the shipped
/// behavior.
///
/// Do not bump [`CONTROL_STRIP_BUTTONS_VERSION`] when editing this list: the
/// keyed merge appends/prunes defaults without wiping user arrangements.
pub static CONTROL_STRIP_BUTTON_CATALOG: &[ControlStripButtonDef] = &[
    ControlStripButtonDef::new("chat", "Chat Toggle", "i-solar:chat-line-linear", true),
    ControlStripButtonDef::new(
        "actor-characters",
        "Characters",
        "i-solar:users-group-rounded-outline",
        true,
    ),
    ControlStripButtonDef::new("mic", "Microphone Toggle", "i-solar:muted-linear", true),
    ControlStripButtonDef::new(
        "stage",
        "Actor Stage",
        "i-solar:clapperboard-play-bold-duotone",
        true,
    ),
    ControlStripButtonDef::new(
        "stage-atmosphere",
        "Stage & Chat Theme",
        "i-solar:magic-stick-3-linear",
        true,
    ),
    ControlStripButtonDef::new(
        "caption",
        "Captions",
        "i-ph:closed-captioning-duotone",
        true,
    ),
    ControlStripButtonDef::new(
        "gemini-session",
        "Toggle Speech Session",
        "i-ph:sparkle",
        true,
    ),
    ControlStripButtonDef::new("settings", "Settings", "i-solar:settings-linear", true),
    ControlStripButtonDef::new(
        "layout",
        "Customize Control Strip",
        "i-solar:widget-linear",
        true,
    ),
    ControlStripButtonDef::new(
        "viewport-auto-hide",
        "Auto Hide / Always Show",
        "i-ph:eye-slash",
        true,
    ),
    ControlStripButtonDef::new(
        "gemini-witness",
        "Witness Vision Mode",
        "i-solar:camera-linear",
        false,
    ),
    ControlStripButtonDef::new(
        "gemini-frequency",
        "Proactive Interval",
        "i-solar:clock-circle-linear",
        false,
    ),
    ControlStripButtonDef::new(
        "gemini-tts",
        "TTS Output Toggle",
        "i-solar:volume-loud-linear",
        false,
    ),
    ControlStripButtonDef::new(
        "gemini-voice",
        "Voice Switch",
        "i-solar:user-speak-linear",
        false,
    ),
    ControlStripButtonDef::new(
        "gemini-schedule",
        "Respect Schedule",
        "i-solar:calendar-linear",
        false,
    ),
    ControlStripButtonDef::new(
        "gemini-grounding",
        "Google Search Grounding",
        "i-solar:global-linear",
        false,
    ),
    ControlStripButtonDef::new("actor-selfies", "Selfies", "i-solar:camera-linear", false),
    ControlStripButtonDef::new("workspace", "Workspace", "i-solar:code-square-linear", true),
    ControlStripButtonDef::new(
        "actor-all-emotions",
        "All Emotions",
        "i-solar:emoji-funny-square-linear",
        true,
    ),
    ControlStripButtonDef::new("actor-vfx", "VFX & Auras", "i-solar:fire-linear", true),
    ControlStripButtonDef::new(
        "actor-motion-playground",
        "Motion",
        "i-solar:walking-round-linear",
        true,
    ),
];

/// Default desktop (tamagotchi) control strip catalog, in display order.
pub fn default_control_strip_buttons() -> Vec<ControlStripButton> {
    CONTROL_STRIP_BUTTON_CATALOG
        .iter()
        .map(|def| ControlStripButton {
            id: def.id.to_string(),
            enabled: def.enabled,
            label: def.label.to_string(),
            icon: def.icon.to_string(),
        })
        .collect()
}

fn default_background_tint() -> String {
    ControlStripSettings::DEFAULT_BACKGROUND_TINT.to_owned()
}

fn default_buttons_version() -> String {
    CONTROL_STRIP_BUTTONS_VERSION.to_string()
}

fn default_buttons() -> Vec<ControlStripButton> {
    default_control_strip_buttons()
}

fn default_enabled_buttons() -> HashMap<String, bool> {
    HashMap::from([("stage".to_string(), true), ("caption".to_string(), true)])
}

/// Control strip settings (`settings/control-strip`).
///
/// Maps the Electron keys under `settings/control-strip/*` plus the related
/// flat keys `settings/stage-enabled`, `settings/chat-open`, and
/// `settings/caption-open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStripSettings {
    /// Strip orientation.
    #[serde(default, deserialize_with = "string_choice")]
    pub orientation: ControlStripOrientation,
    /// Stage interaction mode.
    #[serde(default, deserialize_with = "string_choice")]
    pub stage_mode: ControlStripStageMode,
    /// Whether the advanced positioning panel is open.
    #[serde(default)]
    pub advanced_positioning_open: bool,
    /// Whether the stage window is enabled (`settings/stage-enabled`).
    #[serde(default = "default_true")]
    pub stage_enabled: bool,
    /// Whether the chat panel is open (`settings/chat-open`).
    #[serde(default)]
    pub chat_open: bool,
    /// Whether the caption overlay is open (`settings/caption-open`).
    #[serde(default)]
    pub caption_open: bool,
    /// Background tint hex color.
    #[serde(default = "default_background_tint")]
    pub background_tint: String,
    /// Whether the strip is collapsed to its docked edge.
    #[serde(default)]
    pub collapsed: bool,
    /// Include the background in selfie captures.
    #[serde(default = "default_true")]
    pub selfie_include_bg: bool,
    /// Edge the strip docks to when collapsed.
    #[serde(default, deserialize_with = "string_choice")]
    pub docked_edge: ControlStripDockedEdge,
    /// Free-floating position in pixels.
    #[serde(default, deserialize_with = "strip_object")]
    pub position: ControlStripPosition,
    /// Strip button layout.
    #[serde(default = "default_buttons", deserialize_with = "strip_buttons")]
    pub buttons: Vec<ControlStripButton>,
    /// Catalog version of [`Self::buttons`].
    #[serde(default = "default_buttons_version")]
    pub buttons_version: String,
    /// Per-button enabled overrides for the strip, keyed by button id.
    ///
    /// Only the ids this build surfaces (`stage`, `caption`) are tracked;
    /// unknown ids are ignored. Defaults to both enabled.
    #[serde(default = "default_enabled_buttons")]
    pub enabled_buttons: HashMap<String, bool>,
    /// Avatar model ids favorited per character, keyed by card id (`global`
    /// when no card is active). Mirrors the TS per-character favorites map.
    #[serde(default)]
    pub avatar_favorites_by_char: HashMap<String, Vec<String>>,
    /// Voice favorites as `provider:voiceId` keys, oldest first (FIFO cap 3).
    #[serde(default)]
    pub voice_favorites: Vec<String>,
    /// Globally favorited character card ids, oldest first (FIFO cap 3).
    #[serde(default)]
    pub character_favorites_global: Vec<String>,
}

impl Default for ControlStripSettings {
    fn default() -> Self {
        Self {
            orientation: ControlStripOrientation::Vertical,
            stage_mode: ControlStripStageMode::Tactile,
            advanced_positioning_open: false,
            stage_enabled: true,
            chat_open: false,
            caption_open: false,
            background_tint: default_background_tint(),
            collapsed: false,
            selfie_include_bg: true,
            docked_edge: ControlStripDockedEdge::Right,
            position: ControlStripPosition::default(),
            buttons: default_control_strip_buttons(),
            buttons_version: default_buttons_version(),
            enabled_buttons: default_enabled_buttons(),
            avatar_favorites_by_char: HashMap::new(),
            voice_favorites: Vec::new(),
            character_favorites_global: Vec::new(),
        }
    }
}

impl SettingsSection for ControlStripSettings {
    const KEY: &'static str = "settings/control-strip";
}

enum ButtonShape {
    Editable,
    DisplayOnly,
    Invalid,
}

// Legacy rows may store just an id. Damaged decoration must not discard the
// first occurrence of a disabled action and re-enable it via a later alias.
fn complete_strip_button(row: &mut serde_json::Value) -> ButtonShape {
    use serde_json::Value;

    let Some(button) = row.as_object_mut() else {
        return ButtonShape::Invalid;
    };
    if button
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(|id| id.trim().is_empty())
    {
        return ButtonShape::Invalid;
    }
    match button.get("enabled") {
        Some(value) if !value.is_boolean() => return ButtonShape::Invalid,
        None => {
            button.insert("enabled".into(), Value::Bool(true));
        }
        Some(_) => (),
    }
    let mut shape = ButtonShape::Editable;
    for key in ["label", "icon"] {
        if let Some(value) = button.get(key) {
            if value.is_string() {
                continue;
            }
            shape = ButtonShape::DisplayOnly;
        }
        button.insert(key.to_owned(), Value::String(String::new()));
    }
    shape
}

impl ControlStripSettings {
    /// Tint used by both a missing preference and the stage controls reset.
    pub const DEFAULT_BACKGROUND_TINT: &'static str = "#171717";

    /// Complete omitted legacy button fields on a working copy for the editor.
    /// Reject malformed rows rather than dropping them. The caller must still
    /// validate the entire section and preserve the original on error.
    pub fn complete_button_metadata(
        fields: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        let Some(buttons) = fields.get_mut("buttons") else {
            return Ok(());
        };
        if buttons.as_array_mut().is_some_and(|rows| {
            rows.iter_mut()
                .all(|row| matches!(complete_strip_button(row), ButtonShape::Editable))
        }) {
            Ok(())
        } else {
            Err(serde::de::Error::custom("invalid control strip buttons"))
        }
    }

    /// Recover the visible dock without writing repairs to the profile. A
    /// malformed button cannot hide its valid siblings. An intentionally empty
    /// catalog is different from a list containing only unreadable entries.
    pub fn for_display(
        mut fields: serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<Self> {
        let mut read_only = false;
        fields.retain(|key, value| {
            let keep = match key.as_str() {
                "collapsed" | "chatOpen" | "captionOpen" | "stageEnabled" => value.is_boolean(),
                "backgroundTint" => value.is_string(),
                "dockedEdge" => {
                    value.is_string() && ControlStripDockedEdge::deserialize(&*value).is_ok()
                }
                "buttons" => value.as_array_mut().is_some_and(|rows| {
                    let empty = rows.is_empty();
                    rows.retain_mut(|row| {
                        let shape = complete_strip_button(row);
                        read_only |= !matches!(shape, ButtonShape::Editable);
                        !matches!(shape, ButtonShape::Invalid)
                    });
                    empty || !rows.is_empty()
                }),
                _ => true,
            };
            read_only |= !keep;
            keep
        });
        // Expand normally requires a successful write. Keep More reachable even
        // when this particular row cannot be edited, without changing storage.
        if read_only {
            fields.remove("collapsed");
        }
        Self::deserialize(serde_json::Value::Object(fields))
    }
}

// ============================================================================
// Cards
// ============================================================================

/// Card library settings (`settings/cards`).
///
/// [`Self::active_card_id`] is the file stem of the card the next chat
/// adopts, or the empty string meaning "no card selected". The chat lane
/// consumes the same key.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardsSettings {
    /// File stem of the active card; `""` = none.
    #[serde(default)]
    pub active_card_id: String,
}

impl SettingsSection for CardsSettings {
    const KEY: &'static str = "settings/cards";
}

// ============================================================================
// Stage model
// ============================================================================

/// Stage model settings (`settings/stage-model`).
///
/// Lane ① (stage scene) consumes the same section. [`Self::model_id`] is
/// a stable catalog id (empty = none) resolved by the daemon catalog, and
/// [`Self::catalog`] carries known descriptors.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageModelSettings {
    /// Stable catalog id of the selected model, or empty for "none".
    #[serde(default)]
    pub model_id: String,
    /// Known model descriptors.
    #[serde(default)]
    pub catalog: Vec<anima_types::CatalogDescriptor>,
}

impl SettingsSection for StageModelSettings {
    const KEY: &'static str = "settings/stage-model";
}

// ============================================================================
// Captions
// ============================================================================

fn default_captions_font_size() -> f64 {
    100.0
}

fn default_captions_opacity() -> f64 {
    20.0
}

fn default_captions_docking() -> String {
    // NOTICE: legacy caption strips dock to the bottom edge at startup
    // (`StageCaptionDocking.bottom`) until the user moves them.
    "bottom".to_string()
}

/// Caption layout mode (`settings/captions.layoutMode`).
///
/// Wire values match the TS `'single' | 'multi'` union: `single` shows only
/// the active spoken sentence, `multi` shows the whole dialog block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptionLayoutMode {
    /// Show only the sentence currently being spoken.
    #[default]
    Single,
    /// Show the full dialog block.
    Multi,
}

/// Pixel offset of the in-scene head-tethered caption plank from its head anchor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadTetheredCaptionOffset {
    /// Horizontal offset in pixels.
    pub x: f64,
    /// Vertical offset in pixels; negative values move the plank up.
    pub y: f64,
}

impl<'de> Deserialize<'de> for HeadTetheredCaptionOffset {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        // A derived struct Deserialize also accepts a sequence (`[0, -15]`),
        // which is not the persisted object shape and must fail closed.
        let value = serde_json::Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(serde::de::Error::custom(
                "headTetheredCaptionOffset must be an object",
            ));
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default = "default_head_tethered_caption_offset_x")]
            x: f64,
            #[serde(default = "default_head_tethered_caption_offset_y")]
            y: f64,
        }
        let raw: Raw = serde_json::from_value(value)
            .map_err(|error| serde::de::Error::custom(error.to_string()))?;
        Ok(Self { x: raw.x, y: raw.y })
    }
}

impl Default for HeadTetheredCaptionOffset {
    fn default() -> Self {
        Self {
            x: default_head_tethered_caption_offset_x(),
            y: default_head_tethered_caption_offset_y(),
        }
    }
}

/// Per-field defaults matter because `settings.set` shallow-merges nested
/// objects: a partial `{ "x": 12 }` must not reset `y` to `0.0`.
fn default_head_tethered_caption_offset_x() -> f64 {
    0.0
}

fn default_head_tethered_caption_offset_y() -> f64 {
    -15.0
}

fn default_head_tethered_caption_offset() -> HeadTetheredCaptionOffset {
    HeadTetheredCaptionOffset::default()
}

fn default_head_tethered_caption_follow_strength() -> f64 {
    100.0
}

/// Captions overlay settings (`settings/captions`).
///
/// `font_size` and `opacity` are percentages (`100` == 100%); consumers
/// divide by 100 to feed the overlay. `docking` is `top` | `bottom` |
/// `head` (alias of `bottom`) | `none` (overlay hidden).
///
/// The follow/layout/head-tether fields mirror the TS-only knobs in
/// `stores/settings/captions.ts`, which deliberately keeps them outside the
/// daemon bridge. The Rust section carries them so a client can later own
/// them without changing the wire shape. Head-tethered *rendering* stays
/// client-local (native Live2D head tracking); the daemon only persists the
/// numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionsSettings {
    /// Whether the caption overlay is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Font size percentage (50–200, 100 == base size).
    #[serde(default = "default_captions_font_size")]
    pub font_size: f64,
    /// Caption bar opacity percentage (0–100).
    #[serde(default = "default_captions_opacity")]
    pub opacity: f64,
    /// Docking edge: `top` | `bottom` | `head` | `none`.
    #[serde(default = "default_captions_docking")]
    pub docking: String,
    /// Mirror the stage window's show/hide state (desktop-only).
    #[serde(default = "default_true")]
    pub follow_stage_visibility: bool,
    /// Mirror the stage window's position (desktop-only).
    #[serde(default = "default_true")]
    pub follow_stage_position: bool,
    /// Whether to show the active sentence only or the full dialog block.
    #[serde(default, deserialize_with = "string_choice")]
    pub layout_mode: CaptionLayoutMode,
    /// Monotonic trigger used by clients to reset the caption panel; `0` means none.
    #[serde(default)]
    pub reset_trigger: u64,
    /// Enable the in-scene head-tethered caption plank (Live2D-only MVP).
    #[serde(default)]
    pub head_tethered_caption_enabled: bool,
    /// Pixel offset of the head-tethered plank from the head anchor.
    #[serde(default = "default_head_tethered_caption_offset")]
    pub head_tethered_caption_offset: HeadTetheredCaptionOffset,
    /// Strength of the head-tether perspective transform in percent (100 == full).
    #[serde(default = "default_head_tethered_caption_follow_strength")]
    pub head_tethered_caption_follow_strength: f64,
}

impl Default for CaptionsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            font_size: default_captions_font_size(),
            opacity: default_captions_opacity(),
            docking: default_captions_docking(),
            follow_stage_visibility: true,
            follow_stage_position: true,
            layout_mode: CaptionLayoutMode::Single,
            reset_trigger: 0,
            head_tethered_caption_enabled: false,
            head_tethered_caption_offset: HeadTetheredCaptionOffset::default(),
            head_tethered_caption_follow_strength: default_head_tethered_caption_follow_strength(),
        }
    }
}

impl SettingsSection for CaptionsSettings {
    const KEY: &'static str = "settings/captions";
}

// ============================================================================
// Stage window
// ============================================================================

/// Stage (pet) window visibility (`settings/stage-window`).
///
/// `visible` mirrors the stage window's last show/hide state so the
/// shell can restore it on startup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageWindowSettings {
    /// Whether the stage window should be visible.
    #[serde(default = "default_true")]
    pub visible: bool,
}

impl Default for StageWindowSettings {
    fn default() -> Self {
        Self { visible: true }
    }
}

impl SettingsSection for StageWindowSettings {
    const KEY: &'static str = "settings/stage-window";
}

// ============================================================================
// Model positioning
// ============================================================================

/// Model placement on the stage (`{x, y, scale}`).
///
/// Shared by [`PositioningSettings::models`] and [`SpineSettings::scale_pos`].
/// `x`/`y` are stage-space offsets; `scale` is a unitless multiplier.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PositionScale {
    /// Horizontal offset.
    #[serde(default)]
    pub x: f64,
    /// Vertical offset.
    #[serde(default)]
    pub y: f64,
    /// Scale multiplier (1.0 == 100%).
    #[serde(default = "default_one")]
    pub scale: f64,
}

impl Default for PositionScale {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
        }
    }
}

// NOTICE: persisted placement shapes fail closed on wrong shapes. A
// hand-rolled visitor keeps partial maps with defaults while rejecting
// sequences and scalars, unlike the derived visitor that accepts positional
// arrays. Unknown keys are ignored so future fields never brick a profile.
impl<'de> Deserialize<'de> for PositionScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PositionScaleVisitor;
        impl<'de> serde::de::Visitor<'de> for PositionScaleVisitor {
            type Value = PositionScale;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a placement object with optional x, y and scale numbers")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = PositionScale::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "x" => out.x = map.next_value::<f64>()?,
                        "y" => out.y = map.next_value::<f64>()?,
                        "scale" => out.scale = map.next_value::<f64>()?,
                        _ => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(out)
            }
        }
        deserializer.deserialize_map(PositionScaleVisitor)
    }
}

fn default_one() -> f64 {
    1.0
}

/// Positioning settings (`settings/positioning`).
///
/// Maps the Electron key `settings/positioning/models` — a map of model id
/// (or `<id>:dating-sim`) to placement. Empty map by default; missing
/// entries read as `{x: 0, y: 0, scale: 1}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PositioningSettings {
    /// Map of model id to placement.
    #[serde(default)]
    pub models: HashMap<String, PositionScale>,
}

impl SettingsSection for PositioningSettings {
    const KEY: &'static str = "settings/positioning";
}

// ============================================================================
// Spine
// ============================================================================

/// Spine settings (`settings/spine`).
///
/// Maps the Electron keys `settings/spine/max-fps`, `settings/spine/render-scale`,
/// `settings/spine/default-mix`, `settings/spine/idle-enabled`. `animation_speed`
/// and `scale_pos` are persisted here for the desktop port (the Electron app kept
/// `animationSpeed` in the runtime spine store and placement in the positioning
/// store; the pages edit them alongside the other spine knobs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpineSettings {
    /// Maximum render frames per second; 0 means unlimited.
    #[serde(default)]
    pub max_fps: u32,
    /// Render scale multiplier (device-pixel-ratio style).
    #[serde(default = "default_one")]
    pub render_scale: f64,
    /// Default mix (crossfade) duration in seconds when switching animations.
    #[serde(default = "default_spine_mix_duration")]
    pub mix_duration: f64,
    /// Playback speed multiplier for animations.
    #[serde(default = "default_one")]
    pub animation_speed: f64,
    /// Whether the idle animation loop is enabled.
    #[serde(default = "default_true")]
    pub idle_animation_enabled: bool,
    /// Placement of the spine model on the stage.
    #[serde(default)]
    pub scale_pos: PositionScale,
}

impl Default for SpineSettings {
    fn default() -> Self {
        Self {
            max_fps: 0,
            render_scale: 1.0,
            mix_duration: default_spine_mix_duration(),
            animation_speed: 1.0,
            idle_animation_enabled: true,
            scale_pos: PositionScale::default(),
        }
    }
}

fn default_spine_mix_duration() -> f64 {
    0.2
}

impl SettingsSection for SpineSettings {
    const KEY: &'static str = "settings/spine";
}

// ============================================================================
// MMD
// ============================================================================

/// MMD settings (`settings/mmd`).
///
/// Maps the Electron keys `settings/mmd/idle-enabled` and `settings/mmd/render-scale`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MmdSettings {
    /// Whether the idle animation loop is enabled.
    #[serde(default = "default_true")]
    pub mmd_idle_animation_enabled: bool,
    /// Render scale multiplier.
    #[serde(default = "default_one")]
    pub mmd_render_scale: f64,
}

impl Default for MmdSettings {
    fn default() -> Self {
        Self {
            mmd_idle_animation_enabled: true,
            mmd_render_scale: 1.0,
        }
    }
}

impl SettingsSection for MmdSettings {
    const KEY: &'static str = "settings/mmd";
}

// ============================================================================
// Live2D
// ============================================================================

/// Live2D settings (`settings/live2d`).
///
/// Maps the Electron keys `settings/live2d/disable-focus`,
/// `settings/live2d/follow-speed`, `settings/live2d/idle-animation-enabled`,
/// `settings/live2d/auto-blink-enabled`, `settings/live2d/force-auto-blink-enabled`,
/// `settings/live2d/shadow-enabled`, and `settings/live2d/max-fps`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Live2dSettings {
    /// Disable the focus (eye/head tracking) behavior.
    #[serde(default)]
    pub live2d_disable_focus: bool,
    /// Follow speed for eye/head tracking (0.0–1.0).
    #[serde(default = "default_live2d_follow_speed")]
    pub live2d_follow_speed: f64,
    /// Whether the idle animation loop is enabled.
    #[serde(default = "default_true")]
    pub live2d_idle_animation_enabled: bool,
    /// Whether auto-blink is enabled.
    #[serde(default = "default_true")]
    pub live2d_auto_blink_enabled: bool,
    /// Force auto-blink even when the model ships its own blink motion.
    #[serde(default)]
    pub live2d_force_auto_blink_enabled: bool,
    /// Whether the drop shadow is rendered.
    #[serde(default = "default_true")]
    pub live2d_shadow_enabled: bool,
    /// Maximum render frames per second; 0 means unlimited.
    #[serde(default)]
    pub live2d_max_fps: u32,
}

impl Default for Live2dSettings {
    fn default() -> Self {
        Self {
            live2d_disable_focus: false,
            live2d_follow_speed: default_live2d_follow_speed(),
            live2d_idle_animation_enabled: true,
            live2d_auto_blink_enabled: true,
            live2d_force_auto_blink_enabled: false,
            live2d_shadow_enabled: true,
            live2d_max_fps: 0,
        }
    }
}

fn default_live2d_follow_speed() -> f64 {
    0.5
}

impl SettingsSection for Live2dSettings {
    const KEY: &'static str = "settings/live2d";
}

// ============================================================================
// Audio device
// ============================================================================

/// Audio device settings (`settings/audio-device`).
///
/// Maps the Electron keys `settings/audio/input`, `settings/audio/input/enabled`,
/// and `settings/audio/output`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceSettings {
    /// `deviceId` of the selected audio input; empty means none/system default.
    #[serde(default)]
    pub selected_input_device: String,
    /// `deviceId` of the selected audio output; empty means none/system default.
    #[serde(default)]
    pub selected_output_device: String,
    /// Whether the microphone input stream is enabled.
    #[serde(default)]
    pub input_enabled: bool,
}

impl SettingsSection for AudioDeviceSettings {
    const KEY: &'static str = "settings/audio-device";
}

// ============================================================================
// User profile
// ============================================================================

fn default_user_profile_name() -> String {
    "Richy".to_string()
}

fn default_user_profile_description() -> String {
    "A hands-on, down-to-earth creator who loves building things from scratch. Prefers honest, direct conversation and cozy downtime after a long day of work.".to_string()
}

/// User profile settings (`settings/user-profile`).
///
/// Maps the Electron keys `settings/user-profile/name`,
/// `settings/user-profile/description`, `settings/user-profile/prompt`,
/// and `settings/user-profile/voice-profile-id`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfileSettings {
    /// Display name shown to the character.
    pub name: String,
    /// Free-text description of the user fed into the prompt.
    pub description: String,
    /// Extra system-prompt text appended for the user.
    pub prompt: String,
    /// Id of the selected voice profile; empty means none.
    pub voice_profile_id: String,
}

/// A profile field that only decodes from a JSON string.
///
/// NOTICE: persisted profile values fail closed on wrong types (numbers,
/// booleans, nulls and containers never coerce), mirroring the legacy
/// validation that keeps present values uncoerced and rejects the draft.
fn default_profile_name() -> RequiredText {
    RequiredText(default_user_profile_name())
}

fn default_profile_description() -> RequiredText {
    RequiredText(default_user_profile_description())
}

#[derive(Debug, Default)]
struct RequiredText(String);

impl<'de> Deserialize<'de> for RequiredText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // `String::deserialize` refuses nulls, numbers, booleans and
        // containers, so a wrong-typed stored value fails closed.
        Ok(Self(String::deserialize(deserializer)?))
    }
}

/// A stored voice-profile id: empty (unset) or `[A-Za-z0-9_-]+`.
///
/// NOTICE: composite `tenant:voice` and pipe-separated ids are rejected the
/// same way the legacy validator refused them before any settings write.
#[derive(Debug, Default, Deserialize)]
#[serde(try_from = "String")]
struct StoredVoiceProfileId(String);

impl TryFrom<String> for StoredVoiceProfileId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        // Opaque stored id: dots stay legal (`v-1_x.y`), while composite
        // separators `:`, `|`, `/` and whitespace stay rejected (legacy P0).
        if value.is_empty()
            || (value.len() <= 64
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
        {
            return Ok(Self(value));
        }
        Err(value)
    }
}

impl<'de> Deserialize<'de> for UserProfileSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Shape {
            #[serde(default = "default_profile_name")]
            name: RequiredText,
            #[serde(default = "default_profile_description")]
            description: RequiredText,
            #[serde(default)]
            prompt: RequiredText,
            #[serde(default)]
            voice_profile_id: StoredVoiceProfileId,
        }
        let shape = Shape::deserialize(deserializer)?;
        Ok(Self {
            name: shape.name.0,
            description: shape.description.0,
            prompt: shape.prompt.0,
            voice_profile_id: shape.voice_profile_id.0,
        })
    }
}

impl Default for UserProfileSettings {
    fn default() -> Self {
        Self {
            name: default_user_profile_name(),
            description: default_user_profile_description(),
            prompt: String::new(),
            voice_profile_id: String::new(),
        }
    }
}

impl SettingsSection for UserProfileSettings {
    const KEY: &'static str = "settings/user-profile";
}

// ============================================================================
// Local LLM (llama.cpp)
// ============================================================================

#[cfg(feature = "local-llm")]
fn default_local_llm_context_size() -> u32 {
    2048
}

#[cfg(feature = "local-llm")]
fn default_local_llm_temperature() -> f64 {
    0.8
}

#[cfg(feature = "local-llm")]
fn default_local_llm_max_tokens() -> u32 {
    512
}

/// Native in-process llama.cpp provider settings (`settings/local-llm`).
///
/// Consumed by `airi-core`'s provider resolution (`provider_id ==
/// "llama-cpp-local"`) to build a `llama.cpp` GGUF chat backend instead of
/// the OpenAI-compatible fallback in the static registry. `model_path` is
/// an absolute path to a `.gguf` file; the `AIRI_QT_LLAMA_MODEL`
/// environment variable, when set, overrides it. `gpu_layers` is llama.cpp's
/// `n_gpu_layers` (0 = all CPU, negative = offload all layers).
///
/// Gated on the `local-llm` feature (default OFF): builds without it
/// cannot serve `llama-cpp-local`, so the saved-settings surface is not
/// offered there either.
#[cfg(feature = "local-llm")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLlmSettings {
    /// Absolute path to the GGUF model file. Empty means "not configured".
    #[serde(default)]
    pub model_path: String,
    /// KV context window in tokens.
    #[serde(default = "default_local_llm_context_size")]
    pub context_size: u32,
    /// Sampling temperature.
    #[serde(default = "default_local_llm_temperature")]
    pub temperature: f64,
    /// Maximum tokens to generate per completion.
    #[serde(default = "default_local_llm_max_tokens")]
    pub max_tokens: u32,
    /// Layers to offload to the GPU (llama.cpp `n_gpu_layers`).
    #[serde(default)]
    pub gpu_layers: i32,
}

#[cfg(feature = "local-llm")]
impl Default for LocalLlmSettings {
    fn default() -> Self {
        Self {
            model_path: String::new(),
            context_size: default_local_llm_context_size(),
            temperature: default_local_llm_temperature(),
            max_tokens: default_local_llm_max_tokens(),
            gpu_layers: 0,
        }
    }
}

#[cfg(feature = "local-llm")]
impl SettingsSection for LocalLlmSettings {
    const KEY: &'static str = "settings/local-llm";
}

// ============================================================================
// Companion module sections (Vue module stores)
// ============================================================================

fn default_speech_rate() -> f64 {
    1.0
}

fn default_output_volume() -> f64 {
    1.0
}

fn default_speech_enabled() -> bool {
    true
}

fn default_speech_language() -> String {
    "en-US".to_string()
}

fn default_speech_noop_provider() -> String {
    "speech-noop".to_string()
}

fn default_auto_send_delay_ms() -> u64 {
    2000
}

fn default_vad_threshold() -> f64 {
    0.6
}

fn default_tap_to_talk() -> bool {
    true
}

fn default_context_window() -> u32 {
    1
}

fn default_prompt_shim_direct() -> String {
    "You are currently acting as a vision-capable stand-in for the main character. Keep your responses natural, in-character, and avoid any meta-commentary about \"analyzing\" or \"describing\" the image for the user. Just react to what you see as the character would.".to_string()
}

fn default_prompt_shim_forward() -> String {
    "You are an objective image analysis model. Analyze the provided image in the context of the conversation and the user's latest message. Describe the key visual details, subjects, actions, colors, text, or any specific elements mentioned or asked about by the user, so that the primary chat LLM can respond appropriately. Keep your analysis descriptive and objective, and avoid any conversational filler.".to_string()
}

fn default_witness_prompt() -> String {
    "Carefully observe the user's screen and describe any interesting or relevant details you see, focusing on things that might spark a conversation or help you understand the user's current context better. Stay in character.".to_string()
}

fn default_respect_schedule() -> bool {
    true
}

/// Provider/model selection for daemon chat sends (`settings/chat-provider`).
///
/// The daemon owns this section: clients mirror it read-only via
/// `settings.get('chat-provider')` and must never send selection fields in
/// `chat.send` (those fields are not part of the wire request).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProviderSettings {
    /// Active provider id; empty means env/first-enabled resolution.
    #[serde(default)]
    pub active_provider: String,
    /// Active model id; empty means the selected provider's stored model.
    #[serde(default)]
    pub active_model: String,
}

impl SettingsSection for ChatProviderSettings {
    const KEY: &'static str = "settings/chat-provider";
}

/// Deserialize an opaque settings object with `{}` when the field is absent.
///
/// A partial `settings.set` from a thin client omits fields entirely; `Value`
/// would otherwise deserialize a missing key into `Null`, and the next save
/// would persist `null` instead of the client's original object shape.
fn default_object() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn deserialize_object<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        Ok(default_object())
    } else {
        Ok(value)
    }
}

/// Provider/model selection for the consciousness (LLM) module
/// (`settings/consciousness`).
///
/// Mirrors the persisted keys `settings/consciousness/active-provider`,
/// `.../active-model`, and `.../active-custom-model`. Runtime-only store
/// state (model search query, expanded descriptions) stays client-local.
/// Credentials belong to the provider registry, never to this section.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsciousnessSettings {
    /// Active provider id; empty means no provider selected.
    #[serde(default)]
    pub active_provider: String,
    /// Active model id within the provider; empty means no model selected.
    #[serde(default)]
    pub active_model: String,
    /// Name of a custom model not present in the provider catalog.
    #[serde(default)]
    pub active_custom_model: String,
}

impl SettingsSection for ConsciousnessSettings {
    const KEY: &'static str = "settings/consciousness";
}

/// Speech (TTS) module settings (`settings/speech`).
///
/// Mirrors the primary persisted keys of `stores/modules/speech.ts`:
/// `active-provider`, `active-model`, `voice`, `output-volume`, `enabled`,
/// `pitch`, `rate`, `ssml-enabled`, `language`, and `voice-profiles`.
/// Voice profiles are kept as opaque JSON objects: their nested UST/effects
/// shape belongs to the client, and the daemon must not reinterpret it.
/// Playground text and runtime voice metadata/errors are not persisted here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechSettings {
    /// Active speech provider id (`speech-noop` by default).
    #[serde(default = "default_speech_noop_provider")]
    pub active_provider: String,
    /// Active speech model id; empty means the provider default.
    #[serde(default)]
    pub active_model: String,
    /// Active voice id; empty means the provider default.
    #[serde(default)]
    pub voice: String,
    /// Speech output volume (0.0–1.0 in the Vue UI).
    #[serde(default = "default_output_volume")]
    pub output_volume: f64,
    /// Master speech enable flag.
    #[serde(default = "default_speech_enabled")]
    pub enabled: bool,
    /// Voice pitch adjustment.
    #[serde(default)]
    pub pitch: f64,
    /// Voice rate adjustment.
    #[serde(default = "default_speech_rate")]
    pub rate: f64,
    /// BCP-47 language tag used for speech synthesis.
    #[serde(default = "default_speech_language")]
    pub language: String,
    /// Virtual voice profiles, stored verbatim as JSON objects.
    #[serde(default)]
    pub voice_profiles: Vec<serde_json::Value>,
}

impl Default for SpeechSettings {
    fn default() -> Self {
        Self {
            active_provider: default_speech_noop_provider(),
            active_model: String::new(),
            voice: String::new(),
            output_volume: default_output_volume(),
            enabled: true,
            pitch: 0.0,
            rate: default_speech_rate(),
            language: default_speech_language(),
            voice_profiles: Vec::new(),
        }
    }
}

impl SettingsSection for SpeechSettings {
    const KEY: &'static str = "settings/speech";
}

/// Hearing (STT) module settings (`settings/hearing`).
///
/// Mirrors the persisted keys of `stores/modules/hearing-store.ts`:
/// `active-provider`, `active-model`, `active-custom-model`,
/// `auto-send-enabled`, `auto-send-delay`, `detection-mode`, `tap-to-talk`,
/// `voice-input-mode`, and `vad-threshold`. Provider-specific device settings
/// are opaque JSON objects. Skipped: `settings/audio/input/owner` is a
/// runtime mic-capture ownership marker (stale owners are cleared at store
/// setup), and transcription drafts/in-flight flags are plain refs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HearingSettings {
    /// Active transcription provider id; empty means no provider selected.
    #[serde(default)]
    pub active_provider: String,
    /// Active transcription model id; empty means the provider default.
    #[serde(default)]
    pub active_model: String,
    /// Name of a custom model not present in the provider catalog.
    #[serde(default)]
    pub active_custom_model: String,
    /// Automatically send recognized speech as a chat message.
    #[serde(default = "default_true")]
    pub auto_send_enabled: bool,
    /// Delay before auto-sending recognized speech, in milliseconds.
    #[serde(default = "default_auto_send_delay_ms")]
    pub auto_send_delay: u64,
    /// Speech-endpoint detection mode (`vad` or `manual`).
    #[serde(default)]
    pub detection_mode: HearingDetectionMode,
    /// Tap-to-talk (one utterance) vs open-line capture.
    #[serde(default = "default_tap_to_talk")]
    pub tap_to_talk: bool,
    /// Voice input presentation (`dictation` or `voice-message`).
    #[serde(default)]
    pub voice_input_mode: VoiceInputMode,
    /// VAD sensitivity threshold.
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f64,
    /// Per-provider speech capture settings, stored verbatim.
    #[serde(default = "default_object", deserialize_with = "deserialize_object")]
    pub speech_provider_settings: serde_json::Value,
    /// Per-provider transcription settings, stored verbatim.
    #[serde(default = "default_object", deserialize_with = "deserialize_object")]
    pub transcription_provider_settings: serde_json::Value,
}

/// Hearing endpoint detection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HearingDetectionMode {
    /// Voice-activity detection segments speech automatically.
    #[default]
    Vad,
    /// The user starts and stops capture manually.
    Manual,
}

/// How recognized speech enters the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VoiceInputMode {
    /// Insert recognized text directly into the composer.
    #[default]
    Dictation,
    /// Present recognized text as a voice message.
    VoiceMessage,
}

impl Default for HearingSettings {
    fn default() -> Self {
        Self {
            active_provider: String::new(),
            active_model: String::new(),
            active_custom_model: String::new(),
            auto_send_enabled: true,
            auto_send_delay: default_auto_send_delay_ms(),
            detection_mode: HearingDetectionMode::Vad,
            tap_to_talk: true,
            voice_input_mode: VoiceInputMode::Dictation,
            vad_threshold: default_vad_threshold(),
            speech_provider_settings: serde_json::Value::Object(serde_json::Map::new()),
            transcription_provider_settings: serde_json::Value::Object(serde_json::Map::new()),
        }
    }
}

impl SettingsSection for HearingSettings {
    const KEY: &'static str = "settings/hearing";
}

/// Vision (VLM) module settings (`settings/vision`).
///
/// Mirrors the persisted keys of `stores/modules/vision.ts`: `strategy`,
/// `active-provider`, `active-model`, `context-window`, `prompt-shim`,
/// `prompt-shim-forward`, `witness-enabled`, `witness-prompt`, and
/// `respect-schedule`. `active-advanced` is an opaque provider-options map.
/// Skipped: `settings/vision/last-heartbeat` is an ephemeral cross-window
/// capture throttle, and capture status/drafts are plain refs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionSettings {
    /// Vision pipeline: direct image response or forward to the chat LLM.
    #[serde(default)]
    pub strategy: VisionStrategy,
    /// Active vision provider id; empty means no provider selected.
    #[serde(default)]
    pub active_provider: String,
    /// Active vision model id; empty means the provider default.
    #[serde(default)]
    pub active_model: String,
    /// Number of images included in the context.
    #[serde(default = "default_context_window")]
    pub context_window: u32,
    /// Provider-specific vision options, stored verbatim.
    #[serde(default = "default_object", deserialize_with = "deserialize_object")]
    pub active_advanced: serde_json::Value,
    /// System prompt for the direct vision strategy.
    #[serde(default = "default_prompt_shim_direct")]
    pub prompt_shim: String,
    /// System prompt for the forward-to-LLM strategy.
    #[serde(default = "default_prompt_shim_forward")]
    pub prompt_shim_forward: String,
    /// Allow the proactivity heartbeat to trigger ambient captures.
    #[serde(default)]
    pub witness_enabled: bool,
    /// Prompt used for proactive ambient vision captures.
    #[serde(default = "default_witness_prompt")]
    pub witness_prompt: String,
    /// Respect the active card's heartbeat schedule for ambient captures.
    #[serde(default = "default_respect_schedule")]
    pub respect_schedule: bool,
}

/// Vision pipeline strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VisionStrategy {
    /// The vision model answers directly.
    #[default]
    Direct,
    /// The vision model describes the image for the chat LLM.
    Forward,
}

impl Default for VisionSettings {
    fn default() -> Self {
        Self {
            strategy: VisionStrategy::Direct,
            active_provider: String::new(),
            active_model: String::new(),
            context_window: default_context_window(),
            active_advanced: serde_json::Value::Object(serde_json::Map::new()),
            prompt_shim: default_prompt_shim_direct(),
            prompt_shim_forward: default_prompt_shim_forward(),
            witness_enabled: false,
            witness_prompt: default_witness_prompt(),
            respect_schedule: true,
        }
    }
}

impl SettingsSection for VisionSettings {
    const KEY: &'static str = "settings/vision";
}

// ============================================================================
// MCP servers
// ============================================================================

/// One daemon-owned MCP server configuration (`settings/mcp/<name>`).
///
/// Mirrors the TS `McpServerConfig` union in one flat, fully-defaulted shape:
/// stdio servers use `transport: "stdio"` (or omit it) with `command`/`args`/
/// `env`, HTTP servers use `transport: "http"` with `url`/`headers`. `token`
/// is the bearer credential accepted by the daemon's MCP client builder. All
/// three credential-bearing fields (`env`, `headers`, `token`) are masked by
/// the daemon before they are returned over RPC.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerSettings {
    /// Transport: `stdio` (default) or `http`.
    #[serde(default = "default_mcp_transport")]
    pub transport: String,
    /// Executable for a stdio server (empty when unset).
    #[serde(default)]
    pub command: String,
    /// Working directory for a stdio server.
    #[serde(default)]
    pub cwd: String,
    /// Endpoint for an HTTP server (empty when unset).
    #[serde(default)]
    pub url: String,
    /// Command-line arguments for a stdio server.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables passed to a stdio server. Values are secrets.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// HTTP headers sent to an HTTP server. Values are secrets.
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Bearer token for an HTTP server secret. Never echoed on the wire.
    #[serde(default)]
    pub token: String,
    /// Whether the daemon may connect to this server.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// MCP server configuration section (`settings/mcp`), keyed by server name.
pub type McpSettings = HashMap<String, McpServerSettings>;

impl SettingsSection for McpSettings {
    const KEY: &'static str = "settings/mcp";
}

// ============================================================================
// Discord
// ============================================================================

fn default_discord_execution_mode() -> String {
    "local".to_string()
}

fn default_discord_chat_mode() -> String {
    "followup".to_string()
}

fn default_discord_voice_mode() -> String {
    "puppet".to_string()
}

fn default_discord_voice_call() -> String {
    "off".to_string()
}

/// Discord bot settings (`settings/discord`).
///
/// Mirrors the persisted keys of `stores/modules/discord.ts`: `enabled`,
/// `token`, `executionMode`, `ownerUsername`, `ownerUserId`,
/// `lastRegisteredVersion`, `chatMode`, `voiceMode`, `voiceCall`,
/// `visionEnabled`, and `dmsEnabled`. Runtime connection status, event logs and
/// collect batches stay client-local. The bot token is a credential: it is
/// accepted on a gated `settings.set` but never returned by `settings.get`
/// (see [`DiscordSettingsView`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordSettings {
    /// Whether the bot should be started by a client that owns the gateway.
    #[serde(default)]
    pub enabled: bool,
    /// Bot token. Write-only: never projected onto any wire reply.
    #[serde(default)]
    pub token: String,
    /// `local` (gateway runs in the client) or `remote` (cloud relay).
    #[serde(default = "default_discord_execution_mode")]
    pub execution_mode: String,
    /// Owner display name, used for allow-list checks.
    #[serde(default)]
    pub owner_username: String,
    /// Owner Discord user id, used for allow-list checks.
    #[serde(default)]
    pub owner_user_id: String,
    /// Command-registration version last acknowledged by the client.
    #[serde(default)]
    pub last_registered_version: u64,
    /// How inbound messages enter chat: `followup`, `steer`, or `collect`.
    #[serde(default = "default_discord_chat_mode")]
    pub chat_mode: String,
    /// How voice turns are handled: `puppet`, `voicenote`, or `none`.
    #[serde(default = "default_discord_voice_mode")]
    pub voice_mode: String,
    /// Voice transport: `classic`, `gemini`, or `off`.
    #[serde(default = "default_discord_voice_call")]
    pub voice_call: String,
    /// Forward image attachments to the vision pipeline.
    #[serde(default = "default_true")]
    pub vision_enabled: bool,
    /// Accept direct messages from non-owner users.
    #[serde(default)]
    pub dms_enabled: bool,
}

impl Default for DiscordSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            token: String::new(),
            execution_mode: default_discord_execution_mode(),
            owner_username: String::new(),
            owner_user_id: String::new(),
            last_registered_version: 0,
            chat_mode: default_discord_chat_mode(),
            voice_mode: default_discord_voice_mode(),
            voice_call: default_discord_voice_call(),
            vision_enabled: true,
            dms_enabled: false,
        }
    }
}

impl SettingsSection for DiscordSettings {
    const KEY: &'static str = "settings/discord";
}

/// Secret-free view of [`DiscordSettings`] returned by `settings.get('discord')`.
///
/// This is built field-by-field rather than by serializing the stored section
/// and redacting strings: Discord `MT...` tokens are not matched by the audit
/// redactor's patterns, so the only safe policy is to omit the token from the
/// output shape entirely. [`Self::has_token`] lets a thin client show whether
/// a credential is configured without ever receiving its value.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordSettingsView {
    /// Whether the bot should be started by a client that owns the gateway.
    pub enabled: bool,
    /// `local` (gateway runs in the client) or `remote` (cloud relay).
    pub execution_mode: String,
    /// Owner display name.
    pub owner_username: String,
    /// Owner Discord user id.
    pub owner_user_id: String,
    /// Command-registration version last acknowledged by the client.
    pub last_registered_version: u64,
    /// How inbound messages enter chat.
    pub chat_mode: String,
    /// How voice turns are handled.
    pub voice_mode: String,
    /// Voice transport.
    pub voice_call: String,
    /// Forward image attachments to the vision pipeline.
    pub vision_enabled: bool,
    /// Accept direct messages from non-owner users.
    pub dms_enabled: bool,
    /// Whether a non-empty bot token is stored, without revealing it.
    pub has_token: bool,
}

impl DiscordSettings {
    /// Project into the secret-free wire view. The raw token is never copied.
    pub fn public_view(&self) -> DiscordSettingsView {
        DiscordSettingsView {
            enabled: self.enabled,
            execution_mode: self.execution_mode.clone(),
            owner_username: self.owner_username.clone(),
            owner_user_id: self.owner_user_id.clone(),
            last_registered_version: self.last_registered_version,
            chat_mode: self.chat_mode.clone(),
            voice_mode: self.voice_mode.clone(),
            voice_call: self.voice_call.clone(),
            vision_enabled: self.vision_enabled,
            dms_enabled: self.dms_enabled,
            has_token: !self.token.trim().is_empty(),
        }
    }
}

// ============================================================================
// Onboarding V3
// ============================================================================

fn default_onboarding_user_description() -> &'static str {
    "A hands-on, down-to-earth creator who loves building things from scratch. Prefers honest, direct conversation and cozy downtime after a long day of work."
}

fn default_onboarding_vision_prompt_direct() -> &'static str {
    "You are currently acting as a vision-capable stand-in for the main character. Keep your responses natural, in-character, and avoid any meta-commentary about \"analyzing\" or \"describing\" the image for the user. Just react to what you see as the character would."
}

fn default_onboarding_vision_prompt_forward() -> &'static str {
    "You are an objective image analysis model. Analyze the provided image in the context of the conversation and the user's latest message. Describe the key visual details, subjects, actions, colors, text, or any specific elements mentioned or asked about by the user, so that the primary chat LLM can respond appropriately. Keep your analysis descriptive and objective, and avoid any conversational filler."
}

/// Module bundle for one V3 archetype, mirroring `ARCHETYPE_MODULE_PRESETS`
/// in `useOnboardingV3Draft.ts`. Unknown ids use the `casual` bundle.
pub fn onboarding_module_preset(archetype: &str) -> serde_json::Value {
    let (hearing, speech, thinking, emotions, memory, vision, proactivity, artistry, tools) =
        match archetype {
            "quiet" => (false, false, false, false, true, false, false, false, true),
            "muse" => (false, true, true, true, true, true, false, true, false),
            "copilot" => (true, true, true, false, true, false, true, false, true),
            "roommate" => (false, true, true, true, true, false, true, false, false),
            "swiss-army" | "performer" => (true, true, true, true, true, true, true, true, true),
            _ => (true, true, true, true, true, true, false, false, false),
        };
    serde_json::json!({
        "hearing": hearing,
        "speech": speech,
        "thinking": thinking,
        "emotions": emotions,
        "memory": memory,
        "vision": vision,
        "screen": false,
        "proactivity": proactivity,
        "artistry": artistry,
        "tools": tools,
    })
}

/// Shallow-overlay two JSON objects; `null` in `incoming` is ignored.
fn overlay_json(base: &mut serde_json::Value, incoming: &serde_json::Value) {
    if let (Some(base), Some(incoming)) = (base.as_object_mut(), incoming.as_object()) {
        for (key, value) in incoming {
            if !value.is_null() {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Factory defaults of `onboarding/v3-draft`, minus every credential field.
///
/// Split into three `json!` blocks: one literal with all ~60 keys exceeds the
/// crate's default macro recursion limit.
fn default_onboarding_v3_draft() -> serde_json::Value {
    let mut draft = serde_json::json!({
        "architecture": "local",
        "experienceArchetype": "casual",
        "modules": onboarding_module_preset("casual"),
        "userName": default_user_profile_name(),
        "userDescription": default_onboarding_user_description(),
        "userGender": "male",
        "pacingPreset": "balanced",
        "subconsciousAsides": true,
        "visionProvider": "",
        "visionModel": "",
        "visionStrategy": "direct",
        "visionPromptShimDirect": default_onboarding_vision_prompt_direct(),
        "visionPromptShimForward": default_onboarding_vision_prompt_forward(),
        "artistryProvider": "pollinations",
        "artistryModel": "",
        "artistryDirectorEnabled": true,
        "artistryDirectorTarget": "assistant",
        "screenWatcherEnabled": true,
        "screenWatcherMode": "voice-and-bubble",
        "screenWatcherTier": "lightweight",
        "screenWatcherInterval": 2000,
    });
    overlay_json(
        &mut draft,
        &serde_json::json!({
            "heartbeatsEnabled": true,
            "heartbeatsInterval": 5,
            "operatingScheduleEnabled": true,
            "wakeUpTime": "09:00",
            "bedTime": "22:00",
            "pauseOnAfk": true,
            "afkMinutes": 5,
            "sensorGroundingEnabled": true,
            "salienceGatingEnabled": true,
            "heartbeatsContextWindowHistory": true,
            "heartbeatsContextSystemLoad": true,
            "heartbeatsContextUsageMetrics": true,
            "eventLedgerEnabled": true,
            "eventLedgerSampleDepth": 6,
            "eventLedgerDomains": ["vision", "tools", "chat", "memory", "discord"],
            "smartSilenceDirectiveEnabled": true,
            "memoryShortTermEnabled": true,
            "memoryShortTermWindowSize": 3,
            "memoryShortTermTokenBudget": 1000,
            "memoryLongTermJournalEnabled": true,
        }),
    );
    overlay_json(
        &mut draft,
        &serde_json::json!({
            "memoryLifetimeEnabled": true,
            "memoryLifetimeTier": "relational",
            "memoryDreamStateEnabled": true,
            "mcpWebSearchEnabled": false,
            "mcpFilesystemEnabled": false,
            "toolMotionGeneratorEnabled": false,
            "toolScreenshotEnabled": false,
            "toolTerminalEnabled": false,
            "toolMusicEnabled": false,
            "toolCustomMcpEnabled": false,
            "artistryImageJournalToolEnabled": false,
            "personaCardId": "relu",
            "personaSource": "creator",
            "sttProvider": "whisper-local",
            "sttModel": "onnx-community/whisper-tiny",
            "sttTriggerKey": "Caps",
            "ttsProvider": "kokoro-local",
            "ttsModel": "q4",
            "ttsVoiceId": "af_bella",
        }),
    );
    draft
}

fn onboarding_text<'a>(map: &'a serde_json::Map<String, serde_json::Value>, key: &str) -> &'a str {
    map.get(key).and_then(|value| value.as_str()).unwrap_or("")
}

/// Drop userinfo from a URL so a custom endpoint survives a daemon round-trip
/// without carrying embedded credentials. Non-URL values pass through.
fn sanitize_onboarding_url(value: serde_json::Value) -> serde_json::Value {
    let Some(url) = value.as_str() else {
        return value;
    };
    let Some((scheme, rest)) = url.split_once("://") else {
        return value;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some((_, host)) = rest[..end].rsplit_once('@') else {
        return value;
    };
    serde_json::json!(format!("{scheme}://{host}{}", &rest[end..]))
}

/// Remove wizard credentials and endpoint userinfo without filling defaults.
/// Use this on sparse draft writes as well as on the normalized section.
pub fn scrub_onboarding_draft(draft: &mut serde_json::Map<String, serde_json::Value>) {
    // NOTICE: `providers::strip_secret_config_keys` cannot be used here: it
    // removes any key ending in `key`, which would delete `sttTriggerKey`
    // (a keyboard key name, not a credential). Scrub the TS draft's known
    // credential fields explicitly; these four names mirror the credential
    // fields of `OnboardingV3DraftState` in `useOnboardingV3Draft.ts`.
    for key in ["llmApiKey", "artistryApiKey"] {
        draft.remove(key);
    }
    // Endpoints are user configuration, not credentials: keep them but strip
    // embedded userinfo so a `https://user:pass@host` draft cannot leak it.
    for key in ["llmBaseUrl", "artistryComfyServerUrl"] {
        if let Some(value) = draft.remove(key) {
            draft.insert(key.to_string(), sanitize_onboarding_url(value));
        }
    }
}

/// Apply the TS store's backwards-compatibility shims to a draft blob.
fn normalize_onboarding_draft(draft: &mut serde_json::Value) {
    let Some(map) = draft.as_object_mut() else {
        return;
    };
    scrub_onboarding_draft(map);

    // TS folds only a falsy archetype to `casual` and the legacy `performer`
    // id to `swiss-army`; unknown future ids must survive a daemon round-trip.
    let archetype = match onboarding_text(map, "experienceArchetype") {
        "" => "casual".to_string(),
        "performer" => "swiss-army".to_string(),
        other => other.to_string(),
    };
    map.insert(
        "experienceArchetype".to_string(),
        serde_json::json!(&archetype),
    );
    map.insert(
        "architecture".to_string(),
        serde_json::json!(if onboarding_text(map, "architecture") == "cloud" {
            "cloud"
        } else {
            "local"
        }),
    );

    let mut modules = match map.remove("modules") {
        Some(serde_json::Value::Object(modules)) => modules,
        _ => serde_json::Map::new(),
    };
    // Only an *authored* legacy sensory flag fans out to the split modules;
    // when it is missing, the archetype preset below supplies their defaults.
    if let Some(sensory) = modules.get("sensory").and_then(|value| value.as_bool()) {
        if !modules.contains_key("screen") {
            modules.insert("screen".to_string(), serde_json::json!(sensory));
        }
        if !modules.contains_key("proactivity") {
            modules.insert("proactivity".to_string(), serde_json::json!(sensory));
        }
    }
    if let serde_json::Value::Object(preset) = onboarding_module_preset(&archetype) {
        for (key, value) in preset {
            modules.entry(key).or_insert(value);
        }
    }
    map.insert("modules".to_string(), serde_json::Value::Object(modules));

    if onboarding_text(map, "personaCardId").is_empty() {
        map.insert("personaCardId".to_string(), serde_json::json!("relu"));
        map.insert("personaSource".to_string(), serde_json::json!("creator"));
    }
    // Do not coerce malformed text into an editable name, route or model ID.
    // An explicit empty string is still meaningful (in particular: no vessel).
    for key in [
        "userName",
        "userDescription",
        "userPrompt",
        "companionName",
        "vesselDisplayModelId",
        "llmProvider",
        "llmModel",
        "ttsVoiceId",
        "ttsModel",
        "sttModel",
    ] {
        if map.get(key).is_some_and(|value| !value.is_string()) {
            map.remove(key);
        }
    }
    if !map
        .get("pacingPreset")
        .is_some_and(serde_json::Value::is_string)
    {
        map.insert("pacingPreset".into(), "balanced".into());
    }
    // Missing fields already received factory defaults. Only migrate legacy
    // placeholders: a user can intentionally clear either field.
    if onboarding_text(map, "userName") == "User" {
        map.insert("userName".to_string(), default_user_profile_name().into());
    }
    if onboarding_text(map, "userDescription") == "An observer/manager of this stage." {
        map.insert(
            "userDescription".to_string(),
            serde_json::json!(default_onboarding_user_description()),
        );
    }
}

fn deserialize_onboarding_draft<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut incoming = serde_json::Value::deserialize(deserializer)?;
    let mut draft = default_onboarding_v3_draft();
    let (Some(fields), Some(defaults)) = (incoming.as_object_mut(), draft.as_object_mut()) else {
        return Ok(draft);
    };
    // Restore selectors before overlaying factory preferences. A padded primary
    // stays verbatim; a whitespace-only primary without a usable alias means
    // leave the existing speech/hearing route alone at launch.
    for (primary, alias) in [
        ("ttsProvider", "speechProvider"),
        ("sttProvider", "hearingProvider"),
    ] {
        if onboarding_text(fields, primary).trim().is_empty() {
            let legacy = onboarding_text(fields, alias).trim();
            if !legacy.is_empty() {
                fields.insert(primary.into(), legacy.into());
            } else if onboarding_text(fields, primary).is_empty() {
                fields.remove(primary);
            }
        }
    }
    if !matches!(
        onboarding_text(fields, "ttsProvider").trim(),
        "" | "kokoro-local"
    ) {
        defaults.remove("ttsModel");
        defaults.remove("ttsVoiceId");
    }
    if !matches!(
        onboarding_text(fields, "sttProvider").trim(),
        "" | "whisper-local"
    ) {
        defaults.remove("sttModel");
    }
    // The selected archetype supplies missing modules, never the casual defaults.
    defaults.remove("modules");
    defaults.extend(
        std::mem::take(fields)
            .into_iter()
            .filter(|(_, value)| !value.is_null()),
    );
    normalize_onboarding_draft(&mut draft);
    Ok(draft)
}

fn serialize_onboarding_draft<S>(
    draft: &serde_json::Value,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let mut draft = draft.clone();
    if let Some(map) = draft.as_object_mut() {
        scrub_onboarding_draft(map);
    }
    draft.serialize(serializer)
}

/// First-run V3 onboarding state (`settings/onboarding`).
///
/// The three fields keep the original V3 storage names. The draft is an
/// extensible JSON object: its
/// ~90 wizard-owned fields belong to the setup UI, and only provider *ids*
/// (provider/model/voice) are persisted — credential fields are scrubbed on
/// both read and write. [`Self::completed`] and [`Self::skipped`] mirror
/// `onboarding/v3-completed` / `onboarding/v3-skipped`; older V1/V2 flags are
/// deliberately not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnboardingSettings {
    /// In-flight wizard draft keyed `onboarding/v3-draft`.
    #[serde(
        rename = "onboarding/v3-draft",
        default = "default_onboarding_v3_draft",
        deserialize_with = "deserialize_onboarding_draft",
        serialize_with = "serialize_onboarding_draft"
    )]
    pub draft: serde_json::Value,
    /// Explicit V3 completion flag keyed `onboarding/v3-completed`.
    #[serde(rename = "onboarding/v3-completed", default)]
    pub completed: bool,
    /// Explicit V3 dismissal flag keyed `onboarding/v3-skipped`.
    #[serde(rename = "onboarding/v3-skipped", default)]
    pub skipped: bool,
}

impl Default for OnboardingSettings {
    fn default() -> Self {
        Self {
            draft: default_onboarding_v3_draft(),
            completed: false,
            skipped: false,
        }
    }
}

impl SettingsSection for OnboardingSettings {
    const KEY: &'static str = "settings/onboarding";
}

// ============================================================================
// Dating sim
// ============================================================================

fn default_dating_sim_context_depth() -> i64 {
    6
}

fn default_dating_sim_game_mode() -> String {
    "goal_driven".to_string()
}

fn default_dating_sim_max_score() -> i64 {
    15
}

fn default_dating_sim_max_turns() -> i64 {
    18
}

fn default_dating_sim_scenery_route() -> String {
    "inherit".to_string()
}

/// Dating sim settings (`settings/dating-sim`).
///
/// Mirrors the persisted keys of the dating-sim store: intimacy gating,
/// auto ticks, branching choices, lightning rounds, inline captions, context
/// depth, game mode, choice-weight display, score/turn caps, and scenery
/// routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatingSimSettings {
    /// Whether intimacy gating is enabled.
    #[serde(default = "default_true")]
    pub intimacy_gating: bool,
    /// Whether auto ticks are enabled.
    #[serde(default = "default_true")]
    pub auto_ticks: bool,
    /// Whether branching choices are enabled.
    #[serde(default = "default_true")]
    pub branching_choices: bool,
    /// Whether lightning rounds are enabled.
    #[serde(default)]
    pub lightning_rounds: bool,
    /// Whether inline captions are shown.
    #[serde(default = "default_true")]
    pub inline_caption: bool,
    /// Number of context messages included.
    #[serde(default = "default_dating_sim_context_depth")]
    pub context_depth: i64,
    /// Game mode: `open_ended` or `goal_driven`.
    #[serde(default = "default_dating_sim_game_mode")]
    pub game_mode: String,
    /// Whether choice weights are shown.
    #[serde(default)]
    pub show_choice_weights: bool,
    /// Maximum score.
    #[serde(default = "default_dating_sim_max_score")]
    pub max_score: i64,
    /// Maximum turns.
    #[serde(default = "default_dating_sim_max_turns")]
    pub max_turns: i64,
    /// Scenery routing: `background` | `widget` | `bg_widget` | `inherit`.
    #[serde(default = "default_dating_sim_scenery_route")]
    pub scenery_route: String,
}

impl Default for DatingSimSettings {
    fn default() -> Self {
        Self {
            intimacy_gating: true,
            auto_ticks: true,
            branching_choices: true,
            lightning_rounds: false,
            inline_caption: true,
            context_depth: 6,
            game_mode: "goal_driven".to_string(),
            show_choice_weights: false,
            max_score: 15,
            max_turns: 18,
            scenery_route: "inherit".to_string(),
        }
    }
}

impl SettingsSection for DatingSimSettings {
    const KEY: &'static str = "settings/dating-sim";
}

// ============================================================================
// Wave-6 sections: Factorio / Twitter
// ============================================================================

fn default_factorio_port() -> u16 {
    34197
}

/// Factorio gaming module settings (`settings/factorio`).
///
/// Mirrors the persisted keys of `gaming-module-factory.ts`:
/// `settings/factorio/enabled`, `server-address`, `server-port`, `username`.
/// `server_port` is nullable in TS; the daemon stores `0` for "unset"
/// (the factory's `configured` check treats `null` as not configured).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactorioSettings {
    /// Whether the Factorio module is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Game server address (host or IP), empty when unset.
    #[serde(default)]
    pub server_address: String,
    /// Game server port; 0 means unset (TS `null`).
    #[serde(default = "default_factorio_port")]
    pub server_port: u16,
    /// In-game username.
    #[serde(default)]
    pub username: String,
}

impl Default for FactorioSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            server_address: String::new(),
            server_port: default_factorio_port(),
            username: String::new(),
        }
    }
}

impl SettingsSection for FactorioSettings {
    const KEY: &'static str = "settings/factorio";
}

/// X (Twitter) module settings (`settings/twitter`).
///
/// Mirrors the persisted keys of `stores/modules/twitter.ts`: `enabled`,
/// `api-key`, `api-secret`, `access-token`, `access-token-secret`. All four
/// credential fields are write-only over the wire: accepted on a gated
/// `settings.set` but never returned by `settings.get` (see
/// [`TwitterSettingsView`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitterSettings {
    /// Whether the X module is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Consumer API key. Write-only.
    #[serde(default)]
    pub api_key: String,
    /// Consumer API secret. Write-only.
    #[serde(default)]
    pub api_secret: String,
    /// User access token. Write-only.
    #[serde(default)]
    pub access_token: String,
    /// User access-token secret. Write-only.
    #[serde(default)]
    pub access_token_secret: String,
}

impl SettingsSection for TwitterSettings {
    const KEY: &'static str = "settings/twitter";
}

/// Secret-free view of [`TwitterSettings`] returned by `settings.get('twitter')`.
///
/// Built field-by-field so credential values never enter the output shape;
/// the `has_*` flags let a thin client show whether each credential is
/// configured without receiving it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitterSettingsView {
    /// Whether the X module is enabled.
    pub enabled: bool,
    /// Whether a non-empty API key is stored.
    pub has_api_key: bool,
    /// Whether a non-empty API secret is stored.
    pub has_api_secret: bool,
    /// Whether a non-empty access token is stored.
    pub has_access_token: bool,
    /// Whether a non-empty access-token secret is stored.
    pub has_access_token_secret: bool,
}

impl TwitterSettings {
    /// Project into the secret-free wire view. Credential values are never copied.
    pub fn public_view(&self) -> TwitterSettingsView {
        TwitterSettingsView {
            enabled: self.enabled,
            has_api_key: !self.api_key.trim().is_empty(),
            has_api_secret: !self.api_secret.trim().is_empty(),
            has_access_token: !self.access_token.trim().is_empty(),
            has_access_token_secret: !self.access_token_secret.trim().is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    // FIFO cap is enforced by the TS client, so this helper only builds test
    // fixtures; it is deliberately test-local rather than a production path.
    const FAVORITES_FIFO_CAP: usize = 3;

    fn push_fifo_favorite(favorites: &mut Vec<String>, id: String) {
        if favorites.len() >= FAVORITES_FIFO_CAP {
            favorites.remove(0);
        }
        favorites.push(id);
    }

    #[test]
    fn mcp_server_defaults_match_ts_shape() {
        let server: McpServerSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(server.transport, "stdio");
        assert_eq!(server.cwd, "");
        assert!(server.enabled);
        let with_cwd: McpServerSettings =
            serde_json::from_value(serde_json::json!({ "cwd": "/srv/mcp" })).unwrap();
        assert_eq!(with_cwd.cwd, "/srv/mcp");
    }

    #[test]
    fn discord_section_defaults_and_token_free_projection() {
        assert_eq!(DiscordSettings::KEY, "settings/discord");
        let defaults = DiscordSettings::default();
        assert!(!defaults.enabled);
        assert_eq!(defaults.execution_mode, "local");
        assert_eq!(defaults.chat_mode, "followup");
        assert_eq!(defaults.voice_mode, "puppet");
        assert_eq!(defaults.voice_call, "off");
        assert!(defaults.vision_enabled);
        assert!(!defaults.dms_enabled);

        // A partial blob from a thin client fills the rest from defaults.
        let partial: DiscordSettings = serde_json::from_value(serde_json::json!({
            "token": "MT-DISCORD-SECRET",
            "enabled": true,
            "chatMode": "steer"
        }))
        .unwrap();
        assert_eq!(partial.chat_mode, "steer");
        assert!(partial.vision_enabled);

        let view = serde_json::to_value(partial.public_view()).unwrap();
        assert!(
            view.get("token").is_none(),
            "projection must not contain token"
        );
        assert!(!view.to_string().contains("MT-DISCORD-SECRET"));
        assert_eq!(view["hasToken"], true);
        assert_eq!(view["enabled"], true);
        assert_eq!(view["chatMode"], "steer");
        assert_eq!(view["executionMode"], "local");

        let empty_view = serde_json::to_value(DiscordSettings::default().public_view()).unwrap();
        assert_eq!(empty_view["hasToken"], false);
    }

    fn open_db(dir: &tempfile::TempDir) -> Database {
        Database::open(&dir.path().join("settings.sqlite")).unwrap()
    }

    fn store_and_rx(db: Database) -> (SettingsStore, broadcast::Receiver<CoreEvent>) {
        let (tx, rx) = broadcast::channel(16);
        (SettingsStore::new(db, tx), rx)
    }

    #[test]
    fn section_defaults_round_trip() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        let chat = store.load_section::<ChatSettings>().unwrap();
        assert_eq!(chat, ChatSettings::default());
        assert_eq!(chat.send_mode, ChatSendMode::Enter);
        assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
        assert_eq!(chat.stream_idle_timeout_ms, 600_000);

        let theme = store.load_section::<ThemeSettings>().unwrap();
        assert_eq!(theme.hue, 220.44);
        assert_eq!(theme.chroma_multiplier, 1.0);
        assert!(!theme.hue_dynamic);
        assert!(theme.dark);

        store
            .save(
                "settings/chat",
                &serde_json::json!({
                    "suggestMode": "disabled", "streamIdleTimeoutMs": 7500
                }),
            )
            .unwrap();
        store
            .save(
                "settings/theme",
                &serde_json::json!({
                    "dark": false, "chromaMultiplier": 0.5
                }),
            )
            .unwrap();
        let chat = store.load_section::<ChatSettings>().unwrap();
        assert_eq!(chat.send_mode, ChatSendMode::Enter);
        assert_eq!(chat.suggest_mode, ChatSuggestMode::Disabled);
        assert_eq!(chat.stream_idle_timeout_ms, 7500);
        let theme = store.load_section::<ThemeSettings>().unwrap();
        assert_eq!(theme.hue, 220.44);
        assert!(!theme.hue_dynamic);
        assert_eq!(theme.chroma_multiplier, 0.5);
        assert!(!theme.dark);
    }

    #[test]
    fn save_section_persists_and_broadcasts() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, mut rx) = store_and_rx(db);

        let chat = ChatSettings {
            send_mode: ChatSendMode::CtrlEnter,
            stream_idle_timeout_ms: 123_456,
            ..ChatSettings::default()
        };
        store.save_section(&chat).unwrap();

        // Broadcast fires with the section key.
        match rx.try_recv() {
            Ok(CoreEvent::SettingsChanged { key }) => assert_eq!(key, "settings/chat"),
            other => panic!("expected SettingsChanged for settings/chat, got {other:?}"),
        }
        // And the value survives a reload.
        let reloaded = store.load_section::<ChatSettings>().unwrap();
        assert_eq!(reloaded.send_mode, ChatSendMode::CtrlEnter);
        assert_eq!(reloaded.stream_idle_timeout_ms, 123_456);
    }

    #[test]
    fn save_pair_invalid_second_writes_neither() {
        struct InvalidSecond;

        impl serde::Serialize for InvalidSecond {
            fn serialize<S>(&self, _: S) -> std::result::Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                Err(serde::ser::Error::custom("invalid second value"))
            }
        }

        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, mut rx) = store_and_rx(db);

        let result = store.save_pair(
            ("settings/chat", &ChatSettings::default()),
            ("settings/theme", &InvalidSecond),
        );

        assert!(result.is_err());
        assert!(store
            .load_opt::<serde_json::Value>("settings/chat")
            .unwrap()
            .is_none());
        assert!(store
            .load_opt::<serde_json::Value>("settings/theme")
            .unwrap()
            .is_none());
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn delete_broadcasts_settings_changed() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, mut rx) = store_and_rx(db);

        store
            .save(
                "settings/chat",
                &serde_json::json!({ "sendMode": "ctrl-enter" }),
            )
            .unwrap();
        let _ = rx.try_recv();

        assert!(store.delete("settings/chat").unwrap());
        match rx.try_recv() {
            Ok(CoreEvent::SettingsChanged { key }) => assert_eq!(key, "settings/chat"),
            other => panic!("expected SettingsChanged for settings/chat, got {other:?}"),
        }
        assert!(store
            .load_opt::<serde_json::Value>("settings/chat")
            .unwrap()
            .is_none());

        // Deleting an absent key removes nothing and emits nothing.
        assert!(!store.delete("settings/chat").unwrap());
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn partial_json_falls_back_to_defaults() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        store
            .save(
                "settings/chat",
                &serde_json::json!({ "sendMode": "ctrl-enter" }),
            )
            .unwrap();
        let chat = store.load_section::<ChatSettings>().unwrap();
        assert_eq!(chat.send_mode, ChatSendMode::CtrlEnter);
        // Untouched fields get defaults.
        assert_eq!(chat.stream_idle_timeout_ms, 600_000);
        assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    }

    #[test]
    fn nested_patch_retains_sibling_state() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        let chat = ChatSettings {
            send_mode: ChatSendMode::Enter,
            ..ChatSettings::default()
        };
        let theme = ThemeSettings {
            hue: 42.0,
            hue_dynamic: true,
            ..ThemeSettings::default()
        };
        store.save_section(&chat).unwrap();
        store.save_section(&theme).unwrap();

        // Patch only the first sibling's nested field, as a partial client
        // `settings.set` would.
        let mut patched = serde_json::to_value(&chat).unwrap();
        overlay_json(
            &mut patched,
            &serde_json::json!({ "sendMode": "ctrl-enter" }),
        );
        store
            .save_section(&serde_json::from_value::<ChatSettings>(patched).unwrap())
            .unwrap();

        assert_eq!(
            store.load_section::<ChatSettings>().unwrap().send_mode,
            ChatSendMode::CtrlEnter,
        );
        assert_eq!(store.load_section::<ThemeSettings>().unwrap(), theme);
    }

    #[test]
    fn list_keys_and_delete() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        store.save_section(&GeneralSettings::default()).unwrap();
        store.save_section(&ChatSettings::default()).unwrap();
        let keys = store.list_keys(Some("settings/")).unwrap();
        assert_eq!(
            keys,
            vec!["settings/chat".to_string(), "settings/general".to_string()]
        );

        assert!(store.delete("settings/general").unwrap());
        assert!(!store.delete("settings/general").unwrap());
    }

    #[test]
    fn control_strip_defaults_and_wire_format() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        let strip = store.load_section::<ControlStripSettings>().unwrap();
        assert_eq!(strip.orientation, ControlStripOrientation::Vertical);
        assert_eq!(strip.stage_mode, ControlStripStageMode::Tactile);
        assert_eq!(strip.docked_edge, ControlStripDockedEdge::Right);
        assert_eq!(strip.position, ControlStripPosition { x: 20.0, y: 150.0 });
        assert_eq!(strip.buttons_version, "v5");
        assert_eq!(
            strip
                .buttons
                .iter()
                .map(|b| b.id.as_str())
                .collect::<Vec<_>>(),
            CONTROL_STRIP_BUTTON_CATALOG
                .iter()
                .map(|d| d.id)
                .collect::<Vec<_>>(),
        );
        assert_eq!(strip.buttons.iter().filter(|b| !b.enabled).count(), 7);
        assert_eq!(strip.buttons.iter().filter(|b| b.enabled).count(), 14);

        // Wire format uses the Electron literals.
        let json = serde_json::to_value(&strip).unwrap();
        assert_eq!(json["stageMode"], "tactileMode");
        assert_eq!(json["orientation"], "vertical");
        assert_eq!(json["dockedEdge"], "right");

        // Round-trip through the store.
        store.save_section(&strip).unwrap();
        let reloaded = store.load_section::<ControlStripSettings>().unwrap();
        assert_eq!(reloaded, strip);
    }

    #[test]
    fn damaged_dock_stays_reachable_without_granting_an_editor_write() {
        use serde_json::{json, Map, Value};

        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));
        let key = "settings/control-strip";
        for row in [
            json!({"id":3}),
            json!({"id":" "}),
            json!({"id":"mic","enabled":"true"}),
            json!(["chat", true, "Chat", "icon"]),
        ] {
            let corrupt = json!({
                "collapsed":true, "dockedEdge":"left", "backgroundTint":"#123456",
                "buttons":[row, {"id":"actor"}, {"id":"caption","enabled":false}]
            });
            store.save(key, &corrupt).unwrap();
            let fields = store.load::<Map<String, Value>>(key).unwrap();
            let display = ControlStripSettings::for_display(fields).unwrap();
            assert!(!display.collapsed, "Expand would need a rejected write");
            assert_eq!(display.docked_edge, ControlStripDockedEdge::Left);
            assert_eq!(display.background_tint, "#123456");
            assert_eq!(
                display
                    .buttons
                    .iter()
                    .map(|row| (row.id.as_str(), row.enabled))
                    .collect::<Vec<_>>(),
                [("actor", true), ("caption", false)]
            );
            let mut edit = store.load::<Map<String, Value>>(key).unwrap();
            assert!(ControlStripSettings::complete_button_metadata(&mut edit).is_err());
            assert_eq!(store.load::<Value>(key).unwrap(), corrupt);
        }
        store
            .save(
                key,
                &json!({"collapsed":true,"buttons":[
                    {"id":"actor","enabled":false,"icon":42}, {"id":"actor-characters"}
                ]}),
            )
            .unwrap();
        let damaged = ControlStripSettings::for_display(store.load(key).unwrap()).unwrap();
        assert!(!damaged.collapsed);
        assert_eq!(damaged.buttons[0].id, "actor");
        assert!(!damaged.buttons[0].enabled);
        let mut edit = store.load::<Map<String, Value>>(key).unwrap();
        assert!(ControlStripSettings::complete_button_metadata(&mut edit).is_err());

        store
            .save(key, &json!({"collapsed":true,"buttons":[{"id":"actor"}]}))
            .unwrap();
        let mut fields = store.load::<Map<String, Value>>(key).unwrap();
        ControlStripSettings::complete_button_metadata(&mut fields).unwrap();
        let editable = ControlStripSettings::deserialize(Value::Object(fields)).unwrap();
        assert!(editable.collapsed && editable.buttons[0].enabled);
        let visible = ControlStripSettings::for_display(store.load(key).unwrap()).unwrap();
        assert_eq!(
            visible, editable,
            "a valid sparse dock can still expand normally"
        );
    }

    #[test]
    fn positional_controls_and_object_choices_cannot_be_rewritten_as_valid_fields() {
        use serde_json::json;

        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));
        for malformed in [
            json!({"orientation":{"vertical":null}}),
            json!({"stageMode":{"dragMode":null}}),
            json!({"dockedEdge":{"left":null}}),
            json!({"position":[1,2]}),
            json!({"buttons":[["chat",false,"Chat","icon"]]}),
        ] {
            store.save("settings/control-strip", &malformed).unwrap();
            assert!(
                store.load_section::<ControlStripSettings>().is_err(),
                "{malformed}"
            );
        }
        store
            .save("settings/captions", &json!({"layoutMode":{"single":null}}))
            .unwrap();
        assert!(store.load_section::<CaptionsSettings>().is_err());
    }

    #[test]
    fn control_strip_favorites_default_to_empty() {
        let strip = ControlStripSettings::default();
        assert!(strip.avatar_favorites_by_char.is_empty());
        assert!(strip.voice_favorites.is_empty());
        assert!(strip.character_favorites_global.is_empty());

        // Older persisted blobs lack all three keys and must still load.
        let legacy: ControlStripSettings =
            serde_json::from_str(r#"{"orientation":"vertical","buttonsVersion":"v5"}"#).unwrap();
        assert!(legacy.avatar_favorites_by_char.is_empty());
        assert!(legacy.voice_favorites.is_empty());
        assert!(legacy.character_favorites_global.is_empty());
    }

    #[test]
    fn fifo_favorite_push_evicts_oldest_at_cap() {
        let mut favorites = vec!["a".to_string(), "b".to_string()];
        push_fifo_favorite(&mut favorites, "c".to_string());
        assert_eq!(favorites, ["a", "b", "c"]);
        push_fifo_favorite(&mut favorites, "d".to_string());
        assert_eq!(favorites, ["b", "c", "d"]);
        assert!(favorites.len() <= FAVORITES_FIFO_CAP);
    }

    #[test]
    fn control_strip_favorites_serde_round_trip() {
        let mut strip = ControlStripSettings::default();
        strip.avatar_favorites_by_char.insert(
            "card-a".to_string(),
            vec!["model-1".to_string(), "model-2".to_string()],
        );
        for id in [
            "provider:voice-1",
            "provider:voice-2",
            "provider:voice-3",
            "provider:voice-4",
        ] {
            push_fifo_favorite(&mut strip.voice_favorites, id.to_string());
        }
        for id in ["card-a", "card-b", "card-c", "card-d"] {
            push_fifo_favorite(&mut strip.character_favorites_global, id.to_string());
        }

        let json = serde_json::to_value(&strip).unwrap();
        assert_eq!(
            json["avatarFavoritesByChar"],
            serde_json::json!({ "card-a": ["model-1", "model-2"] })
        );
        assert_eq!(
            json["voiceFavorites"],
            serde_json::json!(["provider:voice-2", "provider:voice-3", "provider:voice-4"])
        );
        assert_eq!(
            json["characterFavoritesGlobal"],
            serde_json::json!(["card-b", "card-c", "card-d"])
        );

        let reloaded: ControlStripSettings = serde_json::from_value(json).unwrap();
        assert_eq!(reloaded, strip);
    }

    #[test]
    fn general_and_theme_wire_format() {
        let general = serde_json::to_value(GeneralSettings::default()).unwrap();
        assert_eq!(general["disableTransitions"], true);
        assert_eq!(general["websocketSecureEnabled"], false);

        let theme_json = r#"{"hue": 100.0, "hueDynamic": true}"#;
        let theme: ThemeSettings = serde_json::from_str(theme_json).unwrap();
        assert_eq!(theme.hue, 100.0);
        assert!(theme.hue_dynamic);
        assert_eq!(theme.chroma_multiplier, 1.0);
    }
    #[test]
    fn stage_sections_wire_format() {
        let model = StageModelSettings::default();
        assert_eq!(model.model_id, "");
        let json = serde_json::to_value(&model).unwrap();
        assert_eq!(json["modelId"], "");

        let captions = CaptionsSettings::default();
        assert!(captions.enabled);
        assert_eq!(captions.font_size, 100.0);
        assert_eq!(captions.opacity, 20.0);
        // Ledger 787/788: captions default to the bottom dock, not none.
        assert_eq!(captions.docking, "bottom");
        let json = serde_json::to_value(&captions).unwrap();
        assert_eq!(json["fontSize"], 100.0);
        assert_eq!(json["docking"], "bottom");

        let window = StageWindowSettings::default();
        assert!(window.visible);

        // Control strip enabled-buttons map round-trips and defaults on.
        let strip = ControlStripSettings::default();
        assert_eq!(strip.enabled_buttons.get("stage"), Some(&true));
        assert_eq!(strip.enabled_buttons.get("caption"), Some(&true));
        let json = serde_json::to_value(&strip).unwrap();
        assert_eq!(json["enabledButtons"]["stage"], true);
    }

    #[test]
    fn stage_sections_round_trip_and_keys() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        assert_eq!(StageModelSettings::KEY, "settings/stage-model");
        assert_eq!(CaptionsSettings::KEY, "settings/captions");
        assert_eq!(StageWindowSettings::KEY, "settings/stage-window");

        store
            .save_section(&CaptionsSettings {
                enabled: false,
                font_size: 150.0,
                opacity: 40.0,
                docking: "bottom".to_string(),
                ..CaptionsSettings::default()
            })
            .unwrap();
        let captions = store.load_section::<CaptionsSettings>().unwrap();
        assert!(!captions.enabled);
        assert_eq!(captions.docking, "bottom");

        store
            .save_section(&StageWindowSettings { visible: false })
            .unwrap();
        let window = store.load_section::<StageWindowSettings>().unwrap();
        assert!(!window.visible);
    }

    /// airi-oj6v: a legacy blob holding only the original four fields must
    /// load the follow/layout/head-tether knobs from their documented TS
    /// defaults.
    #[test]
    fn captions_legacy_blob_uses_documented_defaults() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));

        store
            .save(
                CaptionsSettings::KEY,
                &serde_json::json!({
                    "enabled": false,
                    "fontSize": 125.0,
                    "opacity": 50.0,
                    "docking": "top",
                }),
            )
            .unwrap();

        let captions = store.load_section::<CaptionsSettings>().unwrap();
        assert!(!captions.enabled);
        assert_eq!(captions.font_size, 125.0);
        assert_eq!(captions.opacity, 50.0);
        assert_eq!(captions.docking, "top");
        assert!(captions.follow_stage_visibility);
        assert!(captions.follow_stage_position);
        assert_eq!(captions.layout_mode, CaptionLayoutMode::Single);
        assert_eq!(captions.reset_trigger, 0);
        assert!(!captions.head_tethered_caption_enabled);
        assert_eq!(
            captions.head_tethered_caption_offset,
            HeadTetheredCaptionOffset { x: 0.0, y: -15.0 }
        );
        assert_eq!(captions.head_tethered_caption_follow_strength, 100.0);

        // The defaults are emitted with the exact camelCase TS keys.
        let json = serde_json::to_value(CaptionsSettings::default()).unwrap();
        assert_eq!(json["followStageVisibility"], true);
        assert_eq!(json["followStagePosition"], true);
        assert_eq!(json["layoutMode"], "single");
        assert_eq!(json["resetTrigger"], serde_json::json!(0));
        assert_eq!(json["headTetheredCaptionEnabled"], false);
        assert_eq!(
            json["headTetheredCaptionOffset"],
            serde_json::json!({ "x": 0.0, "y": -15.0 })
        );
        assert_eq!(json["headTetheredCaptionFollowStrength"], 100.0);
    }

    /// airi-oj6v: every new field survives a save/load round trip and uses
    /// the camelCase names of the TS settings store.
    #[test]
    fn captions_full_blob_round_trips_every_field() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));

        let full = CaptionsSettings {
            enabled: false,
            font_size: 150.0,
            opacity: 80.0,
            docking: "head".to_string(),
            follow_stage_visibility: false,
            follow_stage_position: false,
            layout_mode: CaptionLayoutMode::Multi,
            reset_trigger: 1_700_000_000_123,
            head_tethered_caption_enabled: true,
            head_tethered_caption_offset: HeadTetheredCaptionOffset { x: 12.5, y: -30.0 },
            head_tethered_caption_follow_strength: 65.0,
        };
        store.save_section(&full).unwrap();
        assert_eq!(store.load_section::<CaptionsSettings>().unwrap(), full);

        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(json["followStageVisibility"], false);
        assert_eq!(json["followStagePosition"], false);
        assert_eq!(json["layoutMode"], "multi");
        assert_eq!(
            json["resetTrigger"],
            serde_json::json!(1_700_000_000_123u64)
        );
        assert_eq!(json["headTetheredCaptionEnabled"], true);
        assert_eq!(json["headTetheredCaptionOffset"]["x"], 12.5);
        assert_eq!(json["headTetheredCaptionOffset"]["y"], -30.0);
        assert_eq!(json["headTetheredCaptionFollowStrength"], 65.0);

        // A full JSON blob from a client deserializes back into the same shape.
        let from_json: CaptionsSettings = serde_json::from_value(json).unwrap();
        assert_eq!(from_json, full);
    }

    #[test]
    fn p6_sections_defaults_and_keys() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));
        for key in [
            "settings/spine",
            "settings/mmd",
            "settings/live2d",
            "settings/positioning",
            "settings/audio-device",
            "settings/user-profile",
        ] {
            store.save(key, &serde_json::json!({})).unwrap();
        }
        assert_eq!(SpineSettings::KEY, "settings/spine");
        assert_eq!(MmdSettings::KEY, "settings/mmd");
        assert_eq!(Live2dSettings::KEY, "settings/live2d");
        assert_eq!(PositioningSettings::KEY, "settings/positioning");
        assert_eq!(AudioDeviceSettings::KEY, "settings/audio-device");
        assert_eq!(UserProfileSettings::KEY, "settings/user-profile");
        #[cfg(feature = "local-llm")]
        {
            assert_eq!(LocalLlmSettings::KEY, "settings/local-llm");
            store
                .save("settings/local-llm", &serde_json::json!({}))
                .unwrap();
            let local_llm = store.load_section::<LocalLlmSettings>().unwrap();
            assert_eq!(local_llm, LocalLlmSettings::default());
            assert_eq!(local_llm.context_size, 2048);
            assert_eq!(local_llm.temperature, 0.8);
            assert_eq!(local_llm.max_tokens, 512);
            assert_eq!(local_llm.gpu_layers, 0);
            assert_eq!(local_llm.model_path, "");
        }

        let spine = store.load_section::<SpineSettings>().unwrap();
        assert_eq!(spine, SpineSettings::default());
        assert_eq!(spine.max_fps, 0);
        assert_eq!(spine.render_scale, 1.0);
        assert_eq!(spine.mix_duration, 0.2);
        assert_eq!(spine.animation_speed, 1.0);
        assert!(spine.idle_animation_enabled);
        assert_eq!(
            spine.scale_pos,
            PositionScale {
                x: 0.0,
                y: 0.0,
                scale: 1.0
            }
        );

        let mmd = store.load_section::<MmdSettings>().unwrap();
        assert_eq!(mmd, MmdSettings::default());
        assert!(mmd.mmd_idle_animation_enabled);
        assert_eq!(mmd.mmd_render_scale, 1.0);

        let live2d = store.load_section::<Live2dSettings>().unwrap();
        assert_eq!(live2d, Live2dSettings::default());
        assert!(!live2d.live2d_disable_focus);
        assert_eq!(live2d.live2d_follow_speed, 0.5);
        assert!(live2d.live2d_idle_animation_enabled);
        assert!(live2d.live2d_auto_blink_enabled);
        assert!(!live2d.live2d_force_auto_blink_enabled);
        assert!(live2d.live2d_shadow_enabled);
        assert_eq!(live2d.live2d_max_fps, 0);

        let positioning = store.load_section::<PositioningSettings>().unwrap();
        assert_eq!(positioning, PositioningSettings::default());
        assert!(positioning.models.is_empty());

        let audio = store.load_section::<AudioDeviceSettings>().unwrap();
        assert_eq!(audio, AudioDeviceSettings::default());
        assert_eq!(audio.selected_input_device, "");
        assert_eq!(audio.selected_output_device, "");
        assert!(!audio.input_enabled);

        let profile = store.load_section::<UserProfileSettings>().unwrap();
        assert_eq!(profile, UserProfileSettings::default());
        assert_eq!(profile.name, "Richy");
        assert!(profile.description.contains("hands-on"));
        assert_eq!(profile.prompt, "");
        assert_eq!(profile.voice_profile_id, "");

        // A remembered microphone is not consent to open it.
        store
            .save(
                "settings/audio-device",
                &serde_json::json!({"selectedInputDevice":"mic-1"}),
            )
            .unwrap();
        let audio = store.load_section::<AudioDeviceSettings>().unwrap();
        assert_eq!(audio.selected_input_device, "mic-1");
        assert!(!audio.input_enabled);
        store
            .save(
                "settings/spine",
                &serde_json::json!({"scalePos":{"y":-12.0}}),
            )
            .unwrap();
        assert_eq!(
            store.load_section::<SpineSettings>().unwrap().scale_pos,
            PositionScale {
                x: 0.0,
                y: -12.0,
                scale: 1.0
            }
        );
    }

    #[test]
    fn p6_sections_round_trip() {
        use serde_json::json;

        fn check<S: SettingsSection + std::fmt::Debug + PartialEq>(
            store: &SettingsStore,
            key: &str,
            expected: &S,
            fixture: serde_json::Value,
        ) {
            store.save_section(expected).unwrap();
            assert_eq!(
                store.load::<serde_json::Value>(key).unwrap(),
                fixture,
                "writing {key}"
            );
            assert_eq!(
                &store.load_section::<S>().unwrap(),
                expected,
                "reloading {key}"
            );
            assert!(store.delete(key).unwrap());
            store.save(key, &fixture).unwrap();
            assert_eq!(
                &store.load_section::<S>().unwrap(),
                expected,
                "reading {key}"
            );
        }
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        let spine = SpineSettings {
            max_fps: 60,
            render_scale: 2.0,
            mix_duration: 0.35,
            animation_speed: 1.5,
            idle_animation_enabled: false,
            scale_pos: PositionScale {
                x: 10.0,
                y: -20.0,
                scale: 1.25,
            },
        };
        check(
            &store,
            "settings/spine",
            &spine,
            json!({
                "maxFps":60, "renderScale":2.0, "mixDuration":0.35, "animationSpeed":1.5,
                "idleAnimationEnabled":false, "scalePos":{"x":10.0,"y":-20.0,"scale":1.25}
            }),
        );

        let mmd = MmdSettings {
            mmd_idle_animation_enabled: false,
            mmd_render_scale: 2.0,
        };
        check(
            &store,
            "settings/mmd",
            &mmd,
            json!({
                "mmdIdleAnimationEnabled":false, "mmdRenderScale":2.0
            }),
        );

        let live2d = Live2dSettings {
            live2d_disable_focus: true,
            live2d_follow_speed: 0.9,
            live2d_idle_animation_enabled: false,
            live2d_auto_blink_enabled: false,
            live2d_force_auto_blink_enabled: true,
            live2d_shadow_enabled: false,
            live2d_max_fps: 30,
        };
        check(
            &store,
            "settings/live2d",
            &live2d,
            json!({
                "live2dDisableFocus":true, "live2dFollowSpeed":0.9, "live2dIdleAnimationEnabled":false,
                "live2dAutoBlinkEnabled":false, "live2dForceAutoBlinkEnabled":true,
                "live2dShadowEnabled":false, "live2dMaxFps":30
            }),
        );

        let positioning = PositioningSettings {
            models: HashMap::from([
                (
                    "model-a".to_string(),
                    PositionScale {
                        x: 1.0,
                        y: 2.0,
                        scale: 1.5,
                    },
                ),
                (
                    "model-b:dating-sim".to_string(),
                    PositionScale {
                        x: -5.0,
                        y: 7.0,
                        scale: 0.75,
                    },
                ),
            ]),
        };
        check(
            &store,
            "settings/positioning",
            &positioning,
            json!({"models":{
                "model-a":{"x":1.0,"y":2.0,"scale":1.5},
                "model-b:dating-sim":{"x":-5.0,"y":7.0,"scale":0.75}
            }}),
        );

        let audio = AudioDeviceSettings {
            selected_input_device: "mic-1".to_string(),
            selected_output_device: "speaker-1".to_string(),
            input_enabled: true,
        };
        check(
            &store,
            "settings/audio-device",
            &audio,
            json!({
                "selectedInputDevice":"mic-1", "selectedOutputDevice":"speaker-1", "inputEnabled":true
            }),
        );

        let profile = UserProfileSettings {
            name: "Ada".to_string(),
            description: "test description".to_string(),
            prompt: "be terse".to_string(),
            voice_profile_id: "voice-42".to_string(),
        };
        check(
            &store,
            "settings/user-profile",
            &profile,
            json!({
                "name":"Ada", "description":"test description", "prompt":"be terse", "voiceProfileId":"voice-42"
            }),
        );
    }

    #[test]
    fn p6_sections_partial_json_falls_back_to_defaults() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        store
            .save("settings/spine", &serde_json::json!({ "maxFps": 30 }))
            .unwrap();
        let spine = store.load_section::<SpineSettings>().unwrap();
        assert_eq!(spine.max_fps, 30);
        assert_eq!(spine.render_scale, 1.0);
        assert_eq!(spine.mix_duration, 0.2);
        assert!(spine.idle_animation_enabled);

        store
            .save(
                "settings/user-profile",
                &serde_json::json!({ "name": "Grace" }),
            )
            .unwrap();
        let profile = store.load_section::<UserProfileSettings>().unwrap();
        assert_eq!(profile.name, "Grace");
        assert!(profile.description.contains("hands-on"));

        store
            .save(
                "settings/positioning",
                &serde_json::json!({ "models": { "m": { "x": 3.0 } } }),
            )
            .unwrap();
        let positioning = store.load_section::<PositioningSettings>().unwrap();
        assert_eq!(
            positioning.models["m"],
            PositionScale {
                x: 3.0,
                y: 0.0,
                scale: 1.0
            }
        );
    }
    #[test]
    fn module_sections_defaults_and_keys_match_vue() {
        assert_eq!(ConsciousnessSettings::KEY, "settings/consciousness");
        assert_eq!(SpeechSettings::KEY, "settings/speech");
        assert_eq!(HearingSettings::KEY, "settings/hearing");
        assert_eq!(VisionSettings::KEY, "settings/vision");

        let consciousness = ConsciousnessSettings::default();
        assert!(consciousness.active_provider.is_empty());
        assert!(consciousness.active_model.is_empty());
        assert!(consciousness.active_custom_model.is_empty());

        let speech = SpeechSettings::default();
        assert_eq!(speech.active_provider, "speech-noop");
        assert_eq!(speech.output_volume, 1.0);
        assert!(speech.enabled);
        assert_eq!(speech.pitch, 0.0);
        assert_eq!(speech.rate, 1.0);
        assert_eq!(speech.language, "en-US");
        assert!(speech.voice_profiles.is_empty());

        let hearing = HearingSettings::default();
        assert!(hearing.auto_send_enabled);
        assert_eq!(hearing.auto_send_delay, 2000);
        assert_eq!(hearing.detection_mode, HearingDetectionMode::Vad);
        assert!(hearing.tap_to_talk);
        assert_eq!(hearing.voice_input_mode, VoiceInputMode::Dictation);
        assert_eq!(hearing.vad_threshold, 0.6);

        let vision = VisionSettings::default();
        assert_eq!(vision.strategy, VisionStrategy::Direct);
        assert_eq!(vision.context_window, 1);
        assert!(!vision.witness_enabled);
        assert!(vision.respect_schedule);
        assert!(vision.prompt_shim.contains("vision-capable stand-in"));
        assert!(vision
            .prompt_shim_forward
            .contains("objective image analysis model"));
        assert!(vision.witness_prompt.contains("Carefully observe"));

        // Wire keys stay camelCase; enum literals match the Vue store values.
        let speech_json = serde_json::to_value(&speech).unwrap();
        assert_eq!(speech_json["activeProvider"], "speech-noop");
        assert_eq!(speech_json["outputVolume"], 1.0);
        assert_eq!(speech_json["voiceProfiles"], serde_json::json!([]));
        let hearing_json = serde_json::to_value(&hearing).unwrap();
        assert_eq!(hearing_json["detectionMode"], "vad");
        assert_eq!(hearing_json["voiceInputMode"], "dictation");
        assert_eq!(hearing_json["autoSendDelay"], 2000);
        let vision_json = serde_json::to_value(&vision).unwrap();
        assert_eq!(vision_json["strategy"], "direct");
        assert_eq!(vision_json["contextWindow"], 1);
        // No credentials are part of any module section.
        for value in [speech_json, hearing_json, vision_json] {
            let raw = value.to_string();
            assert!(!raw.contains("apiKey"));
            assert!(!raw.contains("token"));
        }
    }

    /// airi-vfea: the chat provider selection has its own daemon-owned
    /// section; the legacy `consciousness` section must not affect sends.
    #[test]
    fn chat_provider_section_round_trip_and_partial_defaults() {
        let dir = tempdir().unwrap();
        let store_and_rx = store_and_rx(open_db(&dir));
        let (store, _rx) = store_and_rx;
        assert_eq!(ChatProviderSettings::KEY, "settings/chat-provider");

        let selected = ChatProviderSettings {
            active_provider: "chosen".to_string(),
            active_model: "picked-model".to_string(),
        };
        store.save_section(&selected).unwrap();
        assert_eq!(
            store.load_section::<ChatProviderSettings>().unwrap(),
            selected
        );

        store
            .save(
                ChatProviderSettings::KEY,
                &serde_json::json!({ "activeProvider": "other" }),
            )
            .unwrap();
        let partial = store.load_section::<ChatProviderSettings>().unwrap();
        assert_eq!(partial.active_provider, "other");
        assert!(partial.active_model.is_empty());
    }

    /// airi-d8z8: a partial `settings.set` (e.g. only `activeModel`) must not
    /// turn opaque provider objects into `null`, on first read or after a
    /// subsequent write round trip.
    #[test]
    fn partial_writes_preserve_opaque_object_shape() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));

        let first: HearingSettings = serde_json::from_value(serde_json::json!({
            "activeProvider": "whisper-local"
        }))
        .unwrap();
        assert_eq!(first.speech_provider_settings, serde_json::json!({}));
        assert_eq!(first.transcription_provider_settings, serde_json::json!({}));
        let first_vision: VisionSettings = serde_json::from_value(serde_json::json!({
            "activeProvider": "openai-compatible"
        }))
        .unwrap();
        assert_eq!(first_vision.active_advanced, serde_json::json!({}));

        store
            .save(
                HearingSettings::KEY,
                &serde_json::json!({ "activeProvider": "whisper-local" }),
            )
            .unwrap();
        let hearing = store.load_section::<HearingSettings>().unwrap();
        assert_eq!(hearing.speech_provider_settings, serde_json::json!({}));
        assert_eq!(
            hearing.transcription_provider_settings,
            serde_json::json!({})
        );

        store
            .save(
                VisionSettings::KEY,
                &serde_json::json!({
                    "activeAdvanced": { "detail": "high" }
                }),
            )
            .unwrap();
        let vision = store.load_section::<VisionSettings>().unwrap();
        assert_eq!(
            vision.active_advanced,
            serde_json::json!({ "detail": "high" })
        );

        // A null in an older blob is normalized too; anything else is opaque.
        let nulls: HearingSettings = serde_json::from_value(serde_json::json!({
            "speechProviderSettings": null,
            "transcriptionProviderSettings": null
        }))
        .unwrap();
        assert_eq!(nulls.speech_provider_settings, serde_json::json!({}));
        assert_eq!(nulls.transcription_provider_settings, serde_json::json!({}));
    }

    #[test]
    fn module_sections_round_trip_and_partial_defaults() {
        let dir = tempdir().unwrap();
        let db = open_db(&dir);
        let (store, _rx) = store_and_rx(db);

        let consciousness = ConsciousnessSettings {
            active_provider: "openai".to_string(),
            active_model: "gpt-4o".to_string(),
            active_custom_model: "local-model".to_string(),
        };
        store.save_section(&consciousness).unwrap();
        assert_eq!(
            store.load_section::<ConsciousnessSettings>().unwrap(),
            consciousness
        );

        let speech = SpeechSettings {
            active_provider: "piper".to_string(),
            active_model: "voice-model".to_string(),
            voice: "aria".to_string(),
            output_volume: 0.5,
            enabled: false,
            pitch: -2.0,
            rate: 1.25,
            language: "ja-JP".to_string(),
            voice_profiles: vec![serde_json::json!({
                "id": "v1",
                "effects": { "pitch": 1.0 },
                "ust": { "enabled": true }
            })],
        };
        store.save_section(&speech).unwrap();
        assert_eq!(store.load_section::<SpeechSettings>().unwrap(), speech);

        let hearing = HearingSettings {
            active_provider: "whisper-local".to_string(),
            active_model: "base".to_string(),
            active_custom_model: "custom-stt".to_string(),
            auto_send_enabled: false,
            auto_send_delay: 500,
            detection_mode: HearingDetectionMode::Manual,
            tap_to_talk: false,
            voice_input_mode: VoiceInputMode::VoiceMessage,
            vad_threshold: 0.8,
            speech_provider_settings: serde_json::json!({
                "app-local-audio-speech": { "deviceId": "default", "sampleRate": 16000 }
            }),
            transcription_provider_settings: serde_json::json!({
                "whisper-local": { "deviceId": "default", "sampleRate": 16000 }
            }),
        };
        store.save_section(&hearing).unwrap();
        assert_eq!(store.load_section::<HearingSettings>().unwrap(), hearing);

        let vision = VisionSettings {
            strategy: VisionStrategy::Forward,
            active_provider: "openai-compatible".to_string(),
            active_model: "vlm".to_string(),
            context_window: 4,
            active_advanced: serde_json::json!({ "detail": "high" }),
            prompt_shim: "direct".to_string(),
            prompt_shim_forward: "forward".to_string(),
            witness_enabled: true,
            witness_prompt: "describe".to_string(),
            respect_schedule: false,
        };
        store.save_section(&vision).unwrap();
        assert_eq!(store.load_section::<VisionSettings>().unwrap(), vision);

        // Partial blobs from older clients fill every omitted field from Vue defaults.
        store
            .save(
                ConsciousnessSettings::KEY,
                &serde_json::json!({ "activeProvider": "anthropic" }),
            )
            .unwrap();
        let partial = store.load_section::<ConsciousnessSettings>().unwrap();
        assert_eq!(partial.active_provider, "anthropic");
        assert!(partial.active_model.is_empty());

        store
            .save(
                HearingSettings::KEY,
                &serde_json::json!({ "detectionMode": "manual" }),
            )
            .unwrap();
        let partial = store.load_section::<HearingSettings>().unwrap();
        assert_eq!(partial.detection_mode, HearingDetectionMode::Manual);
        assert!(partial.auto_send_enabled);
        assert_eq!(partial.vad_threshold, 0.6);

        store
            .save(
                VisionSettings::KEY,
                &serde_json::json!({ "contextWindow": 3 }),
            )
            .unwrap();
        let partial = store.load_section::<VisionSettings>().unwrap();
        assert_eq!(partial.context_window, 3);
        assert_eq!(partial.strategy, VisionStrategy::Direct);
        assert!(partial.respect_schedule);
    }

    #[test]
    fn module_sections_reject_invalid_numbers_and_enums() {
        // serde rejects non-numeric values rather than coercing them to 0.
        let bad_rate = serde_json::json!({ "rate": "fast" });
        assert!(serde_json::from_value::<SpeechSettings>(bad_rate).is_err());
        let bad_threshold = serde_json::json!({ "vadThreshold": "high" });
        assert!(serde_json::from_value::<HearingSettings>(bad_threshold).is_err());
        let bad_window = serde_json::json!({ "contextWindow": "several" });
        assert!(serde_json::from_value::<VisionSettings>(bad_window).is_err());

        // Unknown enum literals are likewise not silently normalized.
        assert!(serde_json::from_value::<HearingSettings>(
            serde_json::json!({ "detectionMode": "auto" })
        )
        .is_err());
        assert!(serde_json::from_value::<VisionSettings>(
            serde_json::json!({ "strategy": "sideways" })
        )
        .is_err());

        // Ephemeral/runtime keys have no field and are ignored at the typed
        // boundary; they are never written back by a section save.
        let vision: VisionSettings =
            serde_json::from_value(serde_json::json!({ "lastHeartbeat": 1234 })).unwrap();
        assert_eq!(vision.strategy, VisionSettings::default().strategy);
        assert!(vision.active_provider.is_empty());
        assert!(serde_json::to_value(&vision)
            .unwrap()
            .get("lastHeartbeat")
            .is_none());
        let hearing: HearingSettings =
            serde_json::from_value(serde_json::json!({ "micOwner": "composer" })).unwrap();
        assert_eq!(
            hearing.detection_mode,
            HearingSettings::default().detection_mode
        );
        assert!(hearing.active_provider.is_empty());
        assert!(serde_json::to_value(&hearing)
            .unwrap()
            .get("micOwner")
            .is_none());
        let saved = serde_json::to_value(&vision).unwrap();
        assert!(saved.get("lastHeartbeat").is_none());
    }

    #[test]
    fn onboarding_defaults_match_ts_draft_and_key_names() {
        assert_eq!(OnboardingSettings::KEY, "settings/onboarding");
        let settings = OnboardingSettings::default();
        let wire = serde_json::to_value(&settings).unwrap();
        assert_eq!(wire["onboarding/v3-draft"]["experienceArchetype"], "casual");
        assert_eq!(wire["onboarding/v3-draft"]["architecture"], "local");
        assert_eq!(wire["onboarding/v3-draft"]["userName"], "Richy");
        assert_eq!(
            wire["onboarding/v3-draft"]["modules"],
            onboarding_module_preset("casual")
        );
        assert_eq!(wire["onboarding/v3-draft"]["sttProvider"], "whisper-local");
        assert_eq!(wire["onboarding/v3-draft"]["ttsProvider"], "kokoro-local");
        assert_eq!(wire["onboarding/v3-completed"], false);
        assert_eq!(wire["onboarding/v3-skipped"], false);

        let empty: OnboardingSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, settings);
    }

    #[test]
    fn onboarding_cleared_biography_survives_reload_while_missing_uses_default() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));
        store
            .save(
                OnboardingSettings::KEY,
                &serde_json::json!({"onboarding/v3-draft": {"userName": "Ada"}}),
            )
            .unwrap();
        let mut settings = store.load_section::<OnboardingSettings>().unwrap();
        assert_eq!(
            settings.draft["userDescription"],
            default_onboarding_user_description()
        );
        settings.draft["userDescription"] = serde_json::json!("");
        store.save_section(&settings).unwrap();
        let restored = store.load_section::<OnboardingSettings>().unwrap();
        assert_eq!(restored.draft["userDescription"], "");
        assert_eq!(restored.draft["userName"], "Ada");
    }

    /// airi-vcxy.2: the TS store's legacy shims must survive the port.
    #[test]
    fn onboarding_legacy_draft_applies_ts_migration_shims() {
        let settings: OnboardingSettings = serde_json::from_value(serde_json::json!({
            "onboarding/v3-draft": {
                "experienceArchetype": "performer",
                "modules": { "sensory": true, "hearing": false },
                "userName": "User",
                "userDescription": "An observer/manager of this stage.",
                "llmApiKey": "LEAK",
                "personaCardId": "",
                "sttProvider": "",
                "ttsProvider": ""
            },
            "onboarding/v3-completed": true
        }))
        .unwrap();

        let draft = &settings.draft;
        assert_eq!(draft["experienceArchetype"], "swiss-army");
        assert_eq!(draft["modules"]["hearing"], false);
        assert_eq!(draft["modules"]["screen"], true);
        assert_eq!(draft["modules"]["proactivity"], true);
        assert_eq!(draft["modules"]["vision"], true);
        assert_eq!(draft["modules"]["tools"], true);
        assert_eq!(draft["userName"], "Richy");
        assert_eq!(
            draft["userDescription"],
            default_onboarding_user_description()
        );
        assert_eq!(draft["personaCardId"], "relu");
        assert_eq!(draft["personaSource"], "creator");
        assert_eq!(draft["sttProvider"], "whisper-local");
        assert_eq!(draft["sttTriggerKey"], "Caps");
        assert_eq!(draft["ttsProvider"], "kokoro-local");
        assert_eq!(draft["ttsVoiceId"], "af_bella");
        assert!(draft.get("llmApiKey").is_none());
        assert!(settings.completed);
        assert!(!settings.skipped);

        // Missing modules entirely falls back to the archetype preset.
        let missing: OnboardingSettings = serde_json::from_value(serde_json::json!({
            "onboarding/v3-draft": { "experienceArchetype": "quiet" }
        }))
        .unwrap();
        assert_eq!(missing.draft["modules"], onboarding_module_preset("quiet"));
    }

    #[test]
    fn onboarding_credentials_never_enter_or_leave_the_draft() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));

        let mut draft = default_onboarding_v3_draft();
        let fields = draft.as_object_mut().unwrap();
        fields.insert("llmApiKey".to_string(), serde_json::json!("sk-leak"));
        fields.insert("artistryApiKey".to_string(), serde_json::json!("art-leak"));
        fields.insert(
            "llmBaseUrl".to_string(),
            serde_json::json!("https://user:pass@example.invalid"),
        );
        store
            .save(
                OnboardingSettings::KEY,
                &serde_json::json!({ "onboarding/v3-draft": draft }),
            )
            .unwrap();

        let loaded = store.load_section::<OnboardingSettings>().unwrap();
        let wire = serde_json::to_string(&loaded).unwrap();
        for leak in [
            "sk-leak",
            "art-leak",
            "user:pass",
            "llmApiKey",
            "artistryApiKey",
        ] {
            assert!(!wire.contains(leak), "credential leaked: {leak}");
        }
        assert_eq!(loaded.draft["sttTriggerKey"], "Caps");
    }

    #[test]
    fn onboarding_draft_preserves_custom_endpoints_and_unknown_archetypes() {
        let dir = tempdir().unwrap();
        let (store, _rx) = store_and_rx(open_db(&dir));
        let draft = serde_json::json!({
            "experienceArchetype": "future-archetype",
            "llmBaseUrl": "https://user:pass@example.invalid/v1",
            "artistryComfyServerUrl": "http://user@comfy.invalid:8188",
            "modules": { "screen": null, "proactivity": false, "vision": true },
        });
        store
            .save(
                OnboardingSettings::KEY,
                &serde_json::json!({ "onboarding/v3-draft": draft }),
            )
            .unwrap();

        let loaded = store.load_section::<OnboardingSettings>().unwrap();
        let out = &loaded.draft;
        assert_eq!(out["experienceArchetype"], "future-archetype");
        assert_eq!(out["llmBaseUrl"], "https://example.invalid/v1");
        assert_eq!(out["artistryComfyServerUrl"], "http://comfy.invalid:8188");
        // Explicit values win over legacy shims, including explicit null.
        assert!(out["modules"]["screen"].is_null());
        assert_eq!(out["modules"]["proactivity"], false);
        assert_eq!(out["modules"]["vision"], true);
        let wire = serde_json::to_string(&loaded).unwrap();
        assert!(!wire.contains("user:pass"), "userinfo leaked: {wire}");
        assert!(!wire.contains("user@comfy"), "userinfo leaked: {wire}");
    }
}

#[cfg(test)]
mod tdd_w069_tests {
    use super::*;
    use tempfile::tempdir;

    fn store() -> (
        SettingsStore,
        broadcast::Receiver<CoreEvent>,
        tempfile::TempDir,
    ) {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("w069.sqlite")).unwrap();
        let (tx, rx) = broadcast::channel(32);
        (SettingsStore::new(db, tx), rx, dir)
    }

    fn changed(rx: &mut broadcast::Receiver<CoreEvent>) -> String {
        match rx.try_recv() {
            Ok(CoreEvent::SettingsChanged { key }) => key,
            other => panic!("expected SettingsChanged, got {other:?}"),
        }
    }

    #[test]
    fn load_opt_absent_then_present_and_load_falls_back_to_default() {
        let (store, _rx, _dir) = store();
        assert_eq!(store.load_opt::<String>("missing/key").unwrap(), None);
        // load() substitutes Default for an absent key without persisting it.
        let general: GeneralSettings = store.load("missing/general").unwrap();
        assert_eq!(general, GeneralSettings::default());
        assert_eq!(
            store
                .load_opt::<serde_json::Value>("missing/general")
                .unwrap(),
            None
        );
        store.save("cfg/name", &"alpha".to_string()).unwrap();
        assert_eq!(
            store.load_opt::<String>("cfg/name").unwrap().as_deref(),
            Some("alpha")
        );
        assert_eq!(store.load::<String>("cfg/name").unwrap(), "alpha");
    }

    #[test]
    fn save_overwrites_and_broadcasts_each_time_in_order() {
        let (store, mut rx, _dir) = store();
        store.save("cfg/mode", &1u32).unwrap();
        store.save("cfg/mode", &2u32).unwrap();
        assert_eq!(changed(&mut rx), "cfg/mode");
        assert_eq!(changed(&mut rx), "cfg/mode");
        assert_eq!(store.load::<u32>("cfg/mode").unwrap(), 2);
    }

    #[test]
    fn notify_changed_emits_without_writing() {
        let (store, mut rx, _dir) = store();
        store.notify_changed("external/key");
        assert_eq!(changed(&mut rx), "external/key");
        assert!(store.list_keys(None).unwrap().is_empty());
        assert_eq!(
            store.load_opt::<serde_json::Value>("external/key").unwrap(),
            None
        );
    }

    #[test]
    fn save_pair_persists_both_and_emits_both_events_in_order() {
        let (store, mut rx, _dir) = store();
        let chat = ChatSettings {
            send_mode: ChatSendMode::CtrlEnter,
            ..ChatSettings::default()
        };
        let theme = ThemeSettings {
            hue: 42.5,
            hue_dynamic: true,
            ..ThemeSettings::default()
        };
        store
            .save_pair(("settings/chat", &chat), ("settings/theme", &theme))
            .unwrap();
        assert_eq!(changed(&mut rx), "settings/chat");
        assert_eq!(changed(&mut rx), "settings/theme");
        assert_eq!(store.load_section::<ChatSettings>().unwrap(), chat);
        assert_eq!(store.load_section::<ThemeSettings>().unwrap(), theme);
    }

    #[test]
    fn list_keys_prefix_filtering_and_delete_removes_only_target() {
        let (store, mut rx, _dir) = store();
        store
            .save("settings/chat", &serde_json::json!({"sendMode":"enter"}))
            .unwrap();
        store
            .save("settings/theme", &serde_json::json!({"hue":1.0}))
            .unwrap();
        store.save("other/key", &serde_json::json!(true)).unwrap();
        while rx.try_recv().is_ok() {}
        let mut all = store.list_keys(None).unwrap();
        all.sort();
        assert_eq!(all, vec!["other/key", "settings/chat", "settings/theme"]);
        assert_eq!(
            store.list_keys(Some("settings/")).unwrap(),
            vec!["settings/chat", "settings/theme"]
        );
        assert!(store.list_keys(Some("nope/")).unwrap().is_empty());
        assert!(store.delete("settings/chat").unwrap());
        assert_eq!(changed(&mut rx), "settings/chat");
        assert_eq!(
            store.list_keys(Some("settings/")).unwrap(),
            vec!["settings/theme"]
        );
        assert!(!store.delete("settings/chat").unwrap());
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn section_defaults_and_partial_blobs_fill_missing_fields() {
        let (store, _rx, _dir) = store();
        let general = store.load_section::<GeneralSettings>().unwrap();
        assert!(general.disable_transitions && general.use_page_specific_transitions);
        assert!(
            !general.remote_sync_enabled && !general.websocket_secure_enabled && !general.autostart
        );
        assert_eq!(general.language, "");
        // Partial stored blob: serde defaults fill the rest (dark=true, chroma=1).
        store
            .save("settings/theme", &serde_json::json!({"hue": 10.0}))
            .unwrap();
        let theme = store.load_section::<ThemeSettings>().unwrap();
        assert_eq!(theme.hue, 10.0);
        assert!(theme.dark);
        assert_eq!(theme.chroma_multiplier, 1.0);
        assert!(!theme.hue_dynamic);
        // Explicit dark=false survives a round trip.
        let dark_off = ThemeSettings {
            dark: false,
            ..ThemeSettings::default()
        };
        store.save_section(&dark_off).unwrap();
        assert!(!store.load_section::<ThemeSettings>().unwrap().dark);
    }

    #[test]
    fn malformed_stored_blob_is_an_error_not_a_default() {
        let (store, _rx, _dir) = store();
        store
            .save(
                "bad/key",
                &serde_json::json!({"streamIdleTimeoutMs":"not-a-number"}),
            )
            .unwrap();
        assert!(store.load_opt::<ChatSettings>("bad/key").is_err());
    }

    #[test]
    fn save_section_reload_via_fresh_store_over_same_db() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("shared.sqlite");
        let chat = ChatSettings {
            suggest_mode: ChatSuggestMode::Disabled,
            stream_idle_timeout_ms: 7,
            ..ChatSettings::default()
        };
        {
            let (tx, _rx) = broadcast::channel(8);
            let s1 = SettingsStore::new(Database::open(&path).unwrap(), tx);
            s1.save_section(&chat).unwrap();
        }
        let (tx2, _rx2) = broadcast::channel(8);
        let s2 = SettingsStore::new(Database::open(&path).unwrap(), tx2);
        assert_eq!(s2.load_section::<ChatSettings>().unwrap(), chat);
        assert_eq!(
            s2.list_keys(Some("settings/")).unwrap(),
            vec!["settings/chat"]
        );
    }
}
