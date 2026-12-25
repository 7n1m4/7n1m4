// SPDX-License-Identifier: MIT

use std::sync::Arc;

use crate::PersonaPrompt;

/// Maximum number of decoded image attachments accepted on a chat turn.
pub const CHAT_ATTACHMENT_MAX_COUNT: usize = 4;
/// Maximum size of one decoded image attachment.
pub const CHAT_ATTACHMENT_MAX_BYTES: usize = 128 * 1024;
/// Maximum combined size of decoded attachments on a chat turn.
pub const CHAT_ATTACHMENT_MAX_TOTAL_BYTES: usize = 3 * CHAT_ATTACHMENT_MAX_BYTES;
/// Maximum UTF-8 byte length of an attachment file name.
pub const CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES: usize = 256;
/// Maximum UTF-8 byte length of an attachment source URL.
pub const CHAT_ATTACHMENT_MAX_URL_BYTES: usize = 2048;
/// Image MIME types accepted for decoded attachments and vision input.
pub const CHAT_ATTACHMENT_MIME_TYPES: &[&str] =
    &["image/png", "image/jpeg", "image/webp", "image/gif"];

/// A decoded image attachment supplied with a chat turn.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentDescriptor {
    /// MIME type identifying the decoded payload.
    pub mime_type: String,
    /// Decoded image bytes shared without encoding or copying.
    pub data: Arc<[u8]>,
    /// Original file name, when available.
    pub file_name: Option<String>,
    /// Source URL, when available.
    pub url: Option<String>,
}

impl AttachmentDescriptor {
    /// Validate the MIME type and metadata fields without examining payload bytes.
    pub fn validate_metadata(&self) -> Result<(), &'static str> {
        if !CHAT_ATTACHMENT_MIME_TYPES
            .iter()
            .any(|allowed| self.mime_type.eq_ignore_ascii_case(allowed))
        {
            return Err("unsupported attachment MIME type");
        }
        if self
            .file_name
            .as_ref()
            .is_some_and(|name| name.len() > CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES)
        {
            return Err("attachment file name too long");
        }
        if self
            .url
            .as_ref()
            .is_some_and(|url| url.len() > CHAT_ATTACHMENT_MAX_URL_BYTES)
        {
            return Err("attachment URL too long");
        }
        Ok(())
    }

    /// Validate this decoded attachment without copying or transforming its bytes.
    pub fn validate(&self) -> Result<(), &'static str> {
        self.validate_metadata()?;
        if self.data.len() > CHAT_ATTACHMENT_MAX_BYTES {
            return Err("attachment too large");
        }
        Ok(())
    }
}

/// Validate all decoded attachments against per-item and aggregate limits.
pub fn validate_chat_attachments(attachments: &[AttachmentDescriptor]) -> Result<(), &'static str> {
    if attachments.len() > CHAT_ATTACHMENT_MAX_COUNT {
        return Err("too many attachments");
    }
    let mut total = 0usize;
    for attachment in attachments {
        attachment.validate()?;
        total = total
            .checked_add(attachment.data.len())
            .ok_or("attachments too large")?;
        if total > CHAT_ATTACHMENT_MAX_TOTAL_BYTES {
            return Err("attachments too large");
        }
    }
    Ok(())
}

/// Decoded domain request for a chat turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatSendRequest {
    /// Session to continue, or an empty identifier when a session is created.
    pub session_id: String,
    /// User-provided message text.
    pub content: String,
    /// Whether the caller supports generated UI surfaces.
    pub gen_ui: bool,
    /// Ordered user persona sections supplied for this turn.
    pub persona: Option<PersonaPrompt>,
    /// Decoded image attachments to persist with the turn.
    pub attachments: Vec<AttachmentDescriptor>,
    /// Whether this turn opts into the bounded tool-call loop.
    pub tools_enabled: bool,
    /// Run generation without persisting a user message.
    pub trigger_only: bool,
    /// Optional scene context supplied for this turn.
    pub scene_hint: Option<String>,
}

impl ChatSendRequest {
    /// Validate decoded media and ensure a turn has text, media, or a trigger.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_chat_attachments(&self.attachments)?;
        if self.content.trim().is_empty() && !self.trigger_only && self.attachments.is_empty() {
            return Err("empty content");
        }
        Ok(())
    }
}

/// Decoded domain request for one-shot image description.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionDescribeRequest {
    /// Optional provider hint; absent uses the active vision provider.
    pub provider_id: Option<String>,
    /// Optional model hint; absent uses the selected provider's default.
    pub model: Option<String>,
    /// Decoded image bytes shared without base64 encoding.
    pub image: Arc<[u8]>,
    /// MIME type of the decoded image.
    pub mime_type: String,
    /// Optional description instruction.
    pub prompt: Option<String>,
    /// Requested timeout in milliseconds, before the caller's clamp.
    pub timeout_ms: Option<u64>,
}

/// Validate vision request metadata before decoding a wire image payload.
/// `has_image` is whether the wire field contains any non-whitespace data.
pub fn validate_vision_metadata(
    mime_type: &str,
    has_image: bool,
    prompt: Option<&str>,
) -> Result<(), &'static str> {
    if !CHAT_ATTACHMENT_MIME_TYPES
        .iter()
        .any(|allowed| mime_type.trim().eq_ignore_ascii_case(allowed))
    {
        return Err("vision.describe: unsupported image MIME type");
    }
    if !has_image {
        return Err("vision.describe: missing image");
    }
    if prompt.is_some_and(|prompt| prompt.len() > 2 * 1024) {
        return Err("vision.describe: prompt too large (max 2 KiB)");
    }
    Ok(())
}

impl VisionDescribeRequest {
    /// Validate request metadata without inspecting or copying image bytes.
    pub fn validate_metadata(&self) -> Result<(), &'static str> {
        validate_vision_metadata(
            &self.mime_type,
            !self.image.is_empty(),
            self.prompt.as_deref(),
        )
    }

    /// Validate the decoded image and optional instruction.
    pub fn validate(&self) -> Result<(), &'static str> {
        self.validate_metadata()?;
        if self.image.len() > CHAT_ATTACHMENT_MAX_TOTAL_BYTES {
            return Err("vision.describe: image too large (max 384 KiB decoded)");
        }
        Ok(())
    }
}
