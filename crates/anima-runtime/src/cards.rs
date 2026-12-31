// SPDX-License-Identifier: MIT
//! Profile-local character documents, imports, and independent library flags.
//!
//! [`StoredCard`] owns the complete saved document, including fields the typed
//! [`CharacterCard`] view does not model. Raw editor saves replace that document
//! explicitly; reading the typed view never rewrites or normalizes saved data.

use std::collections::HashSet;
use std::fmt::Write;

use anima_core::cards::{
    extract_card_document_from_png, parse_card_json, AiriCompactionStrategy, AiriOutfit, CardSpec,
    CharacterCard, WrappedCard, CARD_IMPORT_MAX_BYTES,
};
use anima_store::{CardMetadata, CardMetadataRepo, CardRepo, Database, StoredCard};
use serde::Deserialize;
use serde_json::Value;

use crate::{AppEvent, RuntimeError, RuntimeHandle};

pub mod preferences;

/// User-safe card failure, without raw JSON, PNG contents, SQL, or paths.
#[derive(Debug, thiserror::Error)]
pub enum CardError {
    /// An identifier was empty after trimming.
    #[error("A card identifier is required.")]
    MissingId,
    /// A listing or document name was empty after trimming.
    #[error("A name is required.")]
    MissingName,
    /// The editor supplied no document.
    #[error("A JSON document is required.")]
    MissingDocument,
    /// The input was not valid JSON.
    #[error("The document is not valid JSON.")]
    InvalidJson,
    /// JSON was valid, but was not a card object.
    #[error("The document must be a JSON object.")]
    ObjectRequired,
    /// An object did not conform to the authoritative character-card schema.
    #[error("The document is not a valid character card.")]
    InvalidDocument,
    /// Editing the first greeting would overwrite a malformed list or item.
    #[error("Repair the greetings list in the JSON document before saving.")]
    InvalidGreetings,
    /// A generation control targets a non-object settings block.
    #[error("Repair the generation settings in the JSON document before saving.")]
    InvalidGeneration,
    /// The selected source or the final JSON document exceeds the import budget.
    #[error(
        "The character document exceeds the {} byte import limit.",
        CARD_IMPORT_MAX_BYTES
    )]
    TooLarge,
    /// The PNG was invalid or did not contain a readable character card.
    #[error("The PNG does not contain a readable character card.")]
    InvalidPng,
    /// A requested mutation or export targeted a card that no longer exists.
    #[error("The card was not found.")]
    NotFound,
    /// A newer edit would be lost if the open draft replaced this record.
    #[error("The saved character changed. Copy your edits, then reopen the character to apply them to the latest version.")]
    Changed,
    /// The runtime or its backing store could not complete the operation.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl From<anyhow::Error> for CardError {
    fn from(error: anyhow::Error) -> Self {
        Self::Runtime(RuntimeError::from(error))
    }
}

/// One explicit change to an existing character's local library flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardFlag {
    /// Set the liked state without changing the bookmark.
    Liked(bool),
    /// Set the bookmark without changing the liked state.
    Bookmarked(bool),
}

/// A keyset boundary in newest-first card order, not an offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardCursor {
    /// Last emitted record's update timestamp.
    pub updated_at: i64,
    /// Last emitted record's SQLite row identity, breaking timestamp ties.
    pub row_id: i64,
}

/// Complete stored records and an optional continuation boundary.
#[derive(Debug, PartialEq, Eq)]
pub struct CardPage {
    /// Cards with their actual documents, not optional metadata rows.
    pub records: Vec<StoredCard>,
    /// Continue after this boundary; absent when the scan is exhausted.
    pub next: Option<CardCursor>,
}

/// Exactly one explicit, already-read import source; no picker or tool starts.
pub enum CardImport {
    /// A full JSON character-card document, retaining unknown envelope fields.
    Json(String),
    /// Original PNG bytes with an embedded CCv2 or CCv3 card.
    Png(Vec<u8>),
}

impl CardImport {
    /// Picked and pasted JSON may wrap the card in a `card` member. A card
    /// with its own identity can also have an opaque vendor member of that name.
    pub fn from_json_input(mut document: String) -> Result<Self, CardError> {
        if document.len() > CARD_IMPORT_MAX_BYTES {
            return Err(CardError::TooLarge);
        }
        let value: Value = serde_json::from_str(&document).map_err(|_| CardError::InvalidJson)?;
        let root = value.as_object().ok_or(CardError::ObjectRequired)?;
        if !root.contains_key("name")
            && !root.contains_key("spec")
            && root.get("card").is_some_and(Value::is_object)
        {
            let range = member_span(&document, "card").ok_or(CardError::InvalidDocument)?;
            document.truncate(range.end);
            document.replace_range(..range.start, "");
        }
        Ok(Self::Json(document))
    }
}

/// A committed import, explicitly distinguishing collision renaming.
#[derive(Debug, PartialEq, Eq)]
pub enum CardImportOutcome {
    /// The original document name was available.
    Imported(StoredCard),
    /// The listing and document name received the same incrementing suffix.
    Renamed(StoredCard),
}

/// The saved JSON captured when the user requested export. A chooser must not
/// keep the profile alive or substitute a later edit for this document.
pub struct CardExport {
    runtime: RuntimeHandle,
    document: String,
}

