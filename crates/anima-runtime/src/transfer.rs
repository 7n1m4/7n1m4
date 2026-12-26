// SPDX-License-Identifier: MIT
//! Explicit, secret-free manual transfers within one local profile.
//!
//! File dialogs belong to the native host. These methods accept chosen document
//! paths or owned bytes, never discover files or invoke another Anima process.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anima_core::settings::{AudioDeviceSettings, HearingSettings, SettingsSection, SpeechSettings};
use anima_core::{sessions, vault};
use serde::Deserialize;

use crate::{AppEvent, RuntimeError, RuntimeHandle, Services};

/// Maximum serialized UTF-8 size of one session document, including escapes.
pub const JSONL_MAX_BYTES: usize = sessions::EXPORT_MAX_BYTES;
/// Maximum size of a portable vault document (inclusive).
pub const VAULT_MAX_BYTES: usize = 780_288;

/// A selectable, secret-free vault domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchiveDomain {
    /// Character cards from this profile's database and cards directory.
    Characters,
    /// Sessions and their messages.
    Chats,
    /// Summaries, journal entries, embeddings, and echo chips.
    Memory,
}

impl ArchiveDomain {
    /// Stable archive domain identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Characters => "characters",
            Self::Chats => "chats",
            Self::Memory => "memory",
        }
    }
}

/// Selection state for a manual vault export; settings are a sanitized companion.
///
/// No field or variant can enable provider credentials or private recovery data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveSelection {
    characters: bool,
    chats: bool,
    memory: bool,
}

impl Default for ArchiveSelection {
    fn default() -> Self {
        Self {
            characters: true,
            chats: true,
            memory: true,
        }
    }
}

impl ArchiveSelection {
    /// Validate stored/imported selection identifiers without silently dropping any.
    pub fn try_from_domains(domains: &[&str]) -> Result<Self, TransferError> {
        let mut selection = Self {
            characters: false,
            chats: false,
            memory: false,
        };
        for domain in domains {
            selection.set(
                match *domain {
                    "characters" => ArchiveDomain::Characters,
                    "chats" => ArchiveDomain::Chats,
                    "memory" => ArchiveDomain::Memory,
                    _ => return Err(TransferError::UnsupportedDomain),
                },
                true,
            );
        }
        selection.validate()?;
        Ok(selection)
    }

    /// Change one checkbox without changing the canonical export ordering.
    pub fn set(&mut self, domain: ArchiveDomain, selected: bool) {
        match domain {
            ArchiveDomain::Characters => self.characters = selected,
            ArchiveDomain::Chats => self.chats = selected,
            ArchiveDomain::Memory => self.memory = selected,
        }
    }

    /// Selected domains in character/chat/memory presentation order.
    pub fn domains(self) -> Vec<ArchiveDomain> {
        let mut domains = Vec::with_capacity(3);
        if self.characters {
            domains.push(ArchiveDomain::Characters);
        }
        if self.chats {
            domains.push(ArchiveDomain::Chats);
        }
        if self.memory {
            domains.push(ArchiveDomain::Memory);
        }
        domains
    }

    fn validate(self) -> Result<(), TransferError> {
        if self.characters || self.chats || self.memory {
            Ok(())
        } else {
            Err(TransferError::EmptySelection)
        }
    }

    fn core(self) -> vault::VaultSelection {
        vault::VaultSelection {
            characters: self.characters,
            chats: self.chats,
            memory: self.memory,
            providers: false,
        }
    }
}

/// Explicit user decision made after reading an inspection report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportDecision {
    /// Discard the inspected document without touching the profile.
    Cancel,
    /// Apply this exact inspected document to its selected profile.
    Confirm,
}

/// Counts for portable domains only, never stored provider configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultStatus {
    /// Secret-free domain totals, with totals recomputed from those domains.
    pub stats: vault::VaultStats,
    /// Individual message, summary and journal counts from the same database.
    pub rows: vault::VaultRowCounts,
}

/// Explicit confirmation and recovery choice for rewriting inline session media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrubDecision {
    /// Do not scan, write assets, create a backup, or alter any session.
    Cancel,
    /// Save a bounded, secret-free recovery archive before scrubbing.
    Backup,
    /// Scrub without a recovery archive, only on this explicit user choice.
    WithoutBackup,
}

/// An inspected archive, bound to its bytes and destination profile.
///
/// The fields are private and this value is consumed by `apply_vault`, so a view
/// cannot accidentally confirm different bytes or bypass inspection.
pub struct VaultImport {
    bytes: Vec<u8>,
    report: vault::InspectionReport,
    profile: PathBuf,
}

