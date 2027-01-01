// SPDX-License-Identifier: MIT
//! Exclusive profile ownership and verified, local-only upgrade recovery images.
//!
//! Preview path resolution never creates a directory or discovers an installed
//! profile. Recovery images may contain credentials: they stay private beneath
//! the selected data directory and are not portable vault exports.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anima_store::{Database, SCHEMA_VERSION};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{RuntimeError, RuntimeHandle};

const DATABASE: &str = "airi.sqlite";
const STABLE_LOCK: &str = "anima.lock";
const ROLLBACK: &str = "rollback";
const LATEST: &str = "latest.json";
const COMPLETE: &str = "complete.json";
const SNAPSHOT_FILES: [&str; 4] = [DATABASE, "acp.json", "composer_drafts.json", "scenes.json"];

/// Explicit filesystem roots supplied by the native host.
#[derive(Clone, Debug)]
pub struct ProfilePaths {
    /// SQLite database, ACP configuration, ownership locks, and recovery images.
    pub data: PathBuf,
    /// Composer drafts and local scene selection.
    pub support: PathBuf,
    /// Re-creatable model and background assets.
    pub cache: PathBuf,
}

impl ProfilePaths {
    /// Resolve an absolute, isolated preview root without creating anything.
    ///
    /// Existing ancestors are resolved before validating the three children;
    /// a selected root or child may not be a symlink. Known product identities
    /// are rejected on every host, even when that product is not installed.
    ///
    /// # Errors
    ///
    /// Returns [`OpenError::InvalidPath`] for relative, production, overlapping,
    /// or escaping paths, and [`OpenError::Storage`] for unreadable metadata.
    pub fn preview(root: &Path) -> Result<Self, OpenError> {
        let requested = absolute(root)?;
        reject_production(&requested)?;
        let root = resolve_directory(&requested)?;
        reject_production(&root)?;
        if root.parent().is_none() {
            return Err(OpenError::InvalidPath);
        }
        let paths = Self {
            data: root.join("data"),
            support: root.join("support"),
            cache: root.join("cache"),
        };
        for child in [&paths.data, &paths.support, &paths.cache] {
            reject_production(child)?;
            if resolve_directory(child)? != *child || !child.starts_with(&root) {
                return Err(OpenError::InvalidPath);
            }
        }
        paths.validate()?;
        Ok(paths)
    }

    fn validate(&self) -> Result<(), OpenError> {
        let roots = [&self.data, &self.support, &self.cache];
        for root in roots {
            reject_production(root)?;
        }
        for root in roots {
            if absolute(root)? != *root || resolve_directory(root)? != *root {
                return Err(OpenError::InvalidPath);
            }
        }
        for (index, root) in roots.iter().enumerate() {
            if roots[index + 1..]
                .iter()
                .any(|other| root.starts_with(other) || other.starts_with(root))
            {
                return Err(OpenError::InvalidPath);
            }
        }
        Ok(())
    }
}

/// User-safe failure to open a profile; paths, SQL, and credentials are omitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum OpenError {
    /// Another owner, or an ambiguous legacy owner, prevents safe access.
    #[error("Profile already in use. Close the other application and retry.")]
    InUse,
    /// The selected roots or a protected child are unsafe.
    #[error("Choose an absolute, isolated profile directory without redirected paths.")]
    InvalidPath,
    /// The profile is unreadable, read-only, corrupt, or uses a newer schema.
    #[error(
        "The profile could not be opened safely. Check its permissions and application version."
    )]
    Storage,
    /// A verified recovery image could not be completed before opening writes.
    #[error(
        "A complete recovery backup could not be created. No upgrade was started; retry or quit."
    )]
    Backup,
}

/// A read-only snapshot of the current profile, without identifiers or content.
#[derive(Clone, Copy, Debug)]
pub struct ProfileHealth {
    /// Session rows, a lower bound if equal to [`Self::COUNT_LIMIT`].
    pub sessions: u64,
    /// Message rows, a lower bound if equal to [`Self::COUNT_LIMIT`].
    pub messages: u64,
    /// Wall-clock time when the counts were read.
    pub checked_at: SystemTime,
    /// Monotonic elapsed time since acquiring this profile, not process uptime.
    pub uptime: Duration,
}

impl ProfileHealth {
    /// Maximum rows inspected per table by one diagnostic.
    pub const COUNT_LIMIT: u64 = 100_000;
}

