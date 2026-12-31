// SPDX-License-Identifier: MIT
//! Manual, secret-free transfers through user-selected native documents.

use std::io::{Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anima_core::{sessions, vault};
use anima_runtime::{
    RuntimeHandle,
    transfer::{
        ArchiveDomain, ArchiveSelection, ImportDecision, JSONL_MAX_BYTES, ScrubDecision,
        TransferError, VAULT_MAX_BYTES, VaultImport, VaultStatus,
    },
};
use rune::{El, FileDialogOptions, FileHandle, ScrollSpec, Tx, col, row, text};

use crate::{State, theme};

pub(crate) const SESSION_IMPORT_CANCELLED: &str = "Session import cancelled. No file was selected.";

/// Native document formats supported by this page.
#[derive(Clone, Copy)]
pub enum DocumentKind {
    Session,
    Vault,
}

impl DocumentKind {
    fn limit(self) -> usize {
        match self {
            Self::Session => JSONL_MAX_BYTES,
            Self::Vault => VAULT_MAX_BYTES,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Session => "jsonl",
            Self::Vault => "zip",
        }
    }
}

/// A read can be cancelled without leaving any selected bytes eligible for import.
#[derive(Clone, Default)]
pub struct ImportOperation(Arc<AtomicBool>);

impl ImportOperation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    fn check(&self) -> Result<(), DocumentError> {
        if self.cancelled() {
            Err(DocumentError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Only safe, bounded feedback crosses back from a native document provider.
#[derive(Debug, thiserror::Error)]
pub enum DocumentError {
    #[error("Choose a JSONL session document or a ZIP vault archive of the selected type.")]
    Unsupported,
    #[error("The selected document is empty; nothing was imported.")]
    Empty,
    #[error("The document exceeds the {limit} byte import limit; nothing was imported.")]
    TooLarge { limit: usize },
    #[error("The document changed or was only partly read. Choose it again; nothing was imported.")]
    Partial,
    #[error("The session document is not valid UTF-8; nothing was imported.")]
    InvalidText,
    #[error("Could not read the selected document. Try choosing it again.")]
    Read,
    #[error("The save picker could not open. Nothing was exported.")]
    SavePicker,
    #[error("Could not read the selected session. Nothing was saved. Refresh and try again.")]
    SessionUnavailable,
    #[error("Could not save the export. The document may be incomplete; try another destination.")]
    Save,
    #[error("Cancelled; nothing was changed.")]
    Cancelled,
    #[error(transparent)]
    Transfer(#[from] TransferError),
}

/// Read a native handle off the UI thread, never an assumed filesystem path.
/// The extra byte detects a growing document without reading the unbounded tail.
pub async fn read_document(
    document: FileHandle,
    kind: DocumentKind,
    operation: &ImportOperation,
) -> Result<Vec<u8>, DocumentError> {
    let operation = operation.clone();
    tokio::task::spawn_blocking(move || {
        operation.check()?;
        if !document
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(kind.extension()))
        {
            return Err(DocumentError::Unsupported);
        }
        let limit = kind.limit();
        let advertised = document.size();
        if advertised.is_some_and(|size| size > limit as u64) {
            return Err(DocumentError::TooLarge { limit });
        }
        if advertised == Some(0) {
            return Err(DocumentError::Empty);
        }
        operation.check()?;
        let mut reader = document.reader().map_err(|_| DocumentError::Read)?;
        let mut bytes = Vec::with_capacity(advertised.unwrap_or(8192).min(limit as u64) as usize);
        let mut chunk = [0u8; 16 * 1024];
        loop {
            operation.check()?;
            let remaining = (limit + 1 - bytes.len()).min(chunk.len());
            let count = match reader.read(&mut chunk[..remaining]) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(DocumentError::Read),
            };
            operation.check()?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if bytes.len() > limit {
                return Err(DocumentError::TooLarge { limit });
            }
        }
        if bytes.is_empty() {
            return Err(DocumentError::Empty);
        }
        if advertised.is_some_and(|size| size != bytes.len() as u64) {
            return Err(DocumentError::Partial);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| DocumentError::Read)?
}

/// The selected bytes are owned here until a distinct confirmation consumes them.
/// Vault bytes remain inside the runtime's opaque, profile-bound inspection token.
pub struct PendingImport(ImportPayload);

enum ImportPayload {
    Session(Vec<u8>),
    Vault(VaultImport),
}

impl PendingImport {
    pub(crate) fn review(&self) -> String {
        match &self.0 {
            ImportPayload::Session(bytes) => format!(
                "Session document · {}.\nImport only if you trust this document. A newer revision replaces that session and its entire message history; an equal or older revision keeps your current conversation.",
                format_bytes(bytes.len() as u64),
            ),
            ImportPayload::Vault(inspection) => {
                let report = inspection.report();
                let created = report
                    .created_at
                    .map(|time| format!(" · created {time} ms since Unix epoch"))
                    .unwrap_or_default();
                let mut summary = format!(
                    "Vault archive · version {}{}\n{} sessions · {} messages\nCompanions listed: {}\nExisting items are kept. Character records can be restored, but standalone character files stay in the archive.",
                    report.version,
                    created,
                    report.session_count,
                    report.message_count,
                    report.companion_names.len(),
                );
                for domain in &report.domains {
                    if let Some(label) = domain
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(domain_label)
                        && let (Some(entries), Some(bytes)) = (
                            domain.get("entries").and_then(serde_json::Value::as_u64),
                            domain.get("bytes").and_then(serde_json::Value::as_u64),
                        )
                    {
                        summary
                            .push_str(&format!("\n{label}: {entries} · {}", format_bytes(bytes)));
                    }
                }
                summary
            }
        }
    }
}

/// Prepare without profile writes; cancellation after inspection discards the token.
pub async fn prepare_import(
    runtime: &RuntimeHandle,
    document: FileHandle,
    kind: DocumentKind,
    operation: &ImportOperation,
) -> Result<PendingImport, DocumentError> {
    let bytes = read_document(document, kind, operation).await?;
    operation.check()?;
    let pending = match kind {
        DocumentKind::Session => {
            let text = std::str::from_utf8(&bytes).map_err(|_| DocumentError::InvalidText)?;
            if text.trim().is_empty() {
                return Err(DocumentError::Empty);
            }
            PendingImport(ImportPayload::Session(bytes))
        }
        DocumentKind::Vault => {
            PendingImport(ImportPayload::Vault(runtime.inspect_vault(bytes).await?))
        }
    };
    operation.check()?;
    Ok(pending)
}

pub enum ImportReport {
    Session(sessions::ImportOutcome),
    Vault(vault::CommitReport),
}

/// Called only with the token removed by the confirmation action.
pub async fn apply_import(
    runtime: &RuntimeHandle,
    pending: PendingImport,
) -> Result<ImportReport, DocumentError> {
    match pending.0 {
        ImportPayload::Session(bytes) => {
            Ok(ImportReport::Session(runtime.import_session(bytes).await?))
        }
        ImportPayload::Vault(inspection) => runtime
            .apply_vault(inspection, ImportDecision::Confirm)
            .await?
            .map(ImportReport::Vault)
            .ok_or(DocumentError::Cancelled),
    }
}

#[derive(Clone)]
pub enum ExportSource {
    Session(String),
    Vault(ArchiveSelection),
}

impl ExportSource {
    fn validate(&self) -> Result<(), DocumentError> {
        match self {
            Self::Session(id) if id.trim().is_empty() => Err(TransferError::InvalidSession.into()),
            Self::Vault(selection) if selection.domains().is_empty() => {
                Err(TransferError::EmptySelection.into())
            }
            _ => Ok(()),
        }
    }
}

/// Collect afresh after the picker answer, then write the complete bounded bytes.
/// Desktop paths use the runtime's atomic, profile-protected save; pathless native
/// documents retain their access grant for the entire worker write.
pub async fn save_export(
    runtime: &RuntimeHandle,
    destination: FileHandle,
    source: ExportSource,
) -> Result<usize, DocumentError> {
    source.validate()?;
    if let Some(path) = destination.path() {
        return Ok(match source {
            ExportSource::Session(id) => runtime.save_session(&id, path.to_owned()).await?,
            ExportSource::Vault(selection) => {
                runtime.save_vault(selection, path.to_owned()).await?
            }
        });
    }
    let bytes = match source {
        ExportSource::Session(id) => runtime.export_session(&id).await?,
        ExportSource::Vault(selection) => runtime.collect_vault(selection).await?,
    };
    tokio::task::spawn_blocking(move || {
        let mut writer = destination.writer().map_err(|_| DocumentError::Save)?;
        writer.write_all(&bytes).map_err(|_| DocumentError::Save)?;
        writer.flush().map_err(|_| DocumentError::Save)?;
        Ok(bytes.len())
    })
    .await
    .map_err(|_| DocumentError::Save)?
}

pub(crate) fn session_export_filename(id: &str) -> String {
    let mut name = String::from("anima-session-");
    let mut replacing = false;
    for c in id.chars().take(80) {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            replacing = false;
        } else if !replacing {
            name.push('-');
            replacing = true;
        }
    }
    name.push_str(".jsonl");
    name
}

fn session_label(prefix: &str, id: &str) -> String {
    let mut message = String::from(prefix);
    let end = id.floor_char_boundary(160);
    append_document_location(&mut message, &id[..end]);
    if end < id.len() {
        message.push('…');
    }
    message
}

pub(crate) fn session_export_cancelled(id: &str) -> String {
    let mut message = session_label("Export cancelled: session ", id);
    message.push_str(" was not saved.");
    message
}

pub(crate) async fn save_session_export(
    runtime: &RuntimeHandle,
    destination: FileHandle,
    id: String,
) -> Result<String, DocumentError> {
    let mut receipt = session_label("Exported session ", &id);
    // A provider's display label can be a private URI, not a filename.
    let name = destination.name();
    if !name.trim().is_empty() && name.len() <= 160 && !name.contains(['/', '\\', ':', '?', '#']) {
        receipt.push_str(" to ");
        append_document_location(&mut receipt, name);
    }
    receipt.push('.');
    match save_export(runtime, destination, ExportSource::Session(id)).await {
        Ok(_) => Ok(receipt),
        Err(DocumentError::Transfer(TransferError::InvalidSession)) => {
            Err(DocumentError::SessionUnavailable)
        }
        Err(error) => Err(error),
    }
}

/// UI-only transient transfer state. Domain data remains in the runtime.
#[derive(Default)]
pub struct Data {
    selection: ArchiveSelection,
    operation: Option<ImportOperation>,
    import_generation: u64,
    choosing_export: Option<ExportSource>,
    pending: Option<PendingImport>,
    busy: bool,
    committing: bool,
    scrub_review: bool,
    feedback: Option<String>,
    error: Option<String>,
    overview: Option<VaultStatus>,
    overview_error: bool,
    overview_loading: bool,
    overview_generation: u64,
}

impl Data {
    #[cfg(feature = "ui-test")]
    pub(crate) fn capture_ready(&self) -> bool {
        !self.busy
            && self.pending.is_none()
            && !self.scrub_review
            && self.error.is_none()
            && !self.overview_loading
            && self.overview.is_some()
    }

    /// A pathless export can still be flushing after the runtime read has ended.
    pub(crate) fn committing(&self) -> bool {
        self.committing
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn feedback(&self) -> Option<&str> {
        self.feedback.as_deref()
    }
    pub fn review(&self) -> Option<String> {
        self.pending.as_ref().map(PendingImport::review)
    }
    pub fn selection(&self) -> ArchiveSelection {
        self.selection
    }
    pub fn set_selected(&mut self, domain: ArchiveDomain, included: bool) {
        if !self.busy && self.pending.is_none() && !self.scrub_review {
            self.selection.set(domain, included);
            self.error = None;
            self.feedback = None;
        }
    }

    pub fn begin_import(&mut self) -> Option<ImportOperation> {
        if self.busy || self.pending.is_some() || self.scrub_review {
            return None;
        }
        self.error = None;
        self.feedback = None;
        self.busy = true;
        self.import_generation = self.import_generation.wrapping_add(1);
        let operation = ImportOperation::default();
        self.operation = Some(operation.clone());
        Some(operation)
    }

    fn accepts(&self, operation: &ImportOperation) -> bool {
        !operation.cancelled()
            && self
                .operation
                .as_ref()
                .is_some_and(|current| current.same(operation))
    }

    pub fn finish_import(
        &mut self,
        operation: &ImportOperation,
        result: Result<PendingImport, DocumentError>,
    ) -> bool {
        if !self.accepts(operation) || self.committing {
            return false;
        }
        self.busy = false;
        match result {
            Ok(pending) => self.pending = Some(pending),
            Err(error) => {
                self.operation = None;
                self.error = Some(error.to_string());
            }
        }
        true
    }

    pub fn confirm_import(&mut self) -> Option<(ImportOperation, PendingImport)> {
        if self.busy {
            return None;
        }
        let operation = self.operation.as_ref()?.clone();
        if operation.cancelled() {
            return None;
        }
        let pending = self.pending.take()?;
        self.busy = true;
        self.committing = true;
        Some((operation, pending))
    }

    pub fn finish_apply(
        &mut self,
        operation: &ImportOperation,
        result: Result<ImportReport, DocumentError>,
    ) -> bool {
        if !self.accepts(operation) || !self.committing {
            return false;
        }
        self.finish_work(result.map(ImportReport::receipt));
        true
    }

    fn finish_work(&mut self, result: Result<String, DocumentError>) {
        self.busy = false;
        self.committing = false;
        self.operation = None;
        self.choosing_export = None;
        match result {
            Ok(message) => {
                self.feedback = Some(message);
                self.error = None;
            }
            Err(error) => {
                self.feedback = None;
                let mut message = error.to_string();
                if let DocumentError::Transfer(TransferError::ScrubAfterBackup { backup_path }) =
                    error
                {
                    append_backup_location(&mut message, &backup_path.to_string_lossy());
                }
                self.error = Some(message);
            }
        }
    }

    /// Cancels selection, reading or review, not a write the user already confirmed.
    pub fn cancel(&mut self) {
        if self.committing {
            return;
        }
        let active = self.busy || self.pending.is_some() || self.scrub_review;
        if let Some(operation) = self.operation.take() {
            operation.cancel();
        }
        self.pending = None;
        self.busy = false;
        self.scrub_review = false;
        if active {
            self.error = None;
            self.feedback = Some(match self.choosing_export.take() {
                Some(ExportSource::Session(id)) => session_export_cancelled(&id),
                Some(ExportSource::Vault(_)) => {
                    "Archive export cancelled. No backup was saved.".into()
                }
                None => DocumentError::Cancelled.to_string(),
            });
        }
    }
}

impl ImportReport {
    pub(crate) fn applied(&self) -> bool {
        match self {
            Self::Session(report) => report.status == sessions::ImportStatus::Applied,
            Self::Vault(_) => true,
        }
    }

    pub(crate) fn receipt(self) -> String {
        match self {
            Self::Session(report) => match report.status {
                sessions::ImportStatus::Applied => {
                    format!("Imported session (revision {}).", report.revision)
                }
                _ => format!(
                    "Session was not applied ({}, revision {}).",
                    report.status.as_str(),
                    report.revision
                ),
            },
            Self::Vault(report) => {
                let mut message = format!(
                    "Imported archive: {} sessions inserted, {} kept; {} messages inserted, {} kept; {} summaries and {} journal entries inserted.",
                    report.sessions_inserted,
                    report.sessions_skipped,
                    report.messages_inserted,
                    report.messages_skipped,
                    report.summaries_inserted,
                    report.journal_entries_inserted,
                );
                let cards_processed = report.applied.iter().any(|id| id == "characters");
                if cards_processed {
                    message.push_str(" Character records processed.");
                }
                let not_applied: Vec<_> = report
                    .not_applied
                    .iter()
                    .filter_map(|id| {
                        if cards_processed && id == "characters" {
                            Some("Character files")
                        } else {
                            domain_label(id)
                        }
                    })
                    .collect();
                if !not_applied.is_empty() {
                    message.push_str(&format!(" Not applied: {}.", not_applied.join(", ")));
                }
                message
            }
        }
    }
}

fn domain_label(id: &str) -> Option<&'static str> {
    match id {
        "characters" => Some("Characters"),
        "chats" => Some("Chat sessions"),
        "memory" => Some("Memory"),
        "memory/summaries.json" => Some("Summaries"),
        "memory/journal_entries.json" => Some("Journal entries"),
        "memory/memory_embeddings.json" => Some("Memory embeddings"),
        "memory/echo_chips.json" => Some("Echo chips"),
        "settings" => Some("Settings"),
        _ => None,
    }
}

fn format_bytes(bytes: u64) -> String {
    let mut scaled = bytes as f64;
    let mut unit = 0;
    let units = ["B", "KB", "MB", "GB", "TB"];
    while scaled >= 1024.0 && unit + 1 < units.len() {
        scaled /= 1024.0;
        unit += 1;
    }
    let value = format!("{scaled:.1}");
    format!(
        "{} {}",
        value.strip_suffix(".0").unwrap_or(&value),
        units[unit]
    )
}

pub(crate) fn refresh(s: &mut State) {
    if !s.ready() {
        return;
    }
    s.data.overview_generation = s.data.overview_generation.wrapping_add(1);
    let generation = s.data.overview_generation;
    s.data.overview_loading = true;
    s.task(
        |runtime| async move { runtime.vault_status().await },
        move |s, result| {
            if s.data.overview_generation != generation {
                return;
            }
            s.data.overview_loading = false;
            match result {
                Ok(status) => {
                    s.data.overview = Some(status);
                    s.data.overview_error = false;
                }
                Err(_) => {
                    s.data.overview = None;
                    s.data.overview_error = true;
                }
            }
        },
    );
}

fn pick_import(s: &mut State, tx: &mut Tx, kind: DocumentKind) {
    if !s.ready() {
        return;
    }
    let Some(operation) = s.data.begin_import() else {
        return;
    };
    let (title, filter) = match kind {
        DocumentKind::Session => ("Import session", "JSONL session"),
        DocumentKind::Vault => ("Import vault archive", "Vault ZIP archive"),
    };
    let options = FileDialogOptions {
        title: title.into(),
        add_to_recent: false,
        ..Default::default()
    }
    .filter(filter, &[kind.extension()]);
    tx.pick_file(options, move |s: &mut State, answer, _| {
        if !s.data.accepts(&operation) {
            return;
        }
        match answer {
            Ok(None) => {
                let message = match kind {
                    DocumentKind::Session => SESSION_IMPORT_CANCELLED,
                    DocumentKind::Vault => "Archive import cancelled. No file was selected.",
                };
                s.data.finish_work(Ok(message.into()));
            }
            Err(_) => {
                s.data.finish_import(&operation, Err(DocumentError::Read));
            }
            Ok(Some(document)) => {
                let read_operation = operation.clone();
                s.task(
                    move |runtime| async move {
                        prepare_import(&runtime, document, kind, &read_operation).await
                    },
                    move |s, result| {
                        s.data.finish_import(&operation, result);
                    },
                );
            }
        }
    });
}

fn export(s: &mut State, tx: &mut Tx, source: ExportSource) {
    if !s.interactive() {
        return;
    }
    let Some(operation) = s.data.begin_import() else {
        return;
    };
    if let Err(error) = source.validate() {
        s.data.finish_work(Err(error));
        return;
    }
    let (extension, file_name) = match &source {
        ExportSource::Session(id) => ("jsonl", session_export_filename(id)),
        ExportSource::Vault(_) => ("zip", "airi-vault-archive.zip".into()),
    };
    s.data.choosing_export = Some(source);
    let options = FileDialogOptions {
        title: "Save export".into(),
        file_name: Some(file_name),
        add_to_recent: false,
        ..Default::default()
    }
    .filter("Export document", &[extension]);
    tx.pick_save_file(options, move |s: &mut State, answer, _| {
        if !s.interactive() || !s.data.accepts(&operation) {
            return;
        }
        match answer {
            Ok(None) => s.data.cancel(),
            Err(_) => s.data.finish_work(Err(DocumentError::SavePicker)),
            Ok(Some(destination)) => {
                let Some(source) = s.data.choosing_export.take() else {
                    return;
                };
                s.data.committing = true;
                s.task(
                    move |runtime| async move {
                        match source {
                            ExportSource::Session(id) => {
                                save_session_export(&runtime, destination, id).await
                            }
                            ExportSource::Vault(_) => {
                                let bytes = save_export(&runtime, destination, source).await?;
                                Ok(format!(
                                    "Exported {}. The document was saved.",
                                    format_bytes(bytes as u64)
                                ))
                            }
                        }
                    },
                    move |s, result| {
                        if s.data.accepts(&operation) {
                            s.data.finish_work(result);
                        }
                    },
                );
            }
        }
    });
}

fn confirm(s: &mut State, expected: &ImportOperation) {
    if !s.ready() || !s.data.accepts(expected) {
        return;
    }
    let Some((operation, pending)) = s.data.confirm_import() else {
        return;
    };
    s.task(
        move |runtime| async move { apply_import(&runtime, pending).await },
        move |s, result| {
            let applied = result.as_ref().is_ok_and(ImportReport::applied);
            if s.data.finish_apply(&operation, result) && applied {
                s.refresh();
                refresh(s);
            }
        },
    );
}

fn append_backup_location(message: &mut String, path: &str) {
    message.push_str(" Backup: ");
    append_document_location(message, path);
}

/// Append a path to a local receipt without letting line breaks or directional
/// controls in the directory or document name disguise the filename.
pub(crate) fn append_document_location(message: &mut String, path: &str) {
    for c in path.chars() {
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            message.extend(c.escape_default());
        } else {
            message.push(c);
        }
    }
}

fn scrub(s: &mut State, decision: ScrubDecision) {
    if !s.ready() || !s.data.scrub_review {
        return;
    }
    s.data.scrub_review = false;
    let Some(operation) = s.data.begin_import() else {
        return;
    };
    s.data.committing = true;
    s.task(
        move |runtime| async move { runtime.scrub_media(decision).await },
        move |s, result| {
            if !s.data.accepts(&operation) {
                return;
            }
            let success = result.is_ok();
            s.data.finish_work(
                result
                    .map_err(DocumentError::from)
                    .map(|report| match report {
                        None => "Cancelled; nothing was changed.".into(),
                        Some(report) => {
                            let mut message = format!(
                                "Scrubbed {} sessions: {} images extracted, {} written.",
                                report.sessions_scanned,
                                report.images_found,
                                format_bytes(report.bytes_extracted)
                            );
                            if let Some(path) = report.backup_path {
                                append_backup_location(&mut message, &path);
                            }
                            message
                        }
                    }),
            );
            if success {
                refresh(s);
            }
        },
    );
}

pub(crate) fn view(s: &State, cx: &mut rune::Cx<State>) -> El {
    let t = &s.theme;
    let mut header = row().w_full().h(44.0).center_y().gap(16.0);
    if !s.data.committing {
        header = header.child(theme::button(t, "data-back", "Back", |s| {
            s.data.cancel();
            s.back();
        }));
    }
    header = header.child(theme::title(t, "Data Management"));
    let mut body = col().w_full().max_w(720.0).gap(16.0);
    if !s.ready() {
        body = body.child(theme::hint(
            t,
            "Open your local profile before transferring data.",
        ));
    } else if s.data.busy {
        body = body.child(
            theme::hint(
                t,
                if s.data.committing {
                    "Finishing your confirmed transfer…"
                } else {
                    "Choosing or reading a document…"
                },
            )
            .key("data-busy")
            .role("status"),
        );
        if !s.data.committing {
            body = body.child(theme::button(t, "data-cancel-read", "Cancel", |s| {
                s.data.cancel()
            }));
        }
    } else if let (Some(review), Some(operation)) = (s.data.review(), s.data.operation.as_ref()) {
        let operation = operation.clone();
        // A held press belongs to this review lifetime, even if another document
        // later presents identical text and controls at the same position.
        let actions = col()
            .key(format!("data-import-actions-{}", s.data.import_generation))
            .w_full()
            .gap(16.0)
            .child(theme::primary(
                t,
                "data-confirm-import",
                "Import this document",
                move |s| confirm(s, &operation),
            ))
            .child(theme::button(t, "data-cancel-import", "Cancel", |s| {
                s.data.cancel()
            }));
        body = body.child(col().key("data-import-review").role("region").label("Review import").w_full().gap(16.0)
            .child(theme::title(t, "Review before importing"))
            .child(theme::hint(t, &review))
            .child(theme::hint(t, "Nothing has been imported yet. This applies only the document you just reviewed."))
            .child(actions));
    } else if s.data.scrub_review {
        body = body.child(col().key("data-scrub-review").w_full().gap(16.0)
            .child(theme::title(t, "Extract images from chat history?"))
            .child(theme::hint(t, "Inline images will be replaced with links to files in this profile. Chat cannot display these links. Later exports will contain the links, not the image files."))
            .child(theme::hint(t, "Back up first to keep a copy of the original images and history. Importing that backup does not overwrite existing messages."))
            .child(theme::primary(t, "data-scrub-backup", "Back up and scrub", |s| scrub(s, ScrubDecision::Backup)))
            .child(theme::button(t, "data-scrub-no-backup", "Scrub without backup", |s| scrub(s, ScrubDecision::WithoutBackup)))
            .child(theme::button(t, "data-cancel-scrub", "Cancel", |s| s.data.cancel())));
    } else {
        body = body.child(theme::hint(t, "Keep a local copy, or bring your conversations and memories into this profile. Exports never include provider credentials. Nothing is uploaded."));
        if s.data.overview_loading {
            body = body.child(theme::hint(t, "Reading local storage totals…").role("status"));
        } else if s.data.overview_error {
            body = body.child(theme::hint(t, "Vault unavailable. Could not read storage totals. Your session list and document actions are still available.").role("alert"));
        } else if let Some(status) = &s.data.overview
            && let Some(chats) = status
                .stats
                .domains
                .iter()
                .find(|domain| domain.id == "chats")
        {
            let totals = format!(
                "Vault available · Chat sessions: {} · Messages: {} · Summaries: {} · Journal entries: {}",
                chats.count,
                status.rows.messages,
                status.rows.summaries,
                status.rows.journal_entries,
            );
            body = body.child(
                theme::hint(t, &totals)
                    .key("data-vault-status")
                    .role("status"),
            );
        }
        body = body.child(theme::button(
            t,
            "data-refresh",
            "Refresh storage totals",
            |s| {
                s.refresh();
                refresh(s);
            },
        ));
        body = body
            .child(theme::title(t, "Chat sessions"))
            .child(theme::tx_button(t, "data-import-session", "Choose session to import", |s, tx| pick_import(s, tx, DocumentKind::Session)))
            .child(theme::hint(t, &format!("JSONL session documents up to {}. Choose a conversation below to export its latest snapshot.", format_bytes(JSONL_MAX_BYTES as u64))));
        if s.sessions.is_empty() {
            body = body.child(theme::hint(t, "No sessions to export."));
        }
        for session in &s.sessions {
            let id = session.id.clone();
            let label = session_label("Session ID: ", &id);
            body = body.child(
                col()
                    .key(format!("data-session-{id}"))
                    .w_full()
                    .gap(8.0)
                    .child(
                        text(if session.title.is_empty() {
                            "Untitled conversation"
                        } else {
                            &session.title
                        })
                        .color(t.text)
                        .wrap_anywhere(),
                    )
                    .child(theme::hint(t, &label).wrap_anywhere())
                    .child(theme::tx_button(
                        t,
                        &format!("data-export-session-{id}"),
                        "Export session",
                        move |s, tx| export(s, tx, ExportSource::Session(id.clone())),
                    )),
            );
        }
        body = body.child(theme::title(t, "Vault archive"));
        body = body.child(theme::hint(t, "Choose what to include. Sanitized settings accompany the archive. Provider accounts and remote sync are never transferred."));
        let selected = s.data.selection.domains();
        for (domain, label) in [
            (ArchiveDomain::Characters, "Characters"),
            (ArchiveDomain::Chats, "Chat sessions"),
            (ArchiveDomain::Memory, "Memory"),
        ] {
            let id = domain.as_str();
            let included = selected.contains(&domain);
            let mut control = theme::button(t, &format!("data-domain-{id}"), label, move |s| {
                let included = s.data.selection.domains().contains(&domain);
                s.data.set_selected(domain, !included);
            })
            .role("checkbox")
            .checked(included);
            control =
                control.child(text(if included { "Included" } else { "Excluded" }).color(t.muted));
            if let Some(stats) = s
                .data
                .overview
                .as_ref()
                .and_then(|status| status.stats.domains.iter().find(|stats| stats.id == id))
            {
                control = control.child(
                    text(format_bytes(stats.bytes))
                        .color(t.muted)
                        .key(format!("data-bytes-{id}")),
                );
            }
            body = body.child(control);
        }
        body = body
            .child(theme::tx_button(
                t,
                "data-export-vault",
                "Export archive",
                |s, tx| {
                    let selection = s.data.selection;
                    export(s, tx, ExportSource::Vault(selection));
                },
            ))
            .child(theme::tx_button(
                t,
                "data-import-vault",
                "Choose archive to import",
                |s, tx| pick_import(s, tx, DocumentKind::Vault),
            ))
            .child(theme::hint(
                t,
                &format!(
                    "ZIP archives up to {}. Every import is inspected before you confirm.",
                    format_bytes(VAULT_MAX_BYTES as u64)
                ),
            ));
        body = body
            .child(theme::title(t, "Chat media"))
            .child(theme::button(
                t,
                "data-scrub-history",
                "Extract inline images…",
                |s| {
                    s.data.feedback = None;
                    s.data.error = None;
                    s.data.scrub_review = true;
                },
            ));
    }
    let mut page = col()
        .key("data-page")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header);
    let receipt = if let Some(message) = s.data.error() {
        Some(
            text(message)
                .key("data-error")
                .role("alert")
                .color(t.danger),
        )
    } else {
        s.data.feedback().map(|message| {
            text(message)
                .key("data-status")
                .role("status")
                .color(t.text)
        })
    };
    if let Some(receipt) = receipt {
        page = page.child(
            col()
                .key("data-receipt")
                .w_full()
                .max_h(cx.window_size().1 / 3.0)
                .scroll(ScrollSpec::default())
                .child(receipt.w_full().min_w(0.0).wrap_anywhere()),
        );
    }
    page.child(
        col()
            .key("data-content")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
    .on_escape(|s: &mut State, _| {
        if s.data.committing {
            return;
        }
        if s.data.busy || s.data.pending.is_some() || s.data.scrub_review {
            s.data.cancel();
        } else {
            s.back();
        }
    })
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_runtime::{AppEvent, ProfilePaths, Runtime};
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn document(id: &str, title: &str, revision: i64, content: &str) -> Vec<u8> {
        let header = json!({"type":"session","session":{
            "id":id,"title":title,"created_at":1,"updated_at":revision,"metadata":{}
        }});
        let message = json!({"type":"message","message":{
            "id":format!("{id}-message"),"session_id":id,"role":"user",
            "content":content,"created_at":2,"metadata":{}
        }});
        format!("{header}\n{message}\n").into_bytes()
    }

    fn visible(ui: &mut rune::Runtime<State>, expected: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            let tree = ui.accessibility_json().to_string();
            if tree.contains(expected) {
                return tree;
            }
            assert!(Instant::now() < deadline, "Data did not show {expected}");
            std::thread::yield_now();
        }
    }

    fn sessions_changed(events: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> bool {
        use tokio::sync::broadcast::error::TryRecvError;
        loop {
            match events.try_recv() {
                Ok(AppEvent::SessionsChanged) => return true,
                Ok(_) => continue,
                Err(TryRecvError::Empty) => return false,
                Err(error) => panic!("session notifications unavailable: {error}"),
            }
        }
    }

    fn import(ui: &mut rune::Runtime<State>, bytes: Vec<u8>) {
        ui.click("data-import-session");
        ui.frame(1. / 60.);
        ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("backup.jsonl", bytes)))
            .unwrap();
        visible(ui, "data-confirm-import");
        ui.click("data-confirm-import");
    }

    #[test]
    fn archive_byte_labels_show_only_reported_domains() {
        let size = (960., 1200.);
        let mut ui = crate::test_app("data", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        visible(&mut ui, "Vault available");
        for (characters, chats, memory, expected) in [
            (128, 256, None, [Some("128 B"), Some("256 B"), None]),
            (
                1536,
                1048576,
                Some(0),
                [Some("1.5 KB"), Some("1 MB"), Some("0 B")],
            ),
        ] {
            ui.update(move |s, _| {
                let domains = &mut s.data.overview.as_mut().unwrap().stats.domains;
                domains.clear();
                for (id, bytes) in [
                    ("chats", Some(chats)),
                    ("providers", Some(999)),
                    ("characters", Some(characters)),
                    ("memory", memory),
                ] {
                    if let Some(bytes) = bytes {
                        domains.push(vault::DomainStats {
                            id: id.into(),
                            count: 1,
                            bytes,
                        });
                    }
                }
            });
            ui.frame(1. / 60.);
            let elements = ui.elements();
            for (id, amount) in ["characters", "chats", "memory"].into_iter().zip(expected) {
                let key = format!("data-bytes-{id}");
                let shown = elements.iter().find(|el| el.key.as_deref() == Some(&key));
                assert_eq!(shown.and_then(|el| el.text.as_deref()), amount, "{id}");
            }
            assert!(ui.find("data-domain-memory").is_some());
            assert!(ui.find("data-domain-providers").is_none());
            assert!(ui.find("data-bytes-providers").is_none());
        }
    }

    #[test]
    fn failed_session_import_recovers_even_when_vault_totals_are_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let database = paths.data.join("airi.sqlite");
        let runtime = Runtime::open(paths).unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let h = runtime.handle();
        executor
            .block_on(h.import_session(document("existing", "first", 7, "keep")))
            .unwrap();
        let size = (960., 1200.);
        let mut ui = crate::test_app_with_runtime("data", size, runtime)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        let tree = visible(&mut ui, "Chat sessions: 1");
        assert!(tree.contains("first") && tree.contains("data-bytes-chats"));

        // Reject one message after its session insert, and independently break only the
        // auxiliary storage read. Neither error may hide a later committed conversation.
        let db = anima_store::Database::open(&database).unwrap();
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger deny_message before insert on messages when new.session_id = 'denied'
                 begin select raise(abort, 'private refusal'); end;
                 alter table memory_embeddings rename to unavailable_embeddings;",
            )?;
            Ok(())
        }).unwrap();
        import(
            &mut ui,
            document("denied", "Rejected title", 8, "private payload"),
        );
        let failed = visible(&mut ui, "no session was changed");
        assert!(failed.contains("data-error") && failed.contains("first"));
        assert!(!failed.contains("data-status") && !failed.contains("Imported session"));
        assert!(!failed.contains("private refusal") && !failed.contains("private payload"));
        assert_eq!(executor.block_on(h.sessions()).unwrap().len(), 1);

        import(
            &mut ui,
            document("incoming", "Newly restored", 9, "restored turn"),
        );
        visible(&mut ui, "Vault unavailable");
        let tree = visible(&mut ui, "Newly restored");
        assert!(tree.contains("first") && tree.contains("Vault unavailable"));
        assert!(tree.contains("Imported session (revision 9)"));
        assert!(!tree.contains("data-error") && !tree.contains("data-bytes-"));
        assert_eq!(
            executor.block_on(h.history("incoming")).unwrap()[0].content,
            "restored turn"
        );
        db.with_connection(|conn| {
            conn.execute_batch("alter table unavailable_embeddings rename to memory_embeddings;")?;
            Ok(())
        })
        .unwrap();
        ui.click("data-refresh");
        let tree = visible(&mut ui, "Chat sessions: 2");
        assert!(tree.contains("data-bytes-chats") && !tree.contains("Vault unavailable"));
    }

    #[test]
    fn confirmed_session_import_refreshes_only_applied_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let h = runtime.handle();
        let existing = document("existing", "Existing session", 7, "original");
        executor
            .block_on(h.import_session(existing.clone()))
            .unwrap();
        executor
            .block_on(h.activate_session(Some("existing")))
            .unwrap();
        let canonical = executor.block_on(h.export_session("existing")).unwrap();
        let size = (960., 1200.);
        let mut ui = crate::test_app_with_runtime("data", size, runtime)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        assert!(visible(&mut ui, "Chat sessions: 1").contains("Existing session"));
        let initial_generation = ui.state.data.overview_generation;
        let mut events = h.subscribe();
        for (status, bytes) in [
            ("duplicate", existing),
            ("older", document("existing", "Older title", 6, "old")),
            (
                "conflict",
                document("existing", "Changed title", 7, "conflict"),
            ),
        ] {
            import(&mut ui, bytes);
            let tree = visible(&mut ui, &format!("not applied ({status}, revision 7)"));
            assert!(tree.contains("Existing session"));
            assert!(!tree.contains("Imported session"));
            assert_eq!(ui.state.data.overview_generation, initial_generation);
            assert_eq!(
                executor.block_on(h.export_session("existing")).unwrap(),
                canonical
            );
            assert!(!sessions_changed(&mut events));
        }
        import(&mut ui, document("incoming", "Newly restored", 7, "new"));
        let tree = visible(&mut ui, "Newly restored");
        assert!(tree.contains("Existing session"));
        assert!(tree.contains("Imported session (revision 7)"));
        assert!(!tree.contains("not applied"));
        visible(&mut ui, "Chat sessions: 2");
        assert_ne!(ui.state.data.overview_generation, initial_generation);
        assert!(sessions_changed(&mut events));
        assert_eq!(
            executor.block_on(h.history("incoming")).unwrap()[0].content,
            "new"
        );
        assert_eq!(
            executor.block_on(h.active_session()).unwrap().unwrap().id,
            "existing"
        );
    }
}