impl CardExport {
    /// Consume the snapshot for a pathless native document, without re-encoding it.
    pub fn into_bytes(self) -> Vec<u8> {
        self.document.into_bytes()
    }

    /// Atomically save the snapshot outside the originating profile's protected
    /// roots. A closed profile can no longer authorize a destination.
    pub async fn save(
        self,
        destination: std::path::PathBuf,
    ) -> Result<usize, crate::transfer::TransferError> {
        let Self { runtime, document } = self;
        runtime
            .read(move |s| {
                crate::transfer::save_document(s, &destination, document.as_bytes())?;
                Ok(document.len())
            })
            .await
    }
}

/// Parse a raw editor document with the existing CCv2/CCv3/flat-card parser.
///
/// Failures are typed and never carry the submitted document. Successful parsing
/// is only a typed view: callers should retain the original document when editing
/// fields the schema does not model.
pub fn parse_document(document: &str) -> Result<CharacterCard, CardError> {
    if document.trim().is_empty() {
        return Err(CardError::MissingDocument);
    }
    match parse_card_json(document.as_bytes()) {
        Ok(card) => {
            if card.name().trim().is_empty() {
                return Err(CardError::MissingName);
            }
            Ok(card)
        }
        Err(_) => {
            let value: Value =
                serde_json::from_str(document).map_err(|_| CardError::InvalidJson)?;
            if value.is_object() {
                Err(CardError::InvalidDocument)
            } else {
                Err(CardError::ObjectRequired)
            }
        }
    }
}

impl RuntimeHandle {
    /// Read every saved card, newest first, with no implicit 200-record cap.
    ///
    /// Metadata-only identifiers do not fabricate library entries; ordinary
    /// cards remain visible even when no liked/bookmarked row has been saved.
    pub async fn cards(&self) -> Result<Vec<StoredCard>, CardError> {
        self.read(|s| Ok(scan_cards(&s.core.db, usize::MAX, None)?.records))
            .await
    }

    /// Read a newest-first keyset page, including each card's full document.
    /// A zero limit yields an exhausted empty page.
    pub async fn cards_page(
        &self,
        limit: usize,
        before: Option<CardCursor>,
    ) -> Result<CardPage, CardError> {
        self.read(move |s| scan_cards(&s.core.db, limit, before))
            .await
    }

    /// Read the actual stored record; an unknown identifier is absence, not an
    /// invented document. Raw documents remain available for repair or export.
    pub async fn card(&self, id: &str) -> Result<Option<StoredCard>, CardError> {
        let id = identifier(id)?;
        self.read(move |s| Ok(CardRepo::new(s.core.db.clone()).get(&id)?))
            .await
    }

    /// Read a card through the authoritative typed schema without changing its
    /// stored document. Invalid persisted JSON is an error, never an empty card.
    pub async fn card_document(&self, id: &str) -> Result<Option<CharacterCard>, CardError> {
        let id = identifier(id)?;
        self.read(move |s| {
            CardRepo::new(s.core.db.clone())
                .get(&id)?
                .map(|card| parse_document(&card.document))
                .transpose()
        })
        .await
    }

    /// Create a validated full document with a generated, stable identity.
    /// The trimmed listing name is explicit and independent of document fields.
    pub async fn create_card(&self, name: &str, document: String) -> Result<StoredCard, CardError> {
        let name = listing_name(name)?;
        self.write(move |s| {
            parse_document(&document)?;
            let card = CardRepo::new(s.core.db.clone()).insert(
                &anima_core::new_card_id(),
                &document,
                &name,
            )?;
            s.publish(AppEvent::CardsChanged);
            Ok(card)
        })
        .await
    }

    /// Explicitly replace a validated raw document, preserving identity and
    /// creation time. `None` retains the existing listing name; a supplied blank
    /// name is an error. Unknown fields in the submitted document are untouched.
    pub async fn update_card(
        &self,
        id: &str,
        name: Option<&str>,
        document: String,
    ) -> Result<StoredCard, CardError> {
        self.replace_card(
            identifier(id)?,
            None,
            name.map(listing_name).transpose()?,
            document,
        )
        .await
    }

    /// Save a library draft only while the listing and full source document
    /// still match the version the editor opened, including stage metadata.
    pub async fn update_card_if_unchanged(
        &self,
        original: StoredCard,
        name: &str,
        document: String,
    ) -> Result<StoredCard, CardError> {
        self.replace_card(
            identifier(&original.id)?,
            Some(original),
            Some(listing_name(name)?),
            document,
        )
        .await
    }

    async fn replace_card(
        &self,
        id: String,
        original: Option<StoredCard>,
        name: Option<String>,
        document: String,
    ) -> Result<StoredCard, CardError> {
        self.write(move |s| {
            let repo = CardRepo::new(s.core.db.clone());
            let existing = current_card(&repo, &id, original.as_ref())?;
            parse_document(&document)?;
            commit_card(s, existing, name, document)
        })
        .await
    }

    /// Persist exclusive outfit selection on the latest saved document only.
    ///
    /// Outfit identifiers match exactly. The first saved AIRI object (wrapped
    /// before flat) supplies the list, falling back to root `outfits` only when
    /// that canonical list is absent or null. Unknown fields and other lists
    /// remain untouched; caller-owned editor drafts are not an input.
    ///
    /// Missing, unreadable, duplicate-ID, or unmatched outfit lists return
    /// [`CardError::InvalidDocument`] without writing. Return the actual saved
    /// record only after the update commits.
    pub async fn set_card_outfit(
        &self,
        id: &str,
        outfit_id: &str,
    ) -> Result<StoredCard, CardError> {
        self.save_outfit(identifier(id)?, None, outfit_id).await
    }