impl RuntimeHandle {
    /// Check local chat storage on demand without publishing an invalidation.
    ///
    /// # Errors
    /// Returns a sanitized runtime error if closed or the read cannot complete.
    pub async fn profile_health(&self) -> Result<ProfileHealth, RuntimeError> {
        self.read(|services| {
            // One SQLite snapshot, bounding both inputs before aggregation. Do not
            // load conversation content, credentials or the rest of the vault.
            let (sessions, messages) = services.core.db.with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT (SELECT count(*) FROM (SELECT 1 FROM sessions LIMIT ?1)),
                                (SELECT count(*) FROM (SELECT 1 FROM messages LIMIT ?1))",
                        [ProfileHealth::COUNT_LIMIT],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(Into::into)
            })?;
            Ok(ProfileHealth {
                sessions,
                messages,
                checked_at: SystemTime::now(),
                uptime: services._guard.opened.elapsed(),
            })
        })
        .await
    }
}

/// Owns the stable OS lock and, on Linux, the legacy compatibility guard.
pub(crate) struct ProfileGuard {
    opened: Instant,
    lock: Option<File>,
    #[cfg(target_os = "linux")]
    legacy: Option<anima_core::single_instance::LockGuard>,
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        // The PID marker must disappear while the stable inode is still owned.
        #[cfg(target_os = "linux")]
        drop(self.legacy.take());
        if let Some(lock) = self.lock.take() {
            let _ = lock.unlock();
            // Closing also releases the OS lock if explicit unlock failed. The
            // stable path is deliberately never removed or replaced.
        }
    }
}

/// Open only after ownership and the pre-migration recovery image are secured.
pub(crate) fn open(paths: &ProfilePaths) -> Result<(ProfileGuard, Database), OpenError> {
    paths.validate()?;
    private_directory(&paths.data).map_err(path_error)?;
    validate_children(paths)?;

    let lock = private_open(&paths.data.join(STABLE_LOCK), true).map_err(path_error)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Err(OpenError::InUse),
        Err(fs::TryLockError::Error(_)) => return Err(OpenError::Storage),
    }
    #[cfg(target_os = "linux")]
    let legacy = {
        use anima_core::single_instance::{self, SingleInstanceError};
        validate_legacy_pid(&paths.data.join(single_instance::LOCK_FILE_NAME))?;
        let legacy = single_instance::acquire(&paths.data).map_err(|error| match error {
            SingleInstanceError::AlreadyRunning { .. } => OpenError::InUse,
            SingleInstanceError::Io { .. } => OpenError::Storage,
        })?;
        private_open(&paths.data.join(single_instance::LOCK_FILE_NAME), false)
            .map_err(path_error)?;
        legacy
    };
    let guard = ProfileGuard {
        opened: Instant::now(),
        lock: Some(lock),
        #[cfg(target_os = "linux")]
        legacy: Some(legacy),
    };
    // Re-check after ownership acquisition, before SQLite can open sidecars.
    private_directory(&paths.support).map_err(path_error)?;
    private_directory(&paths.cache).map_err(path_error)?;
    validate_children(paths)?;
    let previous = latest_snapshot(paths)?;
    let database_path = paths.data.join(DATABASE);
    let existing_metadata = checked_file(&database_path, true).map_err(path_error)?;
    let existing = existing_metadata.is_some();
    let empty = existing_metadata
        .as_ref()
        .is_some_and(|metadata| metadata.len() == 0);
    // SQLite accepts a zero-byte file as a fresh database. Only a recorded
    // first-use absence permits retrying an interrupted file creation.
    if !existing || empty {
        if previous
            .as_ref()
            .is_some_and(|snapshot| snapshot.database_present)
            || (empty && previous.is_none())
            || ["airi.sqlite-wal", "airi.sqlite-shm", "airi.sqlite-journal"]
                .iter()
                .any(|name| {
                    checked_file(&paths.data.join(name), false)
                        .map_or(true, |entry| entry.is_some())
                })
        {
            return Err(OpenError::Storage);
        }
        require_first_use(&paths.data.join(ROLLBACK))?;
    }
    let source = if existing && !empty {
        let connection = read_connection(&database_path).map_err(|error| sqlite_error(&error))?;
        // Reject unsupported input read-only. Check again in the snapshot in
        // case another writer committed before we obtained the reservation.
        checked_schema(&connection)?;
        let reservation = reserve_writer(&database_path).map_err(|error| sqlite_error(&error))?;
        connection
            .execute_batch("BEGIN DEFERRED")
            .map_err(|error| sqlite_error(&error))?;
        let version = checked_schema(&connection)?;
        integrity(&connection, "quick_check").map_err(|error| sqlite_error(&error))?;
        Some((connection, version, reservation))
    } else {
        None
    };
    let version = source.as_ref().map(|(_, version, _)| *version);
    let needs_snapshot = previous.as_ref().is_none_or(|snapshot| {
        snapshot.target_schema != SCHEMA_VERSION || version.is_some_and(|v| v < SCHEMA_VERSION)
    });
    let finish_adoption = previous.is_none() && version.is_none()
        || previous
            .as_ref()
            .is_some_and(|snapshot| !snapshot.database_present);
    if needs_snapshot {
        snapshot(
            paths,
            source.as_ref().map(|(connection, _, _)| connection),
            version,
        )?;
    }
    drop(source);
    validate_children(paths)?;
    // SQLite inherits the database mode for new WAL/SHM files. Tighten existing
    // sidecars only after their contents are protected by the recovery image.
    for name in [
        DATABASE,
        "airi.sqlite-wal",
        "airi.sqlite-shm",
        "airi.sqlite-journal",
    ] {
        if name != DATABASE
            && checked_file(&paths.data.join(name), true)
                .map_err(path_error)?
                .is_some()
        {
            private_open(&paths.data.join(name), false).map_err(path_error)?;
        }
    }
    // Never chmod read-only input into appearing writable. The mode check above
    // verifies owner write permission before this operation is allowed.
    private_open(&database_path, true).map_err(path_error)?;
    let database = Database::open(&database_path).map_err(|error| {
        error
            .downcast_ref::<rusqlite::Error>()
            .map_or(OpenError::Storage, sqlite_error)
    })?;
    if finish_adoption {
        let _reservation = reserve_writer(&database_path).map_err(|error| sqlite_error(&error))?;
        let connection = read_connection(&database_path).map_err(|error| sqlite_error(&error))?;
        connection
            .execute_batch("BEGIN DEFERRED")
            .map_err(|error| sqlite_error(&error))?;
        integrity(&connection, "integrity_check").map_err(|error| sqlite_error(&error))?;
        snapshot(
            paths,
            Some(&connection),
            Some(schema(&connection).map_err(|error| sqlite_error(&error))?),
        )?;
    }
    Ok((guard, database))
}