impl std::fmt::Debug for VaultImport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VaultImport")
            .field("bytes", &self.bytes.len())
            .field("sessions", &self.report.session_count)
            .field("messages", &self.report.message_count)
            .finish_non_exhaustive()
    }
}

impl VaultImport {
    /// Read-only archive metadata for the confirmation surface.
    pub fn report(&self) -> &vault::InspectionReport {
        &self.report
    }

    /// Exact selected document bytes; no base64 or lossy text conversion.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// User-safe transfer failures; no source payload, stored secret, or SQL is echoed.
#[derive(thiserror::Error)]
pub enum TransferError {
    /// The user deselected every vault domain.
    #[error("Select at least one vault domain.")]
    EmptySelection,
    /// A domain is not part of secret-free manual transfer.
    #[error("Unsupported vault archive domain. Select characters, chats or memory; providers are never transferred.")]
    UnsupportedDomain,
    /// An explicit session identifier is required, or the session does not exist.
    #[error("Choose an existing session to export.")]
    InvalidSession,
    /// An accepted reply could still write into the history being changed.
    #[error("A reply is still in progress. Wait for it to finish or stop it, then try again.")]
    SessionBusy,
    /// A chosen document has no content.
    #[error("The selected document is empty; nothing was imported.")]
    EmptyDocument,
    /// The serialized document exceeds its hard limit.
    #[error("The document exceeds the {limit} byte transfer limit.")]
    TooLarge {
        /// Inclusive maximum document size.
        limit: usize,
    },
    /// JSONL parsing, validation, or transactional import failed.
    #[error("The session document could not be imported; no session was changed.")]
    InvalidJsonl,
    /// A readable manifest identifies a different archive format.
    #[error("The selected file is not an airi-vault archive; no data was imported. Choose an airi-vault version 1 ZIP.")]
    ForeignArchive,
    /// The archive container or its contents failed validation or atomic apply.
    #[error("Invalid vault archive; no data was imported. Choose an airi-vault version 1 ZIP.")]
    InvalidArchive,
    /// A manifest or an actual archive entry carries provider credentials.
    #[error("The archive advertises or contains provider credentials and cannot be imported.")]
    ContainsCredentials,
    /// Confirmation belongs to another profile.
    #[error("Inspect the archive in this profile before confirming import.")]
    WrongProfile,
    /// The selected file could not be read safely.
    #[error("Could not read the selected document.")]
    Read,
    /// An atomic export did not complete.
    #[error("Could not save the export.")]
    Save,
    /// The requested saved card is unavailable or its identifier is invalid.
    #[error(transparent)]
    Card(#[from] crate::cards::CardError),
    /// Media extraction or its durable scrub log could not complete.
    #[error("Could not scrub session media.")]
    Scrub,
    /// A backup was completed, but extracting the media did not commit.
    #[error("Could not scrub session media. The pre-scrub backup was saved.")]
    ScrubAfterBackup {
        /// Recovery location for the local confirmation surface, not diagnostics.
        backup_path: PathBuf,
    },
    /// Runtime lifecycle or local storage failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

// The recovery location can contain a private user or profile name.
impl std::fmt::Debug for TransferError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, formatter)
    }
}

impl RuntimeHandle {
    /// Read profile-local portable-domain statistics, excluding credential counts.
    pub async fn vault_status(&self) -> Result<VaultStatus, TransferError> {
        self.read(|s| {
            let (mut stats, rows) =
                vault::stats_with_counts(&s.core.db, &[s.paths.data.join("cards")])
                    .map_err(|_| RuntimeError::Store)?;
            stats
                .domains
                .retain(|domain| matches!(domain.id.as_str(), "characters" | "chats" | "memory"));
            stats.total_count = stats.domains.iter().map(|domain| domain.count).sum();
            stats.total_bytes = stats.domains.iter().map(|domain| domain.bytes).sum();
            Ok(VaultStatus { stats, rows })
        })
        .await
    }