    /// Select an outfit without rebasing an open editor onto unrelated changes
    /// it has not seen. Never submit unsaved draft fields with this selection.
    pub async fn set_card_outfit_if_unchanged(
        &self,
        original: StoredCard,
        outfit_id: &str,
    ) -> Result<StoredCard, CardError> {
        self.save_outfit(identifier(&original.id)?, Some(original), outfit_id)
            .await
    }

    async fn save_outfit(
        &self,
        id: String,
        original: Option<StoredCard>,
        outfit_id: &str,
    ) -> Result<StoredCard, CardError> {
        if outfit_id.trim().is_empty() {
            return Err(CardError::InvalidDocument);
        }
        let outfit_id = outfit_id.to_owned();
        self.mutate_saved_card(id, original, move |source| {
            select_outfit_document(source, &outfit_id)
        })
        .await
    }

    /// Save a user-selected local model descriptor without opening or loading
    /// the file. Supported kinds are `vrm`, `live2d`, `mmd`, `spine`, and `tachie`.
    ///
    /// Replace stale inline descriptors in both AIRI mirrors and clear catalog
    /// selection from `active_state` and `modules`. Paths are stored exactly as
    /// supplied; an empty path or unsupported kind is an invalid document.
    pub async fn set_card_model(
        &self,
        id: &str,
        kind: &str,
        path: &str,
    ) -> Result<StoredCard, CardError> {
        let id = id.to_owned();
        let kind = kind.to_owned();
        let path = path.to_owned();
        self.write(move |services| save_card_model(services, &id, &kind, &path))
            .await
    }

    /// Save a user-selected catalog model identity in both active-state/module
    /// mirrors, removing stale inline descriptors that would take precedence.
    /// This does not resolve, download, or load the selected catalog asset.
    pub async fn select_card_model(
        &self,
        id: &str,
        model_id: &str,
    ) -> Result<StoredCard, CardError> {
        let id = identifier(id)?;
        let model_id = identifier(model_id)?;
        self.mutate_saved_card(id, None, move |source| {
            edit_mirrors(source, |airi| model_fields(airi, &model_id, None))
        })
        .await
    }

    /// Save an explicit per-card background choice in both active-state/module
    /// mirrors. `none` is a durable clear, never deletion of the selection key.
    /// The scene library remains independently owned; no asset is read here.
    pub async fn set_card_background(
        &self,
        id: &str,
        scene_id: &str,
    ) -> Result<StoredCard, CardError> {
        let id = identifier(id)?;
        let scene_id = identifier(scene_id)?;
        self.mutate_saved_card(id, None, move |source| {
            edit_mirrors(source, |_| active_fields("activeBackgroundId", &scene_id))
        })
        .await
    }

    async fn mutate_saved_card(
        &self,
        id: String,
        original: Option<StoredCard>,
        mutation: impl FnOnce(&str) -> Result<String, CardError> + Send + 'static,
    ) -> Result<StoredCard, CardError> {
        self.write(move |s| mutate_document(s, &id, original.as_ref(), mutation))
            .await
    }

    /// Delete a card and its metadata atomically. `false` explicitly means it
    /// was already absent; a failed transaction never reports successful removal.
    pub async fn delete_card(&self, id: &str) -> Result<bool, CardError> {
        let id = identifier(id)?;
        self.write(move |s| {
            let deleted = CardRepo::new(s.core.db.clone()).delete(&id)?;
            if deleted {
                s.publish(AppEvent::CardsChanged);
            }
            Ok(deleted)
        })
        .await
    }

    /// Read the local flags for exactly this normalized identifier. Missing
    /// metadata is the repository's all-false value, not a new library record.
    pub async fn card_metadata(&self, id: &str) -> Result<CardMetadata, CardError> {
        let id = identifier(id)?;
        self.read(move |s| Ok(CardMetadataRepo::new(s.core.db.clone()).get(&id)?))
            .await
    }

    /// Set one flag on an existing card and return both committed flags.
    /// A stale view cannot overwrite the other flag or recreate metadata after
    /// deletion. An already satisfied request returns the latest pair unchanged.
    pub async fn set_card_flag(&self, id: &str, flag: CardFlag) -> Result<CardMetadata, CardError> {
        let id = identifier(id)?;
        self.write(move |s| {
            // The same writer gate serializes deletion and both flag writers.
            // Check existence without loading a potentially large card document.
            let exists: bool = s.core.db.with_connection(|conn| {
                Ok(conn.query_row(
                    "select exists(select 1 from cards where id = ?1)",
                    [&id],
                    |row| row.get(0),
                )?)
            })?;
            if !exists {
                return Err(CardError::NotFound);
            }
            let repo = CardMetadataRepo::new(s.core.db.clone());
            let current = repo.get(&id)?;
            let mut next = current;
            match flag {
                CardFlag::Liked(value) => next.liked = value,
                CardFlag::Bookmarked(value) => next.bookmarked = value,
            }
            if next != current {
                repo.set(&id, next.liked, next.bookmarked)?;
                s.publish(AppEvent::CardFlagsChanged);
            }
            Ok(next)
        })
        .await
    }