fn absolute(path: &Path) -> Result<PathBuf, OpenError> {
    if !path.is_absolute() {
        return Err(OpenError::InvalidPath);
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(OpenError::InvalidPath),
            Component::CurDir => {}
            component => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

pub(crate) fn resolve_directory(path: &Path) -> Result<PathBuf, OpenError> {
    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(OpenError::InvalidPath);
                }
                let mut resolved =
                    fs::canonicalize(ancestor).map_err(|_| OpenError::InvalidPath)?;
                if !fs::metadata(&resolved)
                    .map_err(|_| OpenError::Storage)?
                    .is_dir()
                {
                    return Err(OpenError::InvalidPath);
                }
                for component in tail.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tail.push(ancestor.file_name().ok_or(OpenError::InvalidPath)?);
                ancestor = ancestor.parent().ok_or(OpenError::InvalidPath)?;
            }
            Err(_) => return Err(OpenError::Storage),
        }
    }
}

fn reject_production(path: &Path) -> Result<(), OpenError> {
    // Component-based, not an installed-profile lookup: Windows/macOS names
    // remain protected when tests or preview roots are resolved on Linux.
    let components: Vec<_> = path
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .map(str::to_ascii_lowercase)
        .collect();
    if components.iter().any(|component| {
        matches!(
            component.as_str(),
            "airi-slint"
                | "com.example.anima_control"
                | "anima_control"
                | "com.example.animacontrol"
                | "org.moeru.airi.anima_control"
        )
    }) {
        return Err(OpenError::InvalidPath);
    }
    // Selecting a known parent namespace would also contain its production
    // roots. A distinct child with no legacy identity is still permitted.
    let suffixes: &[&[&str]] = &[
        &[".local"],
        &[".local", "share"],
        &[".cache"],
        &["appdata"],
        &["com.example"],
        &["appdata", "roaming"],
        &["appdata", "local"],
        &["library"],
        &["library", "application support"],
        &["library", "caches"],
    ];
    if suffixes.iter().any(|suffix| {
        components.len() >= suffix.len()
            && components[components.len() - suffix.len()..]
                .iter()
                .map(String::as_str)
                .eq(suffix.iter().copied())
    }) || matches!(components.as_slice(), [root, home] if root == "/" && (home == "home" || home == "users" || home == "root"))
        || (components.len() == 3
            && components[0] == "/"
            && matches!(components[1].as_str(), "home" | "users"))
    {
        return Err(OpenError::InvalidPath);
    }
    Ok(())
}

