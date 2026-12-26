// SPDX-License-Identifier: MIT
//! Private, profile-scoped model files. Names come only from the closed catalog.

use super::{transfer::matches_digest, DownloadError, ModelId, ModelInfo};
use crate::ProfilePaths;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::time::SystemTime;

const ROOT: &str = "managed-models";

// Hosts can supply the same disposable cache root for different data roots.
// The latter is canonical and exclusively locked for the operation's lifetime.
fn namespace(paths: &ProfilePaths) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(64);
    for &byte in Sha256::digest(paths.data.as_os_str().as_encoded_bytes()).iter() {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 15)]));
    }
    name
}

fn path(paths: &ProfilePaths, info: &ModelInfo) -> PathBuf {
    paths
        .cache
        .join(ROOT)
        .join(namespace(paths))
        .join(info.filename)
}

impl ProfilePaths {
    /// Reserved cache location, not a claim of existence or verification. Manually
    /// selected files and the older local engine defaults are separate from this tree.
    pub fn managed_model_path(&self, id: ModelId) -> PathBuf {
        path(self, id.info())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    identity: (u64, u64),
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

fn unsafe_entry() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn stamp(file: &File) -> io::Result<Stamp> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(unsafe_entry());
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(Stamp {
        identity: platform::identity(file, &metadata)?,
        length: metadata.len(),
        modified: metadata.modified()?,
        #[cfg(unix)]
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{mkdirat, openat, renameat, unlinkat, AtFlags, Mode, OFlags, CWD};
    use std::fs::Metadata;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    pub(super) fn identity(_: &File, m: &Metadata) -> io::Result<(u64, u64)> {
        if m.uid() != rustix::process::geteuid().as_raw()
            || m.mode() & 0o022 != 0
            || (m.is_file() && m.nlink() != 1)
        {
            return Err(unsafe_entry());
        }
        Ok((m.dev(), m.ino()))
    }

    pub(super) struct Directory(File);

    impl Directory {
        pub(super) fn open(paths: &ProfilePaths, create: bool) -> io::Result<Self> {
            // Resolve every component relative to the held parent, including the host
            // cache root. A later symlink substitution cannot redirect an *at call.
            let directory = OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let traverse = directory | OFlags::PATH;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let traverse = directory | OFlags::RDONLY;
            let mut parent = File::from(openat(CWD, "/", traverse, Mode::empty())?);
            for component in paths.cache.components() {
                match component {
                    Component::RootDir => continue,
                    Component::Normal(name) => {
                        parent = openat(&parent, name, traverse, Mode::empty())?.into();
                    }
                    _ => return Err(unsafe_entry()),
                }
            }
            identity(&parent, &parent.metadata()?)?;
            for component in [ROOT, &namespace(paths)] {
                if create {
                    match mkdirat(&parent, component, Mode::RWXU) {
                        Ok(()) => {
                            // Linux O_PATH handles can't be synced directly.
                            File::from(openat(
                                &parent,
                                ".",
                                directory | OFlags::RDONLY,
                                Mode::empty(),
                            )?)
                            .sync_all()?;
                        }
                        Err(rustix::io::Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                parent = openat(
                    &parent,
                    component,
                    directory | OFlags::RDONLY,
                    Mode::empty(),
                )?
                .into();
                identity(&parent, &parent.metadata()?)?;
            }
            Ok(Self(parent))
        }

        pub(super) fn current(&self, paths: &ProfilePaths) -> io::Result<bool> {
            let other = Self::open(paths, false)?;
            Ok(
                identity(&self.0, &self.0.metadata()?)?
                    == identity(&other.0, &other.0.metadata()?)?,
            )
        }

        pub(super) fn file(&self, name: &str, create: bool) -> io::Result<File> {
            let access = if create {
                OFlags::CREATE | OFlags::EXCL | OFlags::RDWR
            } else {
                // A FIFO or device must not block before the regular-file check.
                OFlags::NONBLOCK | OFlags::RDONLY
            };
            Ok(openat(
                &self.0,
                name,
                OFlags::CLOEXEC | OFlags::NOFOLLOW | access,
                Mode::RUSR | Mode::WUSR,
            )?
            .into())
        }

        pub(super) fn unlink(&self, name: &str) -> io::Result<()> {
            Ok(unlinkat(&self.0, name, AtFlags::empty())?)
        }

        pub(super) fn replace(&self, stage: &str, target: &str) -> io::Result<()> {
            Ok(renameat(&self.0, stage, &self.0, target)?)
        }

        pub(super) fn sync(&self) -> io::Result<()> {
            self.0.sync_all()
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::fs::{self, Metadata, OpenOptions};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    pub(super) fn identity(file: &File, m: &Metadata) -> io::Result<(u64, u64)> {
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(unsafe_entry());
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the handle for this synchronous call; info is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if m.is_file() && info.nNumberOfLinks != 1 {
            return Err(unsafe_entry());
        }
        Ok((
            u64::from(info.dwVolumeSerialNumber),
            u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        ))
    }

    pub(super) struct Directory {
        path: PathBuf,
        // Denying delete sharing pins the chain during path-based Windows operations.
        _parents: Vec<File>,
    }

    impl Directory {
        pub(super) fn open(paths: &ProfilePaths, create: bool) -> io::Result<Self> {
            let mut path = PathBuf::new();
            let mut parents = Vec::new();
            let full = paths.cache.join(ROOT).join(namespace(paths));
            for component in full.components() {
                path.push(component);
                if !path.is_absolute() {
                    continue;
                }
                if create && path != paths.cache && path.starts_with(&paths.cache) {
                    match fs::create_dir(&path) {
                        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                            return Err(error)
                        }
                        _ => {}
                    }
                }
                let parent = OpenOptions::new()
                    .read(true)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .open(&path)?;
                let metadata = parent.metadata()?;
                if !metadata.is_dir()
                    || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                {
                    return Err(unsafe_entry());
                }
                parents.push(parent);
            }
            Ok(Self {
                path,
                _parents: parents,
            })
        }

        pub(super) fn current(&self, paths: &ProfilePaths) -> io::Result<bool> {
            Ok(self.path == fs::canonicalize(paths.cache.join(ROOT).join(namespace(paths)))?)
        }

        pub(super) fn file(&self, name: &str, create: bool) -> io::Result<File> {
            OpenOptions::new()
                .read(true)
                .write(create)
                .create_new(create)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))
        }

        pub(super) fn unlink(&self, name: &str) -> io::Result<()> {
            fs::remove_file(self.path.join(name))
        }

        pub(super) fn replace(&self, stage: &str, target: &str) -> io::Result<()> {
            let wide = |name: &str| {
                self.path
                    .join(name)
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect::<Vec<_>>()
            };
            let source = wide(stage);
            let destination = wide(target);
            // SAFETY: owned NUL-terminated strings remain live through the call.
            // No COPY_ALLOWED: only a same-directory rename is acceptable.
            if unsafe {
                MoveFileExW(
                    source.as_ptr(),
                    destination.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}

use platform::Directory;

fn existing<T>(result: io::Result<T>) -> Result<T, DownloadError> {
    result.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => DownloadError::Missing,
        _ => error.into(),
    })
}

impl Directory {
    fn lookup(&self, name: &str) -> io::Result<Option<Stamp>> {
        match self.file(name, false) {
            Ok(file) => stamp(&file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    // Each model has one reserved sibling. No glob, recursive delete, or cleanup
    // of unknown files. Only the exclusive job for this profile can call this.
    fn recover(&self, name: &str) -> io::Result<()> {
        if self.lookup(name)?.is_some() {
            self.unlink(name)?;
        }
        Ok(())
    }
}

fn stage_name(info: &ModelInfo) -> String {
    format!(".{}.part", info.filename)
}

// Verify the actual open file, not just the incoming stream or a saved receipt.
// Only the smaller Whisper loader asks for bytes, and only after the size check.
fn digest(
    file: &mut File,
    info: &ModelInfo,
    cancelled: impl Fn() -> bool,
    mut bytes: Option<&mut Vec<u8>>,
) -> Result<Stamp, DownloadError> {
    let before = stamp(file)?;
    if before.length != info.bytes {
        return Err(DownloadError::Integrity);
    }
    if let Some(output) = &mut bytes {
        let capacity = usize::try_from(info.bytes).map_err(|_| DownloadError::Memory)?;
        output
            .try_reserve_exact(capacity)
            .map_err(|_| DownloadError::Memory)?;
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut remaining = info.bytes;
    loop {
        if cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or(DownloadError::Integrity)?;
        hash.update(&buffer[..count]);
        if let Some(output) = &mut bytes {
            output.extend_from_slice(&buffer[..count]);
        }
    }
    if remaining != 0 || !matches_digest(hash, info.sha256) || stamp(file)? != before {
        return Err(DownloadError::Integrity);
    }
    Ok(before)
}

pub(super) fn inspect(
    paths: &ProfilePaths,
    info: &ModelInfo,
    recover: bool,
    cancelled: impl Fn() -> bool,
    bytes: Option<&mut Vec<u8>>,
) -> Result<Stamp, DownloadError> {
    let dir = existing(Directory::open(paths, false))?;
    if recover {
        dir.recover(&stage_name(info))?;
    }
    let mut file = existing(dir.file(info.filename, false))?;
    let verified = digest(&mut file, info, cancelled, bytes)?;
    if !dir.current(paths)? || dir.lookup(info.filename)? != Some(verified) {
        return Err(DownloadError::Stale);
    }
    Ok(verified)
}

pub(crate) fn verify_file(paths: &ProfilePaths, info: &ModelInfo) -> Result<(), DownloadError> {
    inspect(paths, info, false, || false, None).map(|_| ())
}

#[cfg(any(feature = "whisper-local", test))]
pub(super) fn verified_bytes(
    paths: &ProfilePaths,
    info: &ModelInfo,
) -> Result<Vec<u8>, DownloadError> {
    let mut bytes = Vec::new();
    inspect(paths, info, false, || false, Some(&mut bytes))?;
    Ok(bytes)
}

pub(super) fn current(paths: &ProfilePaths, info: &ModelInfo) -> Option<Stamp> {
    Directory::open(paths, false)
        .and_then(|dir| dir.lookup(info.filename))
        .ok()
        .flatten()
}

pub(super) struct Stage {
    dir: Directory,
    name: String,
    identity: (u64, u64),
    published: bool,
}

pub(super) struct Sealed {
    file: File,
    stage: Stage,
    verified: Stamp,
}

impl Stage {
    pub(super) fn create(job: &super::Job) -> Result<(Self, File), DownloadError> {
        let dir = Directory::open(&job.permit.paths, true)?;
        if dir.lookup(job.info.filename)? != job.previous {
            return Err(DownloadError::Stale);
        }
        let name = stage_name(job.info);
        dir.recover(&name)?;
        let file = dir.file(&name, true)?;
        let identity = stamp(&file)?.identity;
        Ok((
            Self {
                dir,
                name,
                identity,
                published: false,
            },
            file,
        ))
    }

    pub(super) fn seal(self, job: &super::Job, file: File) -> Result<Sealed, DownloadError> {
        job.check_cancelled()?;
        file.sync_all()?;
        // In particular, Windows may defer last-write timestamps until close.
        drop(file);
        let mut file = self.dir.file(&self.name, false)?;
        if stamp(&file)?.identity != self.identity {
            return Err(DownloadError::Stale);
        }
        let verified = digest(&mut file, job.info, || job.cancelled(), None)?;
        Ok(Sealed {
            stage: self,
            file,
            verified,
        })
    }
}

impl Sealed {
    pub(super) fn publish(
        mut self,
        job: &super::Job,
    ) -> Result<(Stamp, io::Result<()>), DownloadError> {
        let stage = &mut self.stage;
        let target = job.info.filename;
        job.commit(|| {
            if !stage.dir.current(&job.permit.paths)?
                || stage.dir.lookup(target)? != job.previous
                || stage.dir.lookup(&stage.name)? != Some(self.verified)
            {
                return Err(DownloadError::Stale);
            }
            Ok(stage.dir.replace(&stage.name, target)?)
        })?;
        stage.published = true;
        // A directory sync error must be reported but cannot undo the rename.
        #[cfg(unix)]
        let durable = stage.dir.sync();
        #[cfg(windows)]
        let durable = Ok(());
        // Rename can change ctime. Keep the post-publication identity for Delete.
        let installed = stamp(&self.file)?;
        if installed.length != self.verified.length
            || installed.modified != self.verified.modified
            || stage.dir.lookup(target)? != Some(installed)
        {
            return Err(DownloadError::Stale);
        }
        Ok((installed, durable))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.published
            && matches!(self.dir.lookup(&self.name), Ok(Some(s)) if s.identity == self.identity)
        {
            let _ = self.dir.unlink(&self.name);
        }
    }
}

pub(super) fn delete(job: &super::Job, prior: Stamp) -> Result<(), DownloadError> {
    let dir = existing(Directory::open(&job.permit.paths, false))?;
    job.commit(|| {
        if !dir.current(&job.permit.paths)? || dir.lookup(job.info.filename)? != Some(prior) {
            return Err(DownloadError::Stale);
        }
        Ok(dir.unlink(job.info.filename)?)
    })?;
    #[cfg(unix)]
    dir.sync()?;
    Ok(())
}
