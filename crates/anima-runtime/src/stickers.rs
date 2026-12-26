// SPDX-License-Identifier: MIT
//! Profile-local sticker library. Only an explicit read of one sticker loads
//! its image; the library, save results and invalidations carry no image bytes.

use std::collections::HashMap;
use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use anima_store::{params, StoredSticker};
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use rusqlite::{types::ValueRef, Connection, Row};

use crate::{AppEvent, RuntimeError, RuntimeHandle, Services};

/// Maximum original file length, corresponding to the decoded payload ceiling
/// of the former 1 MiB envelope. No encoding is involved in local operations.
pub const MAX_STICKER_BYTES: usize = 768 * 1024;
/// Maximum width or height of an imported or previously saved sticker.
pub const MAX_STICKER_SIDE: u32 = 4096;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const PREVIEW_SIDE: u32 = 512;
const MAX_ID_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 1024;
const MAX_MIME_BYTES: usize = 128;
// SQLite calendar timestamps end at 9999-12-31 23:59:59.999 UTC.
const LAST_UNIX_MS: i64 = 253_402_300_799_999;

/// Local logical clock, advanced only by committed sticker mutations. Normal
/// same-tick delete/reinsert cycles need no per-ID state. A pre-existing row
/// ahead of this clock must not move *other* stickers into the distant future.
#[derive(Default)]
pub(crate) struct StickerClock {
    latest: i64,
    // Only such future-dated rows need a fence after deletion. Reimporting
    // consumes the fence; ordinary imports cannot grow this set.
    future_deletions: HashMap<String, i64>,
}

impl StickerClock {
    fn next(&self) -> Result<i64, StickerError> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| RuntimeError::Store)?;
        let now = i64::try_from(elapsed.as_millis()).map_err(|_| RuntimeError::Store)?;
        revision(
            now.max(
                self.latest
                    .checked_add(1)
                    .ok_or(StickerError::InvalidMetadata)?,
            ),
        )
    }
}

/// One metadata-only projection of the existing `stickers` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickerInfo {
    /// Stable, profile-wide identifier.
    pub id: String,
    /// Display name or original file name.
    pub name: String,
    /// Exact length of the original image BLOB in bytes.
    pub size: u64,
    /// Original creation time in Unix milliseconds.
    pub created_at: i64,
    /// Last change in Unix milliseconds; also fences edits and cached images.
    pub updated_at: i64,
    /// Optional user-visible label, never synthesized from the file name.
    pub label: Option<String>,
    /// Character binding; absent for global stickers.
    pub character_id: Option<String>,
    /// Stored media type, absent for untyped imports and older rows.
    pub mime_type: Option<String>,
}

/// An explicit image import or replacement. Metadata edits without an image
/// use [`RuntimeHandle::rename_sticker`] instead.
pub struct StickerPut {
    /// Profile-wide sticker identifier; existing rows cannot be retargeted.
    pub id: String,
    /// Display name or original file name.
    pub name: String,
    /// Original PNG, JPEG, GIF or WebP file bytes, not a preview.
    pub data: Vec<u8>,
    /// Optional display label.
    pub label: Option<String>,
    /// Character association. A replacement must preserve the current owner.
    pub character_id: Option<String>,
    /// Optional declared image type, checked against the decoded format.
    pub mime_type: Option<String>,
    /// `None` inserts only; a replacement requires the exact displayed revision.
    pub expected_updated_at: Option<i64>,
}

/// Sticker failures safe to present without exposing file, decoder or SQL details.
#[derive(Debug, thiserror::Error)]
pub enum StickerError {
    /// Missing, malformed or oversized sticker metadata.
    #[error("Check the sticker ID, name and optional details.")]
    InvalidMetadata,
    /// The picture is empty, unsupported, damaged or disagrees with its media type.
    #[error("Choose a valid PNG, JPEG, GIF or WebP image.")]
    InvalidImage,
    /// The file or decoded image exceeds the admission limits.
    #[error("Choose a smaller image (up to 768 KiB and 4096 pixels per side).")]
    TooLarge,
    /// An attempted edit referred to a deleted sticker.
    #[error("This sticker was not found.")]
    NotFound,
    /// A duplicate import, stale edit or attempted ownership change.
    #[error("The sticker changed. Refresh the library before trying again.")]
    Changed,
    /// The profile is closed or local storage could not complete the operation.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl From<anyhow::Error> for StickerError {
    fn from(error: anyhow::Error) -> Self {
        error
            .downcast::<Self>()
            .unwrap_or(Self::Runtime(RuntimeError::Store))
    }
}