fn validate_children(paths: &ProfilePaths) -> Result<(), OpenError> {
    paths.validate()?;
    for name in [
        DATABASE,
        "airi.sqlite-wal",
        "airi.sqlite-shm",
        "airi.sqlite-journal",
        "acp.json",
        STABLE_LOCK,
    ] {
        checked_file(&paths.data.join(name), true).map_err(path_error)?;
    }
    for name in ["composer_drafts.json", "scenes.json"] {
        checked_file(&paths.support.join(name), true).map_err(path_error)?;
    }
    let builtins = paths.support.join("builtins");
    if resolve_directory(&builtins)? != builtins {
        return Err(OpenError::InvalidPath);
    }
    for name in [
        "cozy-tea-corner-in-pastel-hues.jpg",
        "cute-streaming-room-with-pastel-decor.jpg",
    ] {
        checked_file(&builtins.join(name), true).map_err(path_error)?;
    }
    #[cfg(target_os = "linux")]
    {
        // Do not interpret an unreadable PID here: the legacy guard must treat
        // it conservatively as a possibly live owner.
        regular_metadata(&paths.data.join(anima_core::single_instance::LOCK_FILE_NAME))
            .map_err(path_error)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn validate_legacy_pid(path: &Path) -> Result<(), OpenError> {
    let Some(metadata) = regular_metadata(path).map_err(path_error)? else {
        return Ok(());
    };
    let mut file = File::open(path).map_err(|_| OpenError::InUse)?;
    if !same_file(&metadata, &file.metadata().map_err(|_| OpenError::InUse)?) {
        return Err(OpenError::InvalidPath);
    }
    let mut text = String::new();
    Read::by_ref(&mut file)
        .take(33)
        .read_to_string(&mut text)
        .map_err(|_| OpenError::InUse)?;
    let pid = text.trim();
    if text.len() > 32
        || pid.is_empty()
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
        || pid.parse::<u32>().ok().is_none_or(|pid| pid == 0)
    {
        return Err(OpenError::InUse);
    }
    Ok(())
}

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "unsafe profile path")
}

fn path_error(error: io::Error) -> OpenError {
    if error.kind() == io::ErrorKind::InvalidInput {
        OpenError::InvalidPath
    } else {
        OpenError::Storage
    }
}

fn regular_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(invalid_path());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(invalid_path());
        }
    }
    Ok(Some(metadata))
}

