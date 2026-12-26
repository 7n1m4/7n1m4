// SPDX-License-Identifier: MIT

//! Shared XDG and LaunchAgent ownership rules. All operations after opening a
//! directory are relative to that descriptor, never a re-resolved parent path.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, PathBuf};

use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, RenameFlags};
use rustix::io::Errno;
use rustix::process::geteuid;

use super::{safe_path, LoginError, LoginState};

pub(super) struct FileRegistration {
    path: PathBuf,
    payload: Vec<u8>,
}

fn failure(error: Errno) -> LoginError {
    match error {
        Errno::EXIST | Errno::LOOP | Errno::NOTDIR | Errno::ISDIR => LoginError::Conflict,
        _ => LoginError::Failed,
    }
}

fn same_file(first: &File, second: &File) -> Result<bool, LoginError> {
    let first = fs::fstat(first).map_err(failure)?;
    let second = fs::fstat(second).map_err(failure)?;
    Ok(first.st_dev == second.st_dev && first.st_ino == second.st_ino)
}

fn writable(dir: &File) -> Result<(), LoginError> {
    if fs::fstat(dir).map_err(failure)?.st_mode & 0o200 == 0 {
        return Err(LoginError::Failed);
    }
    Ok(())
}

impl FileRegistration {
    pub(super) fn new(path: PathBuf, payload: Vec<u8>) -> Option<Self> {
        if !safe_path(&path) || path.parent()?.parent()?.parent().is_none() {
            return None;
        }
        Some(Self { path, payload })
    }

    fn directory(&self, create: bool) -> Result<Option<File>, LoginError> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
        let mut dir = File::from(fs::open("/", flags, Mode::empty()).map_err(failure)?);
        let parent = self.path.parent().ok_or(LoginError::Unavailable)?;
        let count = parent.components().count();
        for (index, part) in parent.components().enumerate().skip(1) {
            let Component::Normal(name) = part else {
                return Err(LoginError::Conflict);
            };
            let next = match fs::openat(&dir, name, flags, Mode::empty()) {
                Err(Errno::NOENT) if !create => return Ok(None),
                Err(Errno::NOENT) => {
                    writable(&dir)?;
                    match fs::mkdirat(&dir, name, Mode::RWXU) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(error) => return Err(failure(error)),
                    }
                    fs::openat(&dir, name, flags, Mode::empty())
                }
                result => result,
            };
            dir = File::from(next.map_err(failure)?);
            // Both the per-user config root (or Library) and its startup
            // directory must belong to this user, not a shared writer.
            if index + 2 >= count {
                let stat = fs::fstat(&dir).map_err(failure)?;
                if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o022 != 0 {
                    return Err(LoginError::Conflict);
                }
            }
        }
        Ok(Some(dir))
    }

    /// Pin the verified inode. Refuse links and special files before opening;
    /// even a concurrent replacement cannot make us wait on a FIFO or follow a link.
    fn owned(&self, dir: &File, name: &OsStr) -> Result<Option<File>, LoginError> {
        let stat = match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(failure(error)),
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_nlink != 1
            || stat.st_uid != geteuid().as_raw()
            || stat.st_mode & 0o7777 != 0o600
            || stat.st_size != self.payload.len() as i64
        {
            return Err(LoginError::Conflict);
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let mut file = File::from(fs::openat(dir, name, flags, Mode::empty()).map_err(failure)?);
        let opened = fs::fstat(&file).map_err(failure)?;
        if opened.st_dev != stat.st_dev || opened.st_ino != stat.st_ino {
            return Err(LoginError::Conflict);
        }
        let mut buffer = [0; 1024];
        for part in self.payload.chunks(buffer.len()) {
            file.read_exact(&mut buffer[..part.len()])
                .map_err(|_| LoginError::Failed)?;
            if &buffer[..part.len()] != part {
                return Err(LoginError::Conflict);
            }
        }
        if file
            .read(&mut buffer[..1])
            .map_err(|_| LoginError::Failed)?
            != 0
        {
            return Err(LoginError::Conflict);
        }
        Ok(Some(file))
    }

    fn inspect(&self) -> Result<LoginState, LoginError> {
        let Some(dir) = self.directory(false)? else {
            return Ok(LoginState::Disabled);
        };
        let name = self.path.file_name().ok_or(LoginError::Unavailable)?;
        Ok(if self.owned(&dir, name)?.is_some() {
            LoginState::Enabled
        } else {
            LoginState::Disabled
        })
    }

    pub(super) fn state(&self) -> Result<LoginState, LoginError> {
        match self.inspect() {
            Err(LoginError::Conflict) => Ok(LoginState::Conflict),
            state => state,
        }
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<(), LoginError> {
        let Some(dir) = self.directory(enabled)? else {
            return Ok(());
        };
        let name = self.path.file_name().ok_or(LoginError::Unavailable)?;
        let existing = self.owned(&dir, name)?;
        if existing.is_some() == enabled {
            return Ok(());
        }
        writable(&dir)?;
        // A random, non-launchable sibling keeps partial writes invisible.
        let staging = format!(".anima-login-{}", uuid::Uuid::new_v4());
        let staging = OsStr::new(&staging);
        match existing {
            None => self.publish(&dir, staging, name)?,
            Some(verified) => self.remove(&dir, staging, name, &verified)?,
        }
        fs::fsync(&dir).map_err(failure)
    }

    fn publish(&self, dir: &File, staging: &OsStr, name: &OsStr) -> Result<(), LoginError> {
        let flags =
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
        let mut file =
            File::from(fs::openat(dir, staging, flags, Mode::RUSR | Mode::WUSR).map_err(failure)?);
        let result = (|| {
            file.write_all(&self.payload)
                .and_then(|()| file.sync_all())
                .map_err(|_| LoginError::Failed)?;
            let ready = self.owned(dir, staging)?.ok_or(LoginError::Failed)?;
            if !same_file(&file, &ready)? {
                return Err(LoginError::Conflict);
            }
            fs::renameat_with(dir, staging, dir, name, RenameFlags::NOREPLACE).map_err(failure)
        })();
        if result.is_err() {
            let original = fs::fstat(&file).map_err(failure)?;
            if let Ok(left) = fs::statat(dir, staging, AtFlags::SYMLINK_NOFOLLOW) {
                if left.st_dev == original.st_dev && left.st_ino == original.st_ino {
                    fs::unlinkat(dir, staging, AtFlags::empty()).map_err(failure)?;
                }
            }
        }
        result
    }

    fn remove(
        &self,
        dir: &File,
        staging: &OsStr,
        name: &OsStr,
        verified: &File,
    ) -> Result<(), LoginError> {
        // Never unlink the public name after a check: a replacement may have
        // raced the read. Recheck the moved object and restore without clobbering.
        fs::renameat_with(dir, name, dir, staging, RenameFlags::NOREPLACE).map_err(failure)?;
        let result = (|| {
            let moved = self.owned(dir, staging)?.ok_or(LoginError::Conflict)?;
            if !same_file(verified, &moved)? {
                return Err(LoginError::Conflict);
            }
            fs::unlinkat(dir, staging, AtFlags::empty()).map_err(failure)
        })();
        if result.is_err() {
            fs::renameat_with(dir, staging, dir, name, RenameFlags::NOREPLACE).map_err(failure)?;
        }
        result
    }
}