    /// Scrub inline media after an explicit backup/no-backup confirmation.
    /// Requested backups are secret-free and atomically persisted before any scan.
    pub async fn scrub_media(
        &self,
        decision: ScrubDecision,
    ) -> Result<Option<vault::ScrubReport>, TransferError> {
        self.write(move |s| {
            if decision == ScrubDecision::Cancel {
                return Ok(None);
            }
            if s.turns.has_any_active() {
                return Err(TransferError::SessionBusy);
            }
            check_scrub_assets(&s.paths.data)?;
            let report = if decision == ScrubDecision::Backup {
                let directory = scrub_directory(&s.paths.data, "scrub-backups")?;
                let bytes = collect(
                    s,
                    ArchiveSelection {
                        characters: false,
                        chats: true,
                        memory: true,
                    },
                )?;
                let path = directory.join(format!("pre-scrub-{}.zip", uuid::Uuid::new_v4()));
                crate::atomic_write(&path, &bytes).map_err(|_| TransferError::Scrub)?;
                vault::scrub_session_media_from_backup(&s.core.db, &s.paths.data, &path, &bytes)
                    .map_err(|_| TransferError::ScrubAfterBackup { backup_path: path })?
            } else {
                vault::scrub_session_media_after_backup(&s.core.db, &s.paths.data, None)
                    .map_err(|_| TransferError::Scrub)?
            };
            if report.images_found != 0 {
                s.turns.invalidate_scrubbed_history();
                s.publish(AppEvent::SessionsChanged);
            }
            Ok(Some(report))
        })
        .await
    }

    /// Export one explicit session as complete bounded JSONL bytes, never a prefix.
    pub async fn export_session(&self, session_id: &str) -> Result<Vec<u8>, TransferError> {
        let session_id = session_id.to_owned();
        self.read(move |s| export_session(s, &session_id)).await
    }

    /// Export a fresh session snapshot to a user-chosen path by atomic replacement.
    /// Returns the number of bytes actually saved, only after replacement succeeds.
    pub async fn save_session(
        &self,
        session_id: &str,
        destination: PathBuf,
    ) -> Result<usize, TransferError> {
        let session_id = session_id.to_owned();
        self.read(move |s| {
            let bytes = export_session(s, &session_id)?;
            save_document(s, &destination, &bytes)?;
            Ok(bytes.len())
        })
        .await
    }

    /// Export a saved card's authoritative JSON verbatim to a chosen document path.
    /// Uses the same protected-profile and atomic-save rules as session exports.
    pub async fn save_card(&self, id: &str, destination: PathBuf) -> Result<usize, TransferError> {
        self.prepare_card_export(id).await?.save(destination).await
    }

    /// Apply bounded JSONL through the existing atomic revision/conflict policy.
    pub async fn import_session(
        &self,
        bytes: Vec<u8>,
    ) -> Result<sessions::ImportOutcome, TransferError> {
        self.write(move |s| import_session(s, &bytes)).await
    }

    /// Read a chosen regular file with both metadata and actual-byte bounds.
    pub async fn import_session_file(
        &self,
        source: PathBuf,
    ) -> Result<sessions::ImportOutcome, TransferError> {
        self.write(move |s| import_session(s, &read_document(&source, JSONL_MAX_BYTES)?))
            .await
    }

    /// Collect only selected domains from this profile, with sanitized settings.
    pub async fn collect_vault(
        &self,
        selection: ArchiveSelection,
    ) -> Result<Vec<u8>, TransferError> {
        self.read(move |s| collect(s, selection)).await
    }

    /// Collect a fresh archive and atomically save it to a chosen document path.
    pub async fn save_vault(
        &self,
        selection: ArchiveSelection,
        destination: PathBuf,
    ) -> Result<usize, TransferError> {
        self.read(move |s| {
            let bytes = collect(s, selection)?;
            save_document(s, &destination, &bytes)?;
            Ok(bytes.len())
        })
        .await
    }

    /// Inspect bytes without profile writes and retain the exact document for confirmation.
    pub async fn inspect_vault(&self, bytes: Vec<u8>) -> Result<VaultImport, TransferError> {
        self.read(move |s| inspect(s, bytes)).await
    }

    /// Inspect a chosen regular ZIP file without using ambient pickers or paths.
    pub async fn inspect_vault_file(&self, source: PathBuf) -> Result<VaultImport, TransferError> {
        self.read(move |s| inspect(s, read_document(&source, VAULT_MAX_BYTES)?))
            .await
    }