pub(crate) fn checked_file(path: &Path, writable: bool) -> io::Result<Option<Metadata>> {
    let metadata = regular_metadata(path)?;
    if let Some(metadata) = &metadata {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let required = if writable { 0o600 } else { 0o400 };
            if metadata.permissions().mode() & required != required {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        if writable && metadata.permissions().readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(metadata)
}

fn private_directory(path: &Path) -> io::Result<()> {
    if resolve_directory(path).map_err(|_| invalid_path())? != path {
        return Err(invalid_path());
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid_path());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o700 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn same_file(first: &Metadata, second: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        first.dev() == second.dev() && first.ino() == second.ino()
    }
    #[cfg(not(unix))]
    {
        first.len() == second.len() && first.modified().ok() == second.modified().ok()
    }
}

fn private_open(path: &Path, create: bool) -> io::Result<File> {
    let before = checked_file(path, true)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if before.is_none() {
        if !create {
            return Err(io::ErrorKind::NotFound.into());
        }
        // create_new also rejects a final-component symlink atomically.
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    let after = regular_metadata(path)?.ok_or_else(invalid_path)?;
    if !same_file(&file.metadata()?, &after)
        || before
            .as_ref()
            .is_some_and(|before| !same_file(before, &after))
    {
        return Err(invalid_path());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn read_connection(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::ZERO)?;
    Ok(connection)
}

// WAL readers can see an old committed image during a live write. Reserve
// the writer slot until publication, on a separate connection because the
// SQLite backup source cannot itself be in a write transaction. Closing the
// reservation rolls it back without modifying any rows. Disable last-close
// checkpointing too, so failed publication leaves existing main/WAL bytes intact.
fn reserve_writer(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )?;
    connection.busy_timeout(Duration::ZERO)?;
    connection.execute_batch("BEGIN IMMEDIATE")?;
    Ok(connection)
}

fn checked_schema(connection: &Connection) -> Result<i32, OpenError> {
    let version = schema(connection).map_err(|error| sqlite_error(&error))?;
    if !(0..=SCHEMA_VERSION).contains(&version) {
        return Err(OpenError::Storage);
    }
    Ok(version)
}

fn sqlite_error(error: &rusqlite::Error) -> OpenError {
    match error {
        rusqlite::Error::SqliteFailure(error, _)
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            OpenError::InUse
        }
        _ => OpenError::Storage,
    }
}

fn schema(connection: &Connection) -> rusqlite::Result<i32> {
    connection.query_row("PRAGMA user_version", [], |row| row.get(0))
}

fn integrity(connection: &Connection, pragma: &str) -> rusqlite::Result<()> {
    let mut statement = connection.prepare(&format!("PRAGMA {pragma}"))?;
    let mut rows = statement.query([])?;
    let mut valid = false;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(0)? != "ok" || valid {
            return Err(rusqlite::Error::InvalidQuery);
        }
        valid = true;
    }
    if valid {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

fn row_counts(connection: &Connection) -> rusqlite::Result<BTreeMap<String, u64>> {
    let mut statement = connection.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name",
    )?;
    let names = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut counts = BTreeMap::new();
    for name in names {
        let name = name?;
        let quoted = name.replace('"', "\"\"");
        let count =
            connection.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |row| {
                row.get(0)
            })?;
        counts.insert(name, count);
    }
    Ok(counts)
}

#[derive(Deserialize, Serialize)]
struct Latest {
    version: u32,
    directory: String,
    target_schema: i32,
    #[serde(skip)]
    database_present: bool,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    version: u32,
    schema: Option<i32>,
    target_schema: i32,
    rows: BTreeMap<String, u64>,
    files: BTreeMap<String, Option<FileImage>>,
}

#[derive(Deserialize, Serialize)]
struct FileImage {
    bytes: u64,
    sha256: String,
}

// An image is published before latest.json. A missing or stale first-use
// pointer cannot establish that a database was never adopted. Only consult
// older images when SQLite would otherwise create a fresh database.
fn require_first_use(rollback: &Path) -> Result<(), OpenError> {
    let entries = match fs::read_dir(rollback) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(OpenError::Backup),
    };
    for entry in entries {
        let entry = entry.map_err(|_| OpenError::Backup)?;
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"snapshot-")
        {
            continue;
        }
        if read_manifest(&entry.path())?.schema.is_some() {
            return Err(OpenError::Storage);
        }
    }
    Ok(())
}

fn read_manifest(directory: &Path) -> Result<Manifest, OpenError> {
    if resolve_directory(directory).map_err(|_| OpenError::Backup)? != directory {
        return Err(OpenError::Backup);
    }
    let manifest: Manifest = read_json(&directory.join(COMPLETE))?;
    for name in ["airi.sqlite-wal", "airi.sqlite-shm", "airi.sqlite-journal"] {
        if regular_metadata(&directory.join(name))
            .map_err(|_| OpenError::Backup)?
            .is_some()
        {
            return Err(OpenError::Backup);
        }
    }
    let database = checked_file(&directory.join(DATABASE), false).map_err(|_| OpenError::Backup)?;
    if manifest.version != 1
        || manifest.schema.is_some() != database.is_some()
        || !(0..=SCHEMA_VERSION).contains(&manifest.target_schema)
        || manifest.files.len() != SNAPSHOT_FILES.len()
        || !SNAPSHOT_FILES
            .iter()
            .all(|name| manifest.files.contains_key(*name))
        || manifest
            .schema
            .is_some_and(|schema| schema < 0 || schema > manifest.target_schema)
        || manifest.schema.is_some() != manifest.files.get(DATABASE).is_some_and(Option::is_some)
        || (manifest.schema.is_none() && !manifest.rows.is_empty())
    {
        return Err(OpenError::Backup);
    }
    Ok(manifest)
}