    /// Save both explicit flags without toggling, changing the document, or
    /// writing another selected card's metadata. Return only after commit.
    pub async fn set_card_metadata(
        &self,
        id: &str,
        metadata: CardMetadata,
    ) -> Result<CardMetadata, CardError> {
        let id = identifier(id)?;
        self.write(move |s| {
            CardMetadataRepo::new(s.core.db.clone()).set(
                &id,
                metadata.liked,
                metadata.bookmarked,
            )?;
            s.publish(AppEvent::CardFlagsChanged);
            Ok(metadata)
        })
        .await
    }

    /// Export the saved JSON text verbatim, without a picker or file write.
    pub async fn export_card(&self, id: &str) -> Result<String, CardError> {
        let id = identifier(id)?;
        self.read(move |s| {
            CardRepo::new(s.core.db.clone())
                .get(&id)?
                .map(|card| card.document)
                .ok_or(CardError::NotFound)
        })
        .await
    }

    /// Fetch the selected card before opening a destination chooser. Both local
    /// paths and native document providers receive this same saved revision.
    pub async fn prepare_card_export(&self, id: &str) -> Result<CardExport, CardError> {
        let document = self.export_card(id).await?;
        Ok(CardExport {
            runtime: self.clone(),
            document,
        })
    }

    /// Import one document without executing its extension contents. Name
    /// collision resolution and insertion share the runtime's serialized write
    /// gate; only a committed insert returns an import outcome.
    pub async fn import_card(&self, source: CardImport) -> Result<CardImportOutcome, CardError> {
        let size = match &source {
            CardImport::Json(document) => document.len(),
            CardImport::Png(bytes) => bytes.len(),
        };
        if size > CARD_IMPORT_MAX_BYTES {
            return Err(CardError::TooLarge);
        }
        self.write(move |s| {
            let (parsed, document) = match source {
                CardImport::Json(document) => {
                    let parsed = parse_document(&document)?;
                    if !document.trim_start().starts_with('{') {
                        return Err(CardError::ObjectRequired);
                    }
                    (parsed, document)
                }
                CardImport::Png(bytes) => {
                    let (card, document) = extract_card_document_from_png(&bytes)
                        .map_err(|_| CardError::InvalidPng)?;
                    if card.name().trim().is_empty() {
                        return Err(CardError::MissingName);
                    }
                    (card, document)
                }
            };
            let repo = CardRepo::new(s.core.db.clone());
            let name = repo.unique_name(parsed.name())?;
            let renamed = name != parsed.name();
            let document = if renamed {
                rename_document(document, &name)?
            } else {
                document
            };
            let card = repo.insert(&anima_core::new_card_id(), &document, &name)?;
            s.publish(AppEvent::CardsChanged);
            Ok(if renamed {
                CardImportOutcome::Renamed(card)
            } else {
                CardImportOutcome::Imported(card)
            })
        })
        .await
    }
}

/// Called under the runtime writer, including by pathless file imports that
/// must not release their rollback guard until the descriptor is committed.
pub(crate) fn save_card_model(
    services: &crate::Services,
    id: &str,
    kind: &str,
    path: &str,
) -> Result<StoredCard, CardError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(CardError::MissingId);
    }
    let kind = kind.trim();
    if !MODEL_KINDS.contains(&kind) || path.trim().is_empty() {
        return Err(CardError::InvalidDocument);
    }
    mutate_document(services, id, None, |source| {
        edit_mirrors(source, |airi| model_fields(airi, "", Some((kind, path))))
    })
}

fn mutate_document(
    services: &crate::Services,
    id: &str,
    original: Option<&StoredCard>,
    mutation: impl FnOnce(&str) -> Result<String, CardError>,
) -> Result<StoredCard, CardError> {
    let repo = CardRepo::new(services.core.db.clone());
    let saved = current_card(&repo, id, original)?;
    let document = mutation(&saved.document)?;
    commit_card(services, saved, None, document)
}

// Chat can consume a pending dream outside the runtime writer gate. Compare
// the exact row used for the edit, not the collision-prone millisecond stamp.
fn commit_card(
    services: &crate::Services,
    mut saved: StoredCard,
    name: Option<String>,
    document: String,
) -> Result<StoredCard, CardError> {
    saved.updated_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| RuntimeError::Store)?
        .as_millis() as i64;
    let affected = services.core.db.with_connection(|connection| {
        Ok(connection.execute(
            "update cards set document = ?1, updated_at = ?2, name = coalesce(?3, name)
             where id = ?4 and created_at = ?5 and name = ?6 and document = ?7",
            anima_store::params![
                document,
                saved.updated_at,
                name,
                saved.id,
                saved.created_at,
                saved.name,
                saved.document,
            ],
        )?)
    })?;
    if affected != 1 {
        return Err(CardError::Changed);
    }
    // No fallible reload after a successful update: the asset owner must never
    // roll back a file that the committed card now references.
    saved.document = document;
    if let Some(name) = name {
        saved.name = name;
    }
    services.publish(AppEvent::CardsChanged);
    Ok(saved)
}

fn current_card(
    repo: &CardRepo,
    id: &str,
    original: Option<&StoredCard>,
) -> Result<StoredCard, CardError> {
    let current = repo.get(id)?.ok_or(CardError::NotFound)?;
    if original.is_some_and(|before| {
        before.id != current.id
            || before.created_at != current.created_at
            || before.name != current.name
            || before.document != current.document
    }) {
        return Err(CardError::Changed);
    }
    Ok(current)
}