fn text(value: &str, limit: usize) -> Result<&str, StickerError> {
    let value = value.trim();
    if value.is_empty() || value.len() > limit || value.chars().any(char::is_control) {
        return Err(StickerError::InvalidMetadata);
    }
    Ok(value)
}

fn revision(value: i64) -> Result<i64, StickerError> {
    if !(0..=LAST_UNIX_MS).contains(&value) {
        return Err(StickerError::InvalidMetadata);
    }
    Ok(value)
}

fn normalize(value: &mut String, limit: usize) -> Result<(), StickerError> {
    let trimmed = text(value, limit)?;
    if trimmed.len() != value.len() {
        *value = trimmed.to_owned();
    }
    Ok(())
}

fn check_size(size: u64) -> Result<(), StickerError> {
    if size == 0 {
        return Err(StickerError::InvalidImage);
    }
    if size > MAX_STICKER_BYTES as u64 {
        return Err(StickerError::TooLarge);
    }
    Ok(())
}

fn decode(bytes: &[u8], mime: Option<&str>) -> Result<DynamicImage, StickerError> {
    check_size(bytes.len() as u64)?;
    let format = image::guess_format(bytes).map_err(|_| StickerError::InvalidImage)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) || mime.is_some_and(|value| !value.trim().eq_ignore_ascii_case(format.to_mime_type()))
    {
        return Err(StickerError::InvalidImage);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_STICKER_SIDE);
    limits.max_image_height = Some(MAX_STICKER_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => StickerError::TooLarge,
        _ => StickerError::InvalidImage,
    })
}

/// Decode a picked document for preview on a blocking worker. Only the first
/// frame is used; previews are never enlarged and fit within 512×512 pixels.
pub fn decode_sticker(bytes: &[u8], mime: Option<&str>) -> Result<RgbaImage, StickerError> {
    let image = decode(bytes, mime)?;
    if image.width() > PREVIEW_SIDE || image.height() > PREVIEW_SIDE {
        Ok(image.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE).into_rgba8())
    } else {
        Ok(image.into_rgba8())
    }
}

impl RuntimeHandle {
    /// List the profile's library newest first, including each character binding.
    /// A malformed legacy descriptor does not hide the other valid entries.
    pub async fn list_stickers(&self) -> Result<Vec<StickerInfo>, StickerError> {
        self.read(|services| {
            Ok(services.core.db.with_connection(|connection| {
                // StickerRepo::list would eagerly materialize every full BLOB.
                let mut statement = connection.prepare(
                    "select id, name, case when typeof(data)='blob' then length(data) end,
                            created_at, updated_at, label, character_id, mime_type
                     from stickers order by updated_at desc, rowid desc",
                )?;
                let mut rows = statement.query([])?;
                let mut entries = Vec::new();
                let mut malformed = false;
                while let Some(row) = rows.next()? {
                    match metadata(row) {
                        Ok(info) => entries.push(info),
                        Err(StickerError::InvalidMetadata) => malformed = true,
                        Err(error) => return Err(error.into()),
                    }
                }
                if malformed && entries.is_empty() {
                    return Err(StickerError::InvalidMetadata.into());
                }
                Ok(entries)
            })?)
        })
        .await
    }

    /// Fetch one validated original image. Missing is distinct from an unreadable
    /// or invalid image. Use [`Self::preview_sticker`] for display only.
    pub async fn get_sticker(&self, id: &str) -> Result<Option<StoredSticker>, StickerError> {
        let id = text(id, MAX_ID_BYTES)?.to_owned();
        self.read(move |services| {
            let Some((info, data)) = load_image(services, &id)? else {
                return Ok(None);
            };
            decode(&data, info.mime_type.as_deref())?;
            Ok(Some(StoredSticker {
                id: info.id,
                name: info.name,
                data,
                created_at: info.created_at,
                updated_at: info.updated_at,
                label: info.label,
                character_id: info.character_id,
                mime_type: info.mime_type,
            }))
        })
        .await
    }