fn latest_snapshot(paths: &ProfilePaths) -> Result<Option<Latest>, OpenError> {
    let rollback = paths.data.join(ROLLBACK);
    match fs::symlink_metadata(&rollback) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err(OpenError::Backup),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(OpenError::Backup),
    }
    private_directory(&rollback).map_err(|_| OpenError::Backup)?;
    let marker = rollback.join(LATEST);
    if checked_file(&marker, false)
        .map_err(|_| OpenError::Backup)?
        .is_none()
    {
        return Ok(None);
    }
    let mut latest: Latest = read_json(&marker)?;
    let mut components = Path::new(&latest.directory).components();
    if latest.version != 1
        || !(0..=SCHEMA_VERSION).contains(&latest.target_schema)
        || !latest.directory.starts_with("snapshot-")
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(OpenError::Backup);
    }
    let directory = rollback.join(&latest.directory);
    let manifest = read_manifest(&directory)?;
    if manifest.target_schema != latest.target_schema {
        return Err(OpenError::Backup);
    }
    latest.database_present = manifest.schema.is_some();
    if let Some(version) = manifest.schema {
        let connection =
            read_connection(&directory.join(DATABASE)).map_err(|_| OpenError::Backup)?;
        integrity(&connection, "integrity_check").map_err(|_| OpenError::Backup)?;
        if schema(&connection).map_err(|_| OpenError::Backup)? != version
            || row_counts(&connection).map_err(|_| OpenError::Backup)? != manifest.rows
        {
            return Err(OpenError::Backup);
        }
    }
    for (name, image) in manifest.files {
        let path = directory.join(name);
        let metadata = checked_file(&path, false).map_err(|_| OpenError::Backup)?;
        match (image, metadata) {
            (None, None) => {}
            (Some(image), Some(metadata))
                if image.bytes == metadata.len() && image.sha256.len() == 64 =>
            {
                if file_image(&path).map_err(|_| OpenError::Backup)?.sha256 != image.sha256 {
                    return Err(OpenError::Backup);
                }
            }
            _ => return Err(OpenError::Backup),
        }
    }
    Ok(Some(latest))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, OpenError> {
    checked_file(path, false)
        .map_err(|_| OpenError::Backup)?
        .ok_or(OpenError::Backup)?;
    let mut file = File::open(path).map_err(|_| OpenError::Backup)?;
    let after = regular_metadata(path)
        .map_err(|_| OpenError::Backup)?
        .ok_or(OpenError::Backup)?;
    if !same_file(&file.metadata().map_err(|_| OpenError::Backup)?, &after) {
        return Err(OpenError::Backup);
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OpenError::Backup)?;
    if bytes.len() > 1024 * 1024 {
        return Err(OpenError::Backup);
    }
    serde_json::from_slice(&bytes).map_err(|_| OpenError::Backup)
}