fn identifier(id: &str) -> Result<String, CardError> {
    let id = id.trim();
    if id.is_empty() {
        Err(CardError::MissingId)
    } else {
        Ok(id.to_owned())
    }
}

fn listing_name(name: &str) -> Result<String, CardError> {
    let name = name.trim();
    if name.is_empty() {
        Err(CardError::MissingName)
    } else {
        Ok(name.to_owned())
    }
}

const MODEL_KINDS: [&str; 5] = ["vrm", "live2d", "mmd", "spine", "tachie"];

type Fields = Vec<(&'static str, Edit)>;

fn active_fields(field: &'static str, value: &str) -> Fields {
    ["active_state", "modules"]
        .into_iter()
        .map(|group| (group, Edit::field(field, Edit::Set(Value::from(value)))))
        .collect()
}

fn model_fields(airi: &Value, id: &str, file: Option<(&str, &str)>) -> Fields {
    let mut fields = active_fields("displayModelId", id);
    if airi.get("displayModelId").is_some() {
        fields.push(("displayModelId", Edit::Set(Value::from(id))));
    }
    for kind in MODEL_KINDS {
        if let Some((_, path)) = file.filter(|(selected, _)| *selected == kind) {
            let descriptor = serde_json::json!({"source": "file", "file": path});
            fields.push((kind, Edit::Set(descriptor)));
        } else if airi.get(kind).is_some() {
            fields.push((kind, Edit::Delete));
        }
    }
    fields
}

fn edit_mirrors(source: &str, fields: impl Fn(&Value) -> Fields) -> Result<String, CardError> {
    let document: Value = serde_json::from_str(source).map_err(|_| CardError::InvalidJson)?;
    if !document.is_object() {
        return Err(CardError::InvalidDocument);
    }
    let edits = mirror_fields(&document, fields);
    Edit::Object(edits).apply(source)
}

// Only an existing object-valued data member is a second mirror host. An
// empty edit for a host must not create extensions or airi during removal.
fn mirror_fields(document: &Value, fields: impl Fn(&Value) -> Fields) -> Fields {
    let mut edits = Vec::new();
    for (wrapped, host) in [(false, document), (true, &document["data"])] {
        if !host.is_object() {
            continue;
        }
        let changes = fields(&host["extensions"]["airi"]);
        if changes.is_empty() {
            continue;
        }
        let airi = Edit::field("airi", Edit::Object(changes));
        if wrapped {
            edits.push(("data", Edit::field("extensions", airi)));
        } else {
            edits.push(("extensions", airi));
        }
    }
    edits
}

pub(super) fn clear_card_background(source: &str, id: &str) -> Result<Option<String>, CardError> {
    let document: Value = serde_json::from_str(source).map_err(|_| CardError::InvalidJson)?;
    let changes = mirror_fields(&document, |airi| {
        ["active_state", "modules"]
            .into_iter()
            .filter(|group| airi[*group]["activeBackgroundId"].as_str().map(str::trim) == Some(id))
            .map(|group| {
                (
                    group,
                    Edit::field("activeBackgroundId", Edit::Set(Value::from("none"))),
                )
            })
            .collect()
    });
    if changes.is_empty() {
        return Ok(None);
    }
    Edit::Object(changes).apply(source).map(Some)
}

// An explicitly empty native prompt suppresses the CC prompt. A non-string
// vendor value is not a prompt and must not be overwritten by the editor.
pub(crate) fn resolve_system_prompt<'a>(
    camel: Option<&'a Value>,
    snake: &'a str,
) -> (&'static str, &'a str) {
    match camel.and_then(Value::as_str) {
        Some(text) => ("systemPrompt", text),
        None => ("system_prompt", snake),
    }
}

fn form_prompt(identity: &Value) -> (&'static str, &str) {
    resolve_system_prompt(
        identity.get("systemPrompt"),
        identity["system_prompt"].as_str().unwrap_or_default(),
    )
}

/// The prompt Chat would use from a flat identity or a wrapper's `data`.
pub fn card_form_system_prompt(identity: &Value) -> &str {
    form_prompt(identity).1
}

/// Changed Library controls, applied to the current raw draft, not the saved
/// baseline. An absent control is untouched. For generation options `Some(None)`
/// removes the option, distinct from selecting the compaction strategy `none`.
#[derive(Default, PartialEq, Eq)]
pub struct CardFormEdits<'a> {
    /// New or changed name on the document identity.
    pub name: Option<&'a str>,
    /// Character description, including an explicit clear.
    pub description: Option<&'a str>,
    /// Personality summary.
    pub personality: Option<&'a str>,
    /// Scenario or setting.
    pub scenario: Option<&'a str>,
    /// Effective native or CC system prompt.
    pub system_prompt: Option<&'a str>,
    /// First native greeting, or CC first message if there is no native list.
    pub greeting: Option<&'a str>,
    /// Explicitly enable or disable generation overrides without clearing the preset.
    pub generation_enabled: Option<bool>,
    /// Output token budget.
    pub max_tokens: Option<Option<serde_json::Number>>,
    /// Sampling temperature.
    pub temperature: Option<Option<serde_json::Number>>,
    /// Nucleus sampling threshold.
    pub top_p: Option<Option<serde_json::Number>>,
    /// Document context width.
    pub context_width: Option<Option<serde_json::Number>>,
    /// Context compaction policy.
    pub strategy: Option<Option<AiriCompactionStrategy>>,
}