    /// Consume an inspected document and the user's explicit confirm/cancel decision.
    ///
    /// A cancellation returns `None`. A confirmed apply returns the core's honest
    /// inserted/skipped/not-applied report, only after its transaction commits.
    pub async fn apply_vault(
        &self,
        inspection: VaultImport,
        decision: ImportDecision,
    ) -> Result<Option<vault::CommitReport>, TransferError> {
        self.write(move |s| {
            if inspection.profile != s.paths.data {
                return Err(TransferError::WrongProfile);
            }
            if decision == ImportDecision::Cancel {
                return Ok(None);
            }
            let mut voice_changed = false;
            let report =
                vault::commit_archive_with_settings(&s.core.db, &inspection.bytes, |key, json| {
                    crate::settings::validate_restored_section(key, json)?;
                    voice_changed |= matches!(
                        key,
                        SpeechSettings::KEY | HearingSettings::KEY | AudioDeviceSettings::KEY
                    );
                    Ok(())
                })
                .map_err(|_| TransferError::InvalidArchive)?;
            if voice_changed {
                s.voice.invalidate_routes();
            }
            if report.sessions_inserted != 0 || report.messages_inserted != 0 {
                s.publish(AppEvent::SessionsChanged);
            }
            if report.applied.iter().any(|domain| domain == "memory") {
                s.publish(AppEvent::MemoryChanged);
            }
            if report.applied.iter().any(|domain| domain == "characters") {
                s.publish(AppEvent::CardsChanged);
            }
            // Settings restore uses the core transaction directly. Invalidate
            // projections without broadcasting untrusted stored setting names.
            if report.applied.iter().any(|domain| domain == "settings") {
                s.publish(AppEvent::CoreResyncRequired);
            }
            Ok(Some(report))
        })
        .await
    }
}

fn scrub_directory(root: &Path, name: &str) -> Result<PathBuf, TransferError> {
    let path = root.join(name);
    if crate::profile::resolve_directory(&path).map_err(|_| TransferError::Scrub)? != path {
        return Err(TransferError::Scrub);
    }
    Ok(path)
}

// Core can reuse byte-identical content-addressed assets. Reject redirected
// files before examining them or saving a recovery archive.
fn check_scrub_assets(root: &Path) -> Result<(), TransferError> {
    let directory = scrub_directory(root, "scrubbed")?;
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(TransferError::Scrub),
    };
    for entry in entries {
        let path = entry.map_err(|_| TransferError::Scrub)?.path();
        crate::profile::checked_file(&path, true)
            .map_err(|_| TransferError::Scrub)?
            .ok_or(TransferError::Scrub)?;
    }
    Ok(())
}

fn bounded(bytes: &[u8], limit: usize) -> Result<(), TransferError> {
    if bytes.len() > limit {
        Err(TransferError::TooLarge { limit })
    } else if bytes.is_empty() {
        Err(TransferError::EmptyDocument)
    } else {
        Ok(())
    }
}

fn read_document(source: &Path, limit: usize) -> Result<Vec<u8>, TransferError> {
    // Reject special files before opening: reading a pipe or device is not a
    // bounded document operation and can block before any byte limit applies.
    if !std::fs::metadata(source)
        .map_err(|_| TransferError::Read)?
        .is_file()
    {
        return Err(TransferError::Read);
    }
    let file = File::open(source).map_err(|_| TransferError::Read)?;
    let metadata = file.metadata().map_err(|_| TransferError::Read)?;
    if !metadata.is_file() {
        return Err(TransferError::Read);
    }
    if metadata.len() > limit as u64 {
        return Err(TransferError::TooLarge { limit });
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| TransferError::Read)?;
    bounded(&bytes, limit)?;
    Ok(bytes)
}

/// Atomically save an export outside this profile's database, locks, recovery
/// images, drafts and other app-owned data.
pub(crate) fn save_document(
    s: &Services,
    destination: &Path,
    bytes: &[u8],
) -> Result<(), TransferError> {
    let parent = destination.parent().ok_or(TransferError::Save)?;
    let parent = parent.canonicalize().map_err(|_| TransferError::Save)?;
    if [&s.paths.data, &s.paths.support, &s.paths.cache]
        .iter()
        .any(|root| parent.starts_with(root))
    {
        return Err(TransferError::Save);
    }
    crate::atomic_write(destination, bytes).map_err(|_| TransferError::Save)
}

fn export_session(s: &Services, session_id: &str) -> Result<Vec<u8>, TransferError> {
    if session_id.trim().is_empty() {
        return Err(TransferError::InvalidSession);
    }
    match sessions::export_bounded(&s.core.db, session_id)
        .map_err(|_| TransferError::InvalidSession)?
    {
        sessions::ExportOutcome::Complete(jsonl) => Ok(jsonl.into_bytes()),
        sessions::ExportOutcome::TooLarge { .. } => Err(TransferError::TooLarge {
            limit: JSONL_MAX_BYTES,
        }),
    }
}

fn import_session(s: &Services, bytes: &[u8]) -> Result<sessions::ImportOutcome, TransferError> {
    bounded(bytes, JSONL_MAX_BYTES)?;
    let jsonl = std::str::from_utf8(bytes).map_err(|_| TransferError::InvalidJsonl)?;
    // Both callers hold the same write gate as turn admission. Inference can
    // finish concurrently, but no new turn can start before invalidation.
    let (session_id, outcome) = sessions::import_jsonl_checked(&s.core.db, jsonl, |id| {
        if s.turns.has_active(id) {
            return Err(TransferError::SessionBusy.into());
        }
        Ok(())
    })
    .map_err(|error| {
        error
            .downcast::<TransferError>()
            .unwrap_or(TransferError::InvalidJsonl)
    })?;
    if outcome.status == sessions::ImportStatus::Applied {
        s.turns.invalidate_history(&session_id);
        s.publish(AppEvent::SessionsChanged);
    }
    Ok(outcome)
}