    /// Return only the requested sticker's bounded preview and the metadata of
    /// the same revision. Views can reject a late decode after an invalidation.
    pub async fn preview_sticker(
        &self,
        id: &str,
    ) -> Result<Option<(StickerInfo, RgbaImage)>, StickerError> {
        let id = text(id, MAX_ID_BYTES)?.to_owned();
        self.read(move |services| {
            let Some((info, data)) = load_image(services, &id)? else {
                return Ok(None);
            };
            let pixels = decode_sticker(&data, info.mime_type.as_deref())?;
            Ok(Some((info, pixels)))
        })
        .await
    }

    /// Insert a new sticker or replace a reviewed revision without changing its
    /// identity, creation time or character binding. A failed edit never inserts.
    pub async fn put_sticker(&self, mut input: StickerPut) -> Result<StickerInfo, StickerError> {
        // Do the bounded decode off the UI thread and outside the profile write
        // gate. The eventual SQL mutation, not this preparation, checks freshness.
        let input = self
            .read(move |_| -> Result<_, StickerError> {
                normalize(&mut input.id, MAX_ID_BYTES)?;
                normalize(&mut input.name, MAX_NAME_BYTES)?;
                if let Some(label) = &mut input.label {
                    normalize(label, MAX_NAME_BYTES)?;
                }
                if let Some(owner) = &mut input.character_id {
                    normalize(owner, MAX_ID_BYTES)?;
                }
                if let Some(mime) = &mut input.mime_type {
                    normalize(mime, MAX_MIME_BYTES)?;
                    mime.make_ascii_lowercase();
                }
                decode(&input.data, input.mime_type.as_deref())?;
                Ok(input)
            })
            .await?;
        self.write(move |services| {
            save(services, &input.id, input.expected_updated_at, |connection, stamp| {
                if let Some(expected) = input.expected_updated_at {
                    connection.execute(
                        "update stickers set name=?2, data=?3, updated_at=?4, label=?5, mime_type=?6
                         where id=?1 and character_id is ?7 and updated_at=?8",
                        params![input.id, input.name, input.data, stamp, input.label, input.mime_type, input.character_id, expected],
                    )
                } else {
                    connection.execute(
                        "insert into stickers (id, name, data, created_at, updated_at, label, character_id, mime_type)
                         values (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7) on conflict(id) do nothing",
                        params![input.id, input.name, input.data, stamp, input.label, input.character_id, input.mime_type],
                    )
                }
            })
        })
        .await
    }

    /// Update display metadata only; never read, re-encode or replace the BLOB.
    pub async fn rename_sticker(
        &self,
        id: &str,
        expected_updated_at: i64,
        name: String,
        label: Option<String>,
    ) -> Result<StickerInfo, StickerError> {
        let id = text(id, MAX_ID_BYTES)?.to_owned();
        self.write(move |services| {
            let name = text(&name, MAX_NAME_BYTES)?;
            let label = label.as_deref().map(|s| text(s, MAX_NAME_BYTES)).transpose()?;
            save(services, &id, Some(expected_updated_at), |connection, stamp| {
                connection.execute(
                    "update stickers set name=?2, label=?3, updated_at=?4 where id=?1 and updated_at=?5",
                    params![id, name, label, stamp, expected_updated_at],
                )
            })
        })
        .await
    }

    /// Delete the exact reviewed revision. A missing row returns `false`; a
    /// changed row is a conflict, not permission to delete its replacement.
    pub async fn delete_sticker(
        &self,
        id: &str,
        expected_updated_at: i64,
    ) -> Result<bool, StickerError> {
        let id = text(id, MAX_ID_BYTES)?.to_owned();
        revision(expected_updated_at)?;
        self.write(move |services| {
            let mut clock = services
                .sticker_clock
                .lock()
                .map_err(|_| RuntimeError::Worker)?;
            let next = clock.next()?;
            let deleted = services.core.db.with_connection(|connection| {
                let count = connection.execute(
                    "delete from stickers where id=?1 and updated_at=?2",
                    params![id, expected_updated_at],
                )?;
                if count == 0 && find(connection, &id)?.is_some() {
                    return Err(StickerError::Changed.into());
                }
                Ok(count == 1)
            })?;
            if deleted {
                clock.latest = next;
                if expected_updated_at > next {
                    clock.future_deletions.insert(id, expected_updated_at);
                }
                services.publish(AppEvent::StickersChanged);
            }
            Ok(deleted)
        })
        .await
    }
}

