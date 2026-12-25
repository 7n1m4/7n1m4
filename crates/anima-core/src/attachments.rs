// SPDX-License-Identifier: MIT

//! Storage-only codec for preserving the legacy message attachment metadata shape.

use anima_types::AttachmentDescriptor;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersistedAttachment<'a> {
    mime_type: &'a str,
    data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
}

#[derive(Serialize)]
struct PersistedMessageMetadata<'a> {
    attachments: Vec<PersistedAttachment<'a>>,
}

/// Encode decoded attachment bytes only when writing the legacy stored shape.
pub(crate) fn persisted_metadata(
    attachments: &[AttachmentDescriptor],
) -> Result<serde_json::Value, serde_json::Error> {
    let attachments = attachments
        .iter()
        .map(|attachment| PersistedAttachment {
            mime_type: &attachment.mime_type,
            data: STANDARD.encode(attachment.data.as_ref()),
            file_name: attachment.file_name.as_deref(),
            url: attachment.url.as_deref(),
        })
        .collect();
    serde_json::to_value(PersistedMessageMetadata { attachments })
}