fn snapshot(
    paths: &ProfilePaths,
    source: Option<&Connection>,
    version: Option<i32>,
) -> Result<(), OpenError> {
    let rollback = paths.data.join(ROLLBACK);
    private_directory(&rollback).map_err(|_| OpenError::Backup)?;
    sync_directory(&paths.data).map_err(|_| OpenError::Backup)?;
    let stage = tempfile::Builder::new()
        .prefix(".incomplete-")
        .tempdir_in(&rollback)
        .map_err(|_| OpenError::Backup)?;
    // The staging directory is renamed into place as the published image, so it
    // must already be private: `tempdir_in` honours the process umask, not 0700.
    private_directory(stage.path()).map_err(|_| OpenError::Backup)?;
    let mut files = BTreeMap::new();
    let mut rows = BTreeMap::new();
    if let Some(source) = source {
        rows = row_counts(source).map_err(|_| OpenError::Backup)?;
        let destination_path = stage.path().join(DATABASE);
        private_open(&destination_path, true).map_err(|_| OpenError::Backup)?;
        let mut destination = Connection::open_with_flags(
            &destination_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| OpenError::Backup)?;
        {
            let backup = Backup::new(source, &mut destination).map_err(|_| OpenError::Backup)?;
            // Ownership requires other apps to be stopped. An unexpected writer
            // or lock fails closed rather than entering an unbounded retry loop.
            if !matches!(
                backup.step(-1).map_err(|_| OpenError::Backup)?,
                StepResult::Done
            ) {
                return Err(OpenError::Backup);
            }
        }
        destination
            .pragma_update(None, "journal_mode", "DELETE")
            .map_err(|_| OpenError::Backup)?;
        integrity(&destination, "integrity_check").map_err(|_| OpenError::Backup)?;
        if schema(&destination).map_err(|_| OpenError::Backup)?
            != version.ok_or(OpenError::Backup)?
            || row_counts(&destination).map_err(|_| OpenError::Backup)? != rows
        {
            return Err(OpenError::Backup);
        }
        destination.close().map_err(|_| OpenError::Backup)?;
        private_open(&destination_path, false)
            .and_then(|file| file.sync_all())
            .map_err(|_| OpenError::Backup)?;
        files.insert(
            DATABASE.to_owned(),
            Some(file_image(&destination_path).map_err(|_| OpenError::Backup)?),
        );
    } else {
        files.insert(DATABASE.to_owned(), None);
    }
    for name in &SNAPSHOT_FILES[1..] {
        let source = if *name == "acp.json" {
            paths.data.join(name)
        } else {
            paths.support.join(name)
        };
        let image =
            copy_support(&source, &stage.path().join(name)).map_err(|_| OpenError::Backup)?;
        files.insert((*name).to_owned(), image);
    }
    let manifest = Manifest {
        version: 1,
        schema: version,
        target_schema: SCHEMA_VERSION,
        rows,
        files,
    };
    publish_json(&stage.path().join(COMPLETE), &manifest).map_err(|_| OpenError::Backup)?;
    sync_directory(stage.path()).map_err(|_| OpenError::Backup)?;
    let directory = format!("snapshot-{}", uuid::Uuid::new_v4());
    let published = rollback.join(&directory);
    fs::rename(stage.path(), &published).map_err(|_| OpenError::Backup)?;
    // TempDir now owns a vanished staging name; its Drop never removes the
    // published image. A failed latest-marker write leaves the prior image and
    // marker intact, plus this independently complete recovery image.
    sync_directory(&rollback).map_err(|_| OpenError::Backup)?;
    let latest = Latest {
        version: 1,
        directory,
        target_schema: SCHEMA_VERSION,
        database_present: version.is_some(),
    };
    publish_json(&rollback.join(LATEST), &latest).map_err(|_| OpenError::Backup)?;
    sync_directory(&rollback).map_err(|_| OpenError::Backup)?;
    Ok(())
}

fn hex_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn file_image(path: &Path) -> io::Result<FileImage> {
    let metadata = checked_file(path, false)?.ok_or_else(invalid_path)?;
    let mut file = File::open(path)?;
    if !same_file(&metadata, &file.metadata()?) {
        return Err(invalid_path());
    }
    let mut hash = Sha256::new();
    let bytes = hash_stream(&mut file, &mut hash, None)?;
    Ok(FileImage {
        bytes,
        sha256: hex_digest(&hash.finalize()),
    })
}

fn hash_stream(
    source: &mut File,
    hash: &mut Sha256,
    mut destination: Option<&mut File>,
) -> io::Result<u64> {
    let mut buffer = [0; 16 * 1024];
    let mut total = 0;
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            return Ok(total);
        }
        hash.update(&buffer[..count]);
        if let Some(destination) = destination.as_mut() {
            destination.write_all(&buffer[..count])?;
        }
        total += count as u64;
    }
}

fn copy_support(source: &Path, destination: &Path) -> io::Result<Option<FileImage>> {
    let Some(before) = checked_file(source, false)? else {
        return Ok(None);
    };
    let mut input = File::open(source)?;
    if !same_file(&before, &input.metadata()?) {
        return Err(invalid_path());
    }
    let mut output = private_open(destination, true)?;
    let mut hash = Sha256::new();
    let bytes = hash_stream(&mut input, &mut hash, Some(&mut output))?;
    output.sync_all()?;
    let after = checked_file(source, false)?.ok_or_else(invalid_path)?;
    if !same_file(&before, &after)
        || before.len() != bytes
        || before.len() != after.len()
        || before.modified()? != after.modified()?
    {
        return Err(invalid_path());
    }
    let image = file_image(destination)?;
    if image.bytes != bytes || image.sha256 != hex_digest(&hash.finalize()) {
        return Err(invalid_path());
    }
    Ok(Some(image))
}

fn publish_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(metadata) = regular_metadata(path)? {
        if metadata.permissions().readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let parent = path.parent().ok_or_else(invalid_path)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temporary, value).map_err(io::Error::other)?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