fn metadata(row: &Row<'_>) -> Result<StickerInfo, StickerError> {
    use StickerError::InvalidMetadata;
    // SQLite's dynamic typing permits legacy rows with invalid column types.
    // Check borrowed values before making owned strings for the view.
    let field = |index: usize, limit| {
        let value = row.get_ref(index).map_err(|_| InvalidMetadata)?;
        if matches!(value, ValueRef::Null) {
            return Ok(None);
        }
        let raw = value.as_str().map_err(|_| InvalidMetadata)?;
        if raw.len() > limit || raw.trim().is_empty() || raw.chars().any(char::is_control) {
            return Err(InvalidMetadata);
        }
        Ok(Some(raw.to_owned()))
    };
    let id = field(0, MAX_ID_BYTES)?.ok_or(InvalidMetadata)?;
    if id.trim() != id {
        return Err(InvalidMetadata);
    }
    Ok(StickerInfo {
        id,
        name: field(1, MAX_NAME_BYTES)?.ok_or(InvalidMetadata)?,
        size: row.get(2).map_err(|_| InvalidMetadata)?,
        created_at: revision(row.get(3).map_err(|_| InvalidMetadata)?)?,
        updated_at: revision(row.get(4).map_err(|_| InvalidMetadata)?)?,
        label: field(5, MAX_NAME_BYTES)?,
        character_id: field(6, MAX_ID_BYTES)?,
        mime_type: field(7, MAX_MIME_BYTES)?,
    })
}

fn find(connection: &Connection, id: &str) -> anyhow::Result<Option<StickerInfo>> {
    let mut statement = connection.prepare(
        "select id, name, case when typeof(data)='blob' then length(data) end,
                created_at, updated_at, label, character_id, mime_type
         from stickers where id=?1",
    )?;
    let mut rows = statement.query([id])?;
    Ok(rows.next()?.map(metadata).transpose()?)
}

fn load_image(
    services: &Services,
    id: &str,
) -> Result<Option<(StickerInfo, Vec<u8>)>, StickerError> {
    Ok(services.core.db.with_connection(|connection| {
        let Some(info) = find(connection, id)? else {
            return Ok(None);
        };
        // Check stored length before allocating, including for oversized legacy
        // rows. Keep both reads under the same connection guard, not the decode.
        check_size(info.size)?;
        let data = connection.query_row(
            "select data from stickers where id=?1 and updated_at=?2 and length(data)=?3",
            params![id, info.updated_at, info.size],
            |row| row.get(0),
        )?;
        Ok(Some((info, data)))
    })?)
}

fn save(
    services: &Services,
    id: &str,
    expected: Option<i64>,
    write: impl FnOnce(&Connection, i64) -> rusqlite::Result<usize>,
) -> Result<StickerInfo, StickerError> {
    let mut clock = services
        .sticker_clock
        .lock()
        .map_err(|_| RuntimeError::Worker)?;
    let next = clock.next()?;
    let previous = expected.or_else(|| clock.future_deletions.get(id).copied());
    let stamp = match previous {
        Some(value) => revision(next.max(revision(value)? + 1))?,
        None => next,
    };
    let saved = services.core.db.with_connection(|connection| {
        let transaction = connection.unchecked_transaction()?;
        let changed = write(&transaction, stamp)?;
        // Read back the actual creation time and BLOB size, not the values a
        // successful upsert might imply. Invalid readback rolls the edit back.
        let current = find(&transaction, id)?;
        if changed != 1 {
            return Err(if expected.is_some() && current.is_none() {
                StickerError::NotFound
            } else {
                StickerError::Changed
            }
            .into());
        }
        let saved = current.ok_or(RuntimeError::Store)?;
        if saved.updated_at != stamp {
            return Err(StickerError::InvalidMetadata.into());
        }
        transaction.commit()?;
        Ok(saved)
    })?;
    clock.latest = next;
    clock.future_deletions.remove(id);
    services.publish(AppEvent::StickersChanged);
    Ok(saved)
}