impl CardFormEdits<'_> {
    /// Compose the candidate without rewriting untouched source tokens. Raw-only
    /// edits keep the exact text; creation and revision-checked saves still
    /// validate the resulting complete card before committing it.
    pub fn apply(self, source: &str) -> Result<String, CardError> {
        let document: Value = serde_json::from_str(source).map_err(|_| CardError::InvalidJson)?;
        if !document.is_object() {
            return Err(CardError::ObjectRequired);
        }
        if self == Self::default() {
            return Ok(source.to_owned());
        }

        // A vendor `data` member alone does not declare a wrapper. Conversely,
        // a malformed CC envelope must never redirect an edit to a vendor root
        // name. Inspect the source: Value has already collapsed duplicate keys.
        let wrapped = if document.get("spec").is_some() {
            if serde_json::from_str::<WrappedCard>(source).is_ok() {
                true
            } else if CardSpec::deserialize(&document["spec"]).is_ok()
                || member_span(source, "spec").is_none()
            {
                return Err(CardError::InvalidDocument);
            } else {
                false
            }
        } else {
            false
        };
        let data = if wrapped {
            &document["data"]
        } else {
            &document
        };
        let mut fields = Vec::new();
        let name = self.name.map(str::trim);
        if name == Some("") {
            return Err(CardError::MissingName);
        }
        for (key, value) in [
            ("name", name),
            ("description", self.description),
            ("personality", self.personality),
            ("scenario", self.scenario),
        ] {
            if let Some(text) = value {
                fields.push((key, Edit::Set(Value::from(text))));
            }
        }
        if let Some(prompt) = self.system_prompt {
            let (key, _) = form_prompt(data);
            // If the last camel value isn't a string, an earlier duplicate
            // could still have selected the other alias before key collapse.
            if key == "system_prompt" && data.get("systemPrompt").is_some() {
                let identity = if wrapped {
                    &source[member_span(source, "data").ok_or(CardError::InvalidDocument)?]
                } else {
                    source
                };
                member_span(identity, "systemPrompt").ok_or(CardError::InvalidDocument)?;
            }
            fields.push((key, Edit::Set(Value::from(prompt))));
        }
        if let Some(greeting) = self.greeting {
            let value = Value::from(greeting);
            fields.push(if data.get("greetings").is_some() {
                ("greetings", Edit::FirstGreeting(value))
            } else {
                ("first_mes", Edit::Set(value))
            });
        }
        let mut known = Vec::new();
        for (key, change) in [
            ("maxTokens", self.max_tokens),
            ("temperature", self.temperature),
            ("topP", self.top_p),
            ("contextWidth", self.context_width),
        ] {
            if let Some(value) = change {
                known.push((
                    key,
                    value.map_or(Edit::Delete, |n| Edit::Set(Value::Number(n))),
                ));
            }
        }
        if self.generation_enabled.is_some() || !known.is_empty() || self.strategy.is_some() {
            let generation = generation_edits(data, self.generation_enabled, known, self.strategy)?;
            fields.push((
                "extensions",
                Edit::field("airi", Edit::field("generation", generation)),
            ));
        }
        let edits = Edit::Object(fields);
        if wrapped {
            Edit::field("data", edits).apply(source)
        } else {
            edits.apply(source)
        }
    }
}

fn generation_edits(
    data: &Value,
    enabled: Option<bool>,
    known: Fields,
    strategy: Option<Option<AiriCompactionStrategy>>,
) -> Result<Edit, CardError> {
    fn object(value: &Value) -> Result<&Value, CardError> {
        if value.is_null() || value.is_object() {
            Ok(value)
        } else {
            Err(CardError::InvalidGeneration)
        }
    }
    let extensions = object(&data["extensions"])?;
    let airi = object(&extensions["airi"])?;
    let generation = object(&airi["generation"])?;
    let mut fields = Vec::new();
    if let Some(enabled) = enabled {
        fields.push(("enabled", Edit::Set(Value::Bool(enabled))));
    }
    if !known.is_empty() {
        object(&generation["known"])?;
        fields.push(("known", Edit::Object(known)));
    }
    if let Some(strategy) = strategy {
        let compaction = object(&generation["compaction"])?;
        let edit = match strategy {
            Some(value) => {
                let value =
                    serde_json::to_value(value).map_err(|_| CardError::InvalidGeneration)?;
                Edit::field("strategy", Edit::Set(value))
            }
            // Prune only if this removal emptied the object. A raw draft may
            // already have removed strategy but deliberately kept an empty block.
            None if compaction.get("strategy").is_some() => {
                Edit::Prune(vec![("strategy", Edit::Delete)])
            }
            None => Edit::field("strategy", Edit::Delete),
        };
        fields.push(("compaction", edit));
    }
    Ok(Edit::Object(fields))
}

