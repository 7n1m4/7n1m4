// SPDX-License-Identifier: MIT

//! Transport-neutral values shared by the legacy channel and the in-process
//! application runtime.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Map any connection failure to the one generic, bounded user-safe message.
///
/// NOTICE: the legacy client collapsed every failure shape — credential-like
/// payloads, near-miss keywords, secrets on later lines, oversized tails,
/// whitespace-only text and supplied context — into this exact string, so no
/// input byte can ever reach the rendered error.
pub fn user_safe_connection_error(_error: impl std::fmt::Display) -> String {
    "Connection failed. Please try again.".to_string()
}

mod media;
pub use media::{
    validate_chat_attachments, validate_vision_metadata, AttachmentDescriptor, ChatSendRequest,
    VisionDescribeRequest, CHAT_ATTACHMENT_MAX_BYTES, CHAT_ATTACHMENT_MAX_COUNT,
    CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES, CHAT_ATTACHMENT_MAX_TOTAL_BYTES,
    CHAT_ATTACHMENT_MAX_URL_BYTES, CHAT_ATTACHMENT_MIME_TYPES,
};
mod provider;
pub use provider::{
    ProviderInfo, ProviderInstanceInfo, ProviderModelInfo, ProviderValidationHash,
    ProviderValidationState, ProviderVoiceInfo, ProviderVoiceLanguage, ProvidersCapabilitiesReply,
    ProvidersCatalogReply, ProvidersDisposeReply, ProvidersListReply, ProvidersLoadModelReply,
    ProvidersModelsReply, ProvidersRegistryReply, ProvidersValidateReply, ProvidersVoicesReply,
};

/// Format of a catalog asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogFormat {
    /// VRM model.
    Vrm,
    /// Inochi2D model.
    Inochi2d,
}

impl Serialize for CatalogFormat {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Vrm => "vrm",
            Self::Inochi2d => "inochi2d",
        })
    }
}

impl<'de> Deserialize<'de> for CatalogFormat {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FormatVisitor;

        impl<'de> serde::de::Visitor<'de> for FormatVisitor {
            type Value = CatalogFormat;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a model format name")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<CatalogFormat, E> {
                // Retired renderer formats stay readable as VRM so a saved
                // catalog row never fails to load; the canonical name is
                // written back only on an explicit save.
                Ok(match value {
                    "vrm" | "live2d-zip" | "live2d-directory" | "spine-zip" | "pmx-zip"
                    | "pmx-directory" | "pmd" => CatalogFormat::Vrm,
                    "inochi2d" => CatalogFormat::Inochi2d,
                    _ => return Err(E::unknown_variant(value, &["vrm", "inochi2d"])),
                })
            }
        }

        deserializer.deserialize_str(FormatVisitor)
    }
}

/// Descriptor of a catalog entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDescriptor {
    /// Stable catalog identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Format of the catalog entry.
    pub format: CatalogFormat,
    /// Source of the entry.
    pub source: String,
    /// File path.
    pub file: String,
    /// URL.
    pub url: String,
    /// Preview image URL, when the entry carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Tags assigned to the entry, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// Groups the entry belongs to, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<String>>,
    /// Whether the entry is marked NSFW, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    /// External catalog identifier, when the entry came from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_catalog_id: Option<String>,
    /// Expression capabilities (`ModelCapabilityItem` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression_capabilities: Option<Vec<Value>>,
    /// Motion capabilities (`ModelCapabilityItem` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_capabilities: Option<Vec<Value>>,
    /// Outfits (`AiriOutfit` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outfits: Option<Vec<Value>>,
    /// VFX mappings as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vfx_mappings: Option<Value>,
}

/// Ordered persona sections for a chat turn.
///
/// Every field is optional and omitted when absent, so a caller can send only
/// the sections it has. `deny_unknown_fields` prevents undeclared prompt keys
/// from entering the shared prompt representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonaPrompt {
    /// Character card's own system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Nickname, emitted as the `Nickname: …` prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    /// Character description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Personality description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    /// Scenario, omitted when the dating-sim storyline takes its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// Greeting/dialog starters, emitted as `- …` bullets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greetings: Option<Vec<String>>,
    /// Acting directives (`modelExpression`, `speechExpression`, …) in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_directives: Option<Vec<String>>,
    /// Artistry widget-spawning instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artistry_instruction: Option<String>,
    /// Text-journal widget instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_journal_instruction: Option<String>,
    /// Sandbox workstation instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_instruction: Option<String>,
    /// Dating-sim customized premise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_premise: Option<String>,
    /// Dating-sim character appearance for this story.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_appearances: Option<String>,
    /// Dating-sim setting/location for this encounter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_scene: Option<String>,
}