fn collect(s: &Services, selection: ArchiveSelection) -> Result<Vec<u8>, TransferError> {
    selection.validate()?;
    let cards = selection.characters.then(|| s.paths.data.join("cards"));
    let bytes = vault::collect_archive(&s.core.db, cards.as_slice(), selection.core())
        .map_err(|_| RuntimeError::Store)?;
    bounded(&bytes, VAULT_MAX_BYTES)?;
    Ok(bytes)
}

#[derive(Deserialize)]
struct ArchiveManifest {
    format: String,
    version: u8,
    includes_secrets: bool,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    counts: ArchiveCounts,
}

#[derive(Default, Deserialize)]
struct ArchiveCounts {
    #[serde(default)]
    providers: u64,
}

fn validate_archive_members(bytes: &[u8]) -> Result<(), TransferError> {
    // Inspect real member names as well as the manifest. Core deliberately
    // permits provider archives for other consumers; this local transfer never
    // does, even when an untrusted manifest claims includes_secrets=false.
    let mut zip =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| TransferError::InvalidArchive)?;
    let mut names = HashSet::with_capacity(zip.len());
    for index in 0..zip.len() {
        // Do not decompress anything before core's stored-ZIP validation.
        let entry = zip
            .by_index_raw(index)
            .map_err(|_| TransferError::InvalidArchive)?;
        if entry.encrypted() || entry.compression() != zip::CompressionMethod::Stored {
            return Err(TransferError::InvalidArchive);
        }
        let name = entry.name().map_err(|_| TransferError::InvalidArchive)?;
        if name.starts_with("providers/") {
            return Err(TransferError::ContainsCredentials);
        }
        if !allowed_member(name.as_ref()) || !names.insert(name.into_owned()) {
            return Err(TransferError::InvalidArchive);
        }
    }
    // Parse the original fields: the core display report narrows the numeric
    // version and treats a missing or non-boolean credential flag as false.
    let manifest: ArchiveManifest = serde_json::from_reader(
        zip.by_name("manifest.json")
            .map_err(|_| TransferError::InvalidArchive)?,
    )
    .map_err(|_| TransferError::InvalidArchive)?;
    if manifest.includes_secrets || manifest.counts.providers > 0 {
        return Err(TransferError::ContainsCredentials);
    }
    if manifest.format.trim().is_empty() {
        return Err(TransferError::InvalidArchive);
    }
    if manifest.format != "airi-vault" {
        return Err(TransferError::ForeignArchive);
    }
    if manifest.version != 1 {
        return Err(TransferError::InvalidArchive);
    }
    for domain in manifest.domains {
        match domain.as_str() {
            "characters" | "chats" | "memory" | "settings" => {}
            "providers" => return Err(TransferError::ContainsCredentials),
            _ => return Err(TransferError::UnsupportedDomain),
        }
    }
    Ok(())
}

fn inspect(s: &Services, bytes: Vec<u8>) -> Result<VaultImport, TransferError> {
    bounded(&bytes, VAULT_MAX_BYTES)?;
    // Classify the typed manifest, never core's diagnostic containing the raw format.
    validate_archive_members(&bytes)?;
    let report = vault::inspect_archive(&bytes).map_err(|_| TransferError::InvalidArchive)?;
    if report.includes_secrets {
        return Err(TransferError::ContainsCredentials);
    }
    Ok(VaultImport {
        bytes,
        report,
        profile: s.paths.data.clone(),
    })
}

fn allowed_member(name: &str) -> bool {
    if matches!(
        name,
        "manifest.json"
            | "chats/sessions.json"
            | "chats/messages.json"
            | "memory/summaries.json"
            | "memory/journal_entries.json"
            | "memory/memory_embeddings.json"
            | "memory/echo_chips.json"
            | "characters/manifest.json"
            | "characters/sqlite_cards.json"
            | "settings/settings.json"
    ) {
        return true;
    }
    let Some(file) = name.strip_prefix("characters/cards/") else {
        return false;
    };
    !file.is_empty()
        && !file.contains(['/', '\\', ':'])
        && file != "."
        && file != ".."
        && Path::new(file)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("png")
            })
}