/// Select one exact outfit ID in a saved document or an unsaved editor draft.
/// Only the canonical list's `defaultEnabled` flags change. Invalid lists,
/// duplicate or blank IDs and missing selections fail without writing anything.
pub fn select_outfit_document(source: &str, selected_id: &str) -> Result<String, CardError> {
    let document: Value = serde_json::from_str(source).map_err(|_| CardError::InvalidJson)?;
    let canonical = [
        ("/data/extensions/airi", "/data/extensions/airi/outfits"),
        ("/extensions/airi", "/extensions/airi/outfits"),
    ]
    .into_iter()
    .find(|(airi, _)| document.pointer(airi).is_some_and(Value::is_object))
    .map(|(_, outfits)| outfits)
    .unwrap_or_else(|| {
        if document.pointer("/data/extensions").is_some() {
            "/data/extensions/airi/outfits"
        } else {
            "/extensions/airi/outfits"
        }
    });
    let path = if document.pointer(canonical).is_none_or(Value::is_null) {
        "/outfits"
    } else {
        canonical
    };
    let outfits = document
        .pointer(path)
        .and_then(Value::as_array)
        .ok_or(CardError::InvalidDocument)?;
    let mut ids = HashSet::with_capacity(outfits.len());
    let mut selected = None;
    for (index, item) in outfits.iter().enumerate() {
        // Serde can also decode a positional sequence as a struct, but we
        // must be able to patch a named property on the original JSON object.
        if !item.is_object() {
            return Err(CardError::InvalidDocument);
        }
        let outfit = AiriOutfit::deserialize(item).map_err(|_| CardError::InvalidDocument)?;
        if outfit.id.trim().is_empty() {
            return Err(CardError::InvalidDocument);
        }
        if outfit.id == selected_id {
            selected = Some(index);
        }
        if !ids.insert(outfit.id) {
            return Err(CardError::InvalidDocument);
        }
    }
    let rows = Edit::Outfits(selected.ok_or(CardError::InvalidDocument)?);
    path.trim_start_matches('/')
        .rsplit('/')
        .fold(rows, |edit, key| Edit::field(key, edit))
        .apply(source)
}

fn scan_cards(
    db: &Database,
    limit: usize,
    before: Option<CardCursor>,
) -> Result<CardPage, CardError> {
    if limit == 0 {
        return Ok(CardPage {
            records: Vec::new(),
            next: None,
        });
    }
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    Ok(db.with_connection(|conn| {
        let mut statement = conn.prepare(
            "select id, name, document, created_at, updated_at, rowid from cards
             where ?1 is null or updated_at < ?1 or (updated_at = ?1 and rowid < ?2)
             order by updated_at desc, rowid desc limit ?3",
        )?;
        let mut rows = statement.query(anima_store::params![
            before.map(|cursor| cursor.updated_at),
            before.map(|cursor| cursor.row_id),
            fetch,
        ])?;
        let mut records = Vec::new();
        let mut last = None;
        let mut next = None;
        while let Some(row) = rows.next()? {
            if records.len() == limit {
                next = last;
                break;
            }
            let card = StoredCard {
                id: row.get(0)?,
                name: row.get(1)?,
                document: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            };
            last = Some(CardCursor {
                updated_at: card.updated_at,
                row_id: row.get(5)?,
            });
            records.push(card);
        }
        Ok(CardPage { records, next })
    })?)
}

// Serde consumes each member of an already validated object, including escapes
// and nested content. Preserve source spans: Value can round opaque numeric IDs.
fn visit_members(
    object: &str,
    mut visit: impl FnMut(&str, usize, std::ops::Range<usize>) -> Result<(), CardError>,
) -> Result<(), CardError> {
    let mut rest = object
        .trim_start()
        .strip_prefix('{')
        .ok_or(CardError::InvalidDocument)?
        .trim_start();
    while !rest.starts_with('}') {
        let key_start = object.len() - rest.len();
        let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let key = keys
            .next()
            .and_then(Result::ok)
            .ok_or(CardError::InvalidDocument)?;
        rest = rest[keys.byte_offset()..]
            .trim_start()
            .strip_prefix(':')
            .ok_or(CardError::InvalidDocument)?
            .trim_start();
        let mut values =
            serde_json::Deserializer::from_str(rest).into_iter::<serde::de::IgnoredAny>();
        values
            .next()
            .and_then(Result::ok)
            .ok_or(CardError::InvalidDocument)?;
        let start = object.len() - rest.len();
        let end = start + values.byte_offset();
        visit(&key, key_start, start..end)?;
        let tail = object[end..].trim_start();
        if tail.starts_with('}') {
            break;
        }
        rest = tail
            .strip_prefix(',')
            .ok_or(CardError::InvalidDocument)?
            .trim_start();
    }
    Ok(())
}

// The decoded Value is a read-only projection. Only newly authored values
// may pass through serde's encoder: even a vendor ID inside an edited outfit
// can exceed u64. Distinguish replacing a descriptor from editing its fields.
enum Edit {
    Set(Value),
    Delete,
    Object(Fields),
    // Remove fields, omitting the object only if no siblings survive.
    Prune(Fields),
    FirstGreeting(Value),
    Outfits(usize),
}

impl Edit {
    fn field(key: &'static str, edit: Self) -> Self {
        Self::Object(vec![(key, edit)])
    }

    // A control cleared after a raw edit must not recreate a missing branch.
    // Still traverse present objects so duplicate edited paths are rejected.
    fn creates_value(&self) -> bool {
        match self {
            Self::Delete | Self::Prune(_) => false,
            Self::Object(fields) => fields.iter().any(|(_, edit)| edit.creates_value()),
            Self::Set(_) | Self::FirstGreeting(_) | Self::Outfits(_) => true,
        }
    }