impl PersonaPrompt {
    /// Join the declared sections with `\n` in a fixed order, skipping empty
    /// sections. Nicknames get their prefix and greetings their bullet header.
    pub fn join(&self) -> String {
        let mut sections: Vec<String> = Vec::new();
        push_section(&mut sections, self.system_prompt.as_deref());
        if let Some(nickname) = self.nickname.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!("Nickname: {nickname}"));
        }
        push_section(&mut sections, self.description.as_deref());
        push_section(&mut sections, self.personality.as_deref());
        push_section(&mut sections, self.scenario.as_deref());
        // Preserve individual entries so an empty greeting becomes a `- ` bullet.
        if let Some(greetings) = self.greetings.as_ref().filter(|g| !g.is_empty()) {
            let bullets = greetings
                .iter()
                .map(|g| format!("- {g}"))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("Greetings / Dialog Starters:\n{bullets}"));
        }
        if let Some(directives) = &self.acting_directives {
            for directive in directives.iter().filter(|d| !d.is_empty()) {
                sections.push(directive.clone());
            }
        }
        push_section(&mut sections, self.artistry_instruction.as_deref());
        push_section(&mut sections, self.text_journal_instruction.as_deref());
        push_section(&mut sections, self.sandbox_instruction.as_deref());
        // Keep the exact dating-sim prompt prefixes.
        if let Some(premise) = self.dating_sim_premise.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!("The user wants to customize or tweak the premise of this encounter, please adjust to the text below: {premise}"));
        }
        if let Some(appearances) = self
            .dating_sim_appearances
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            sections.push(format!("This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: {appearances}"));
        }
        if let Some(scene) = self.dating_sim_scene.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!(
                "The setting and location for this encounter is: {scene}"
            ));
        }
        sections.join("\n")
    }
}

fn push_section(sections: &mut Vec<String>, section: Option<&str>) {
    if let Some(section) = section.filter(|s| !s.is_empty()) {
        sections.push(section.to_string());
    }
}

/// Reply payload for `chat.send` (initial ack; deltas stream as events).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendReply {
    /// Effective session id.
    pub session_id: String,
    /// Assistant message id for the turn.
    pub message_id: String,
    /// Whether the turn was accepted.
    pub accepted: bool,
}

/// Request payload for `llm.complete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteRequest {
    /// Optional provider id hint; absent = default provider selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Optional model hint; absent = selection/row default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Caller messages (roles `system`/`user`/`assistant`), ≤64, ≤256 KiB total.
    pub messages: Vec<LlmCompleteMessage>,
    /// Optional JSON Schema object (structured mode), object only, ≤16 KiB serialized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// `text` (default) or `json`; `json` implies prompt+parse structured mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<String>,
    /// Sample temperature; daemon clamps to 0..2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Max output tokens; daemon defaults 1024, clamps ≤8192.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Overall timeout ms; daemon defaults 30s, clamps ≤120s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// One caller-supplied message for `llm.complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteMessage {
    /// Role: `system` | `user` | `assistant`.
    pub role: String,
    /// Message content.
    pub content: String,
}

/// Reply payload for `llm.complete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteReply {
    /// Raw completion text, capped at 256 KiB by the daemon.
    pub text: String,
    /// Parsed JSON value, present iff `responseFormat` was `json` and parsing succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
    /// Provider finish reason (`stop`, `length`, ...), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Reply payload for `vision.describe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionDescribeReply {
    /// Image caption, capped at 4 KiB by the daemon.
    pub caption: String,
    /// Provider finish reason (`stop`, `length`, ...), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Request payload for `dating_sim.generate_narrative`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatingSimGenerateNarrativeRequest {
    /// Optional character id hint (routing/logging only; no persistence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// Optional universe id hint (routing/logging only; no persistence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
    /// Conversation context fed into the prompt template (required, ≤8 KiB).
    pub context: String,
    /// Optional mood metric (0..=100 preferred); daemon only interpolates finite values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mood: Option<f64>,
    /// Optional intimacy metric (0..=100 preferred); daemon only interpolates finite values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intimacy: Option<f64>,
}

/// Reply payload for `dating_sim.generate_narrative`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatingSimGenerateNarrativeReply {
    /// Scene subtitle / character dialogue for this turn (≤4 KiB).
    pub subtitle: String,
    /// Player choice texts (1..=4, each ≤512 B).
    pub choices: Vec<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Broad class of an `emotion.tag` cue.
///
/// The class lets each renderer distinguish a motion cue from a facial morph
/// without embedding morph names, `.exp3` paths, blend modes or DSL opcodes.
/// `motion` and `vfx` MUST NOT be treated as facial expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CueKind {
    /// Facial expression / emotion key (the common case).
    Emotion,
    /// Body motion cue — not a facial morph.
    Motion,
    /// Visual effect cue — not a facial morph.
    Vfx,
}

/// Normalized emotion keys used by `emotion.tag` when `kind` is [`CueKind::Emotion`].
/// Renderers share the first nine; `cool` is in the canonical union but is
/// not implemented by every renderer. Raw model-specific tags remain allowed.
pub const CANONICAL_EMOTION_KEYS: &[&str] = &[
    "happy",
    "sad",
    "angry",
    "surprised",
    "think",
    "awkward",
    "question",
    "curious",
    "neutral",
    "cool",
];
