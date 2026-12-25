// SPDX-License-Identifier: MIT

//! Bounded decoding of base64 media fields at the channel boundary.

use std::sync::Arc;

use base64::Engine as _;

use crate::wire;

// RFC 4648 padded base64 requires at most four encoded bytes per three decoded
// bytes. Check this before decoding so malformed, over-limit strings cannot
// trigger a payload-sized allocation.
const fn max_encoded_len(decoded_bytes: usize) -> usize {
    decoded_bytes.div_ceil(3) * 4
}

impl TryFrom<wire::ChatSendRequest> for anima_types::ChatSendRequest {
    type Error = &'static str;

    fn try_from(request: wire::ChatSendRequest) -> Result<Self, Self::Error> {
        if request.attachments.len() > anima_types::CHAT_ATTACHMENT_MAX_COUNT {
            return Err("too many attachments");
        }

        let attachments = request
            .attachments
            .into_iter()
            .map(|attachment| {
                // Each descriptor's metadata errors precede its payload errors.
                let mut decoded = anima_types::AttachmentDescriptor {
                    mime_type: attachment.mime_type,
                    data: Arc::default(),
                    file_name: attachment.file_name,
                    url: attachment.url,
                };
                decoded.validate_metadata()?;
                let limit = anima_types::CHAT_ATTACHMENT_MAX_BYTES;
                if attachment.data.len() > max_encoded_len(limit) {
                    return Err("attachment too large");
                }
                let data = base64::engine::general_purpose::STANDARD
                    .decode(attachment.data)
                    .map_err(|_| "invalid attachment data")?;
                // The final base64 quartet can also encode one byte over the
                // limit. Reject it before inspecting the next descriptor.
                if data.len() > limit {
                    return Err("attachment too large");
                }
                decoded.data = Arc::from(data);
                Ok(decoded)
            })
            .collect::<Result<Vec<_>, Self::Error>>()?;

        let decoded = anima_types::ChatSendRequest {
            session_id: request.session_id,
            content: request.content,
            gen_ui: request.gen_ui,
            persona: request.persona,
            attachments,
            tools_enabled: request.tools_enabled.unwrap_or_default(),
            trigger_only: request.trigger_only,
            scene_hint: request.scene_hint,
        };
        decoded.validate()?;
        Ok(decoded)
    }
}

impl TryFrom<wire::VisionDescribeRequest> for anima_types::VisionDescribeRequest {
    type Error = &'static str;

    fn try_from(request: wire::VisionDescribeRequest) -> Result<Self, Self::Error> {
        let encoded = request.image_b64.trim();
        // MIME and presence precede decoding; prompt length follows it.
        anima_types::validate_vision_metadata(&request.mime_type, !encoded.is_empty(), None)?;
        if encoded.len() > max_encoded_len(anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES) {
            return Err("vision.describe: image too large (max 384 KiB decoded)");
        }
        let image = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "vision.describe: invalid image data")?;

        let decoded = anima_types::VisionDescribeRequest {
            provider_id: request.provider_id,
            model: request.model,
            image: Arc::from(image),
            mime_type: request.mime_type,
            prompt: request.prompt,
            timeout_ms: request.timeout_ms,
        };
        decoded.validate()?;
        Ok(decoded)
    }
}