    fn apply(self, source: &str) -> Result<String, CardError> {
        let mut out = String::with_capacity(source.len());
        self.write(source, &mut out)?;
        Ok(out)
    }

    fn write(&self, source: &str, out: &mut String) -> Result<(), CardError> {
        match self {
            Self::Set(value) => write!(out, "{value}").map_err(|_| CardError::InvalidDocument)?,
            Self::Delete => unreachable!("deletions are handled by the enclosing object"),
            Self::FirstGreeting(value) => {
                let rest = source
                    .strip_prefix('[')
                    .ok_or(CardError::InvalidGreetings)?
                    .trim_start();
                let tail = if rest.starts_with(']') {
                    rest
                } else {
                    if !rest.starts_with('"') {
                        return Err(CardError::InvalidGreetings);
                    }
                    let mut head = serde_json::Deserializer::from_str(rest)
                        .into_iter::<serde::de::IgnoredAny>();
                    head.next()
                        .and_then(Result::ok)
                        .ok_or(CardError::InvalidGreetings)?;
                    &rest[head.byte_offset()..]
                };
                write!(out, "[{value}{tail}").map_err(|_| CardError::InvalidGreetings)?;
            }
            Self::Object(fields) | Self::Prune(fields) => {
                if source == "null" && !self.creates_value() {
                    out.push_str("null");
                    return Ok(());
                }
                let source = if source == "null" { "{}" } else { source };
                let mut seen = vec![false; fields.len()];
                out.push('{');
                let start = out.len();
                visit_members(source, |key, key_start, span| {
                    let change = fields.iter().position(|(name, _)| *name == key);
                    if let Some(index) = change {
                        // Reject ambiguity only on the path being edited.
                        if std::mem::replace(&mut seen[index], true) {
                            return Err(CardError::InvalidDocument);
                        }
                        if matches!(fields[index].1, Self::Delete) {
                            return Ok(());
                        }
                    }
                    let before = out.len();
                    if out.len() != start {
                        out.push(',');
                    }
                    if let Some(index) = change {
                        out.push_str(&source[key_start..span.start]);
                        let value_start = out.len();
                        let edit = &fields[index].1;
                        edit.write(&source[span], out)?;
                        // Always visit the child before pruning: duplicate
                        // escaped keys must fail even on the final removal.
                        if matches!(edit, Self::Prune(_)) && &out[value_start..] == "{}" {
                            out.truncate(before);
                        }
                    } else {
                        out.push_str(&source[key_start..span.end]);
                    }
                    Ok(())
                })?;
                for ((key, edit), present) in fields.iter().zip(seen) {
                    if present || !edit.creates_value() {
                        continue;
                    }
                    if out.len() != start {
                        out.push(',');
                    }
                    // Inserted names are static ASCII keys owned by these editors.
                    out.push('"');
                    out.push_str(key);
                    out.push_str("\":");
                    edit.write("null", out)?;
                }
                out.push('}');
            }
            Self::Outfits(selected) => {
                // Validation established an array of objects in this exact order.
                let mut rest = source
                    .strip_prefix('[')
                    .ok_or(CardError::InvalidDocument)?
                    .trim_start();
                let enabled = Self::field("defaultEnabled", Self::Set(Value::Bool(true)));
                let disabled = Self::field("defaultEnabled", Self::Set(Value::Bool(false)));
                out.push('[');
                let mut index = 0;
                while !rest.starts_with(']') {
                    let mut rows = serde_json::Deserializer::from_str(rest)
                        .into_iter::<serde::de::IgnoredAny>();
                    rows.next()
                        .and_then(Result::ok)
                        .ok_or(CardError::InvalidDocument)?;
                    let (row, tail) = rest.split_at(rows.byte_offset());
                    if index != 0 {
                        out.push(',');
                    }
                    let edit = if index == *selected {
                        &enabled
                    } else {
                        &disabled
                    };
                    edit.write(row, out)?;
                    index += 1;
                    rest = tail.trim_start();
                    if let Some(next) = rest.strip_prefix(',') {
                        rest = next.trim_start();
                    }
                }
                out.push(']');
            }
        }
        Ok(())
    }
}

fn member_span(object: &str, field: &str) -> Option<std::ops::Range<usize>> {
    let mut found = None;
    visit_members(object, |key, _, value| {
        if key == field && found.replace(value).is_some() {
            return Err(CardError::InvalidDocument);
        }
        Ok(())
    })
    .ok()?;
    found
}

fn rename_document(mut document: String, name: &str) -> Result<String, CardError> {
    // Match the parser's wrapped-before-flat choice, not just the presence of
    // an arbitrary vendor `data` object on a flat card.
    let data = if serde_json::from_str::<WrappedCard>(&document).is_ok() {
        member_span(&document, "data").ok_or(CardError::InvalidDocument)?
    } else {
        0..document.len()
    };
    let old = member_span(&document[data.clone()], "name").ok_or(CardError::InvalidDocument)?;
    let replacement = serde_json::to_string(name).map_err(|_| CardError::InvalidDocument)?;
    if document.len() - old.len() + replacement.len() > CARD_IMPORT_MAX_BYTES {
        return Err(CardError::TooLarge);
    }
    document.replace_range(data.start + old.start..data.start + old.end, &replacement);
    Ok(document)
}
