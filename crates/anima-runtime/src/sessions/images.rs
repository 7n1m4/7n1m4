// SPDX-License-Identifier: MIT
//! Explicit, read-only previews of embedded user-message images.

use std::io::Cursor;

use anima_types::{
    CHAT_ATTACHMENT_MAX_BYTES, CHAT_ATTACHMENT_MAX_COUNT, CHAT_ATTACHMENT_MIME_TYPES,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{ImageFormat, ImageReader, RgbaImage};
use rusqlite::OptionalExtension;
use serde::Deserialize;

use super::{valid_id, RuntimeError, RuntimeHandle, SessionError};

// 384 KiB of attachments at 4:3 base64 expansion, plus room for escaped
// filenames, URLs and JSON structure. Never parse unbounded imported metadata.
const MAX_METADATA_BYTES: usize = 576 * 1024;
const PREVIEW_SIDE: u32 = 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Embedded<'a> {
    mime_type: &'a str,
    data: &'a str,
}

fn embedded(source: &str) -> Option<(ImageFormat, Vec<u8>)> {
    let item: Embedded<'_> = serde_json::from_str(source).ok()?;
    if item.data.is_empty() || item.data.len() > CHAT_ATTACHMENT_MAX_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let mime = CHAT_ATTACHMENT_MIME_TYPES
        .iter()
        .find(|mime| mime.eq_ignore_ascii_case(item.mime_type))?;
    let bytes = STANDARD.decode(item.data).ok()?;
    if bytes.len() > CHAT_ATTACHMENT_MAX_BYTES {
        return None;
    }
    let format = image::guess_format(&bytes).ok()?;
    (format.to_mime_type() == *mime).then_some((format, bytes))
}

fn preview(format: ImageFormat, bytes: Vec<u8>) -> Option<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    // Bound the output before expanding grayscale or indexed data to RGBA.
    let image = if image.width() > PREVIEW_SIDE || image.height() > PREVIEW_SIDE {
        image.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE)
    } else {
        image
    };
    Some(image.into_rgba8())
}

impl RuntimeHandle {
    /// Preview one original attachment slot, never a URL, file or message body.
    /// Stale, absent and unrenderable images are unavailable (`None`).
    pub async fn preview_message_image(
        &self,
        session_id: &str,
        message_id: &str,
        index: usize,
        expected_revision: u64,
    ) -> Result<Option<RgbaImage>, SessionError> {
        valid_id(session_id)?;
        if index >= CHAT_ATTACHMENT_MAX_COUNT {
            return Ok(None);
        }
        let session_id = session_id.to_owned();
        let message_id = message_id.to_owned();
        self.read(move |services| {
            let current = || services.turns.history_revision(&session_id) == expected_revision;
            let source = {
                let _gate = services
                    .write_gate
                    .lock()
                    .map_err(|_| RuntimeError::Worker)?;
                if !current() {
                    return Ok(None);
                }
                let path = format!("$.attachments[{index}]");
                services.core.db.with_connection(|connection| {
                    // Project only this slot. Borrow its JSON until the bounded
                    // base64 read finishes; no copied page, row or encoded string.
                    Ok(connection
                        .query_row(
                            "select case when octet_length(metadata) <= ?4 then
                                case when json_valid(metadata) then metadata -> ?3 end end
                             from messages where session_id = ?1 and id = ?2 and role = 'user'",
                            anima_store::params![session_id, message_id, path, MAX_METADATA_BYTES],
                            |row| Ok(row.get_ref(0)?.as_str().ok().and_then(embedded)),
                        )
                        .optional()?
                        .flatten())
                })?
            };
            let Some((format, bytes)) = source else {
                return Ok(None);
            };
            // No database or writer lock while the image codec runs. A scrub
            // or replacement can commit here even if it reuses the same IDs.
            let pixels = preview(format, bytes);
            let _gate = services
                .write_gate
                .lock()
                .map_err(|_| RuntimeError::Worker)?;
            Ok(if current() { pixels } else { None })
        })
        .await
    }
}
