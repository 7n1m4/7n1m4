// SPDX-License-Identifier: MIT
//! Register one HKCU Run value. Never edit StartupApproved, machine policy,
//! the enclosing key or another application's value.

use std::path::Path;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
// Run/RunOnce is limited to 260 characters. Include the REG_SZ terminator.
const MAX_UNITS: usize = 260;

pub(super) struct Registration(Vec<u16>);

impl Registration {
    pub(super) fn desktop(executable: &Path, profile: &Path) -> Option<Self> {
        let executable = drive_path(executable.to_str()?)?;
        let profile = drive_path(profile.to_str()?)?;
        if !executable.rsplit_once('.')?.1.eq_ignore_ascii_case("exe") {
            return None;
        }
        // Not a shell command. In Windows argv parsing each backslash before
        // a closing quote must be doubled. drive_path excludes embedded quotes.
        let end = if profile.ends_with('\\') {
            "\\\"\0"
        } else {
            "\"\0"
        };
        let command: Vec<_> = ["\"", executable, "\" --profile \"", profile, end]
            .into_iter()
            .flat_map(str::encode_utf16)
            .take(MAX_UNITS + 1)
            .collect();
        (command.len() <= MAX_UNITS).then_some(Self(command))
    }

    fn owns(&self, is_reg_sz: bool, buffer: &[u16], bytes: u32) -> bool {
        is_reg_sz
            && bytes as usize == std::mem::size_of_val(self.0.as_slice())
            && buffer.starts_with(&self.0)
    }
}

// canonicalize() commonly returns a verbatim drive path. Use normal DOS
// syntax only when dropping the prefix cannot change the target. Do not pass
// device paths, alternate streams or environment substitutions to Explorer.
fn drive_path(path: &str) -> Option<&str> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let bytes = path.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() || bytes.get(1..3)? != b":\\" {
        return None;
    }
    let tail = path[3..].strip_suffix('\\').unwrap_or(&path[3..]);
    for component in tail.split('\\') {
        if component.is_empty()
            || component.ends_with([' ', '.'])
            || component.contains(['"', '%', '<', '>', ':', '/', '|', '?', '*'])
            || component.contains(char::is_control)
        {
            return None;
        }
        let stem = component.split('.').next()?.trim_end_matches(' ');
        if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
            .iter()
            .any(|name| stem.eq_ignore_ascii_case(name))
        {
            return None;
        }
        if let Some((prefix, number)) = stem.split_at_checked(3) {
            if (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            {
                return None;
            }
        }
    }
    Some(path)
}

// Verify the actual handles, not merely the subkey requested. A registry
// symbolic link in *any* component can redirect an open outside this hive.
fn is_user_run_key(user: &[u16], run: &[u16]) -> bool {
    fn ascii_eq(wide: &[u16], text: &str) -> bool {
        wide.len() == text.len()
            && wide.iter().zip(text.bytes()).all(|(&unit, byte)| {
                u8::try_from(unit).is_ok_and(|ch| ch.eq_ignore_ascii_case(&byte))
            })
    }
    const USER: &str = r"\REGISTRY\USER\S-1-";
    // RegOpenCurrentUser can return the default profile when no user hive
    // is loaded. Never treat that fallback as the logged-in user's key.
    user.len() > USER.len()
        && ascii_eq(&user[..USER.len()], USER)
        && user[USER.len()..]
            .iter()
            .all(|&unit| u8::try_from(unit).is_ok_and(|ch| ch.is_ascii_digit() || ch == b'-'))
        && run.strip_prefix(user).is_some_and(|suffix| {
            suffix.first() == Some(&u16::from(b'\\')) && ascii_eq(&suffix[1..], RUN_KEY)
        })
}

#[cfg(windows)]
mod native {
    use std::mem::{size_of, size_of_val};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};

    use windows_sys::Wdk::System::Registry::{KeyNameInformation, NtQueryKey};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CommitTransaction, CreateTransaction, TRANSACTION_DO_NOT_PROMOTE,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyTransactedW, RegDeleteValueW, RegOpenCurrentUser, RegOpenKeyExW,
        RegOpenKeyTransactedW, RegQueryValueExW, RegSetValueExW, HKEY, KEY_QUERY_VALUE,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    use super::super::{LoginError, LoginState};
    use super::{is_user_run_key, Registration, MAX_UNITS, RUN_KEY};

    const VALUE: *const u16 = windows_sys::w!("Anima Preview");
    const SUBKEY: [u16; RUN_KEY.len() + 1] = {
        let mut wide = [0; RUN_KEY.len() + 1];
        let mut i = 0;
        while i < RUN_KEY.len() {
            wide[i] = RUN_KEY.as_bytes()[i] as u16;
            i += 1;
        }
        wide
    };

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: Key owns one successful non-predefined registry open.
            unsafe { RegCloseKey(self.0) };
        }
    }

    // KEY_NAME_INFORMATION is a ULONG byte count followed by non-terminated
    // WCHARs. A user SID plus our fixed Run path fits well within this bound.
    #[repr(C)]
    struct KeyName {
        bytes: u32,
        units: [u16; 256],
    }

    impl Key {
        fn name(&self) -> Result<KeyName, LoginError> {
            let mut name = KeyName {
                bytes: 0,
                units: [0; 256],
            };
            let mut written = 0;
            // SAFETY: the live handle is borrowed; this aligned output buffer
            // has exactly the layout and byte capacity passed to NtQueryKey.
            let status = unsafe {
                NtQueryKey(
                    self.0,
                    KeyNameInformation,
                    (&raw mut name).cast(),
                    size_of::<KeyName>() as u32,
                    &mut written,
                )
            };
            if status != 0
                || name.bytes as usize > size_of_val(&name.units)
                || name.bytes % 2 != 0
                || written != name.bytes + size_of::<u32>() as u32
            {
                return Err(LoginError::Failed);
            }
            Ok(name)
        }

        fn run(change: Option<(&OwnedHandle, bool)>) -> Result<Option<Self>, LoginError> {
            let mut user = null_mut();
            // SAFETY: user is writable handle storage; the handle is adopted
            // only on success. Nothing under HKLM is opened.
            if unsafe { RegOpenCurrentUser(KEY_QUERY_VALUE, &mut user) } != ERROR_SUCCESS {
                return Err(LoginError::Failed);
            }
            let user = Key(user);
            let mut run = null_mut();
            let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
            // SAFETY: all opens borrow the live HKCU handle, a terminated
            // subkey and valid output storage. Only enable can create a key,
            // and all changes use a transaction owned by the caller.
            let status = unsafe {
                match change {
                    None => RegOpenKeyExW(user.0, SUBKEY.as_ptr(), 0, KEY_QUERY_VALUE, &mut run),
                    Some((tx, false)) => RegOpenKeyTransactedW(
                        user.0,
                        SUBKEY.as_ptr(),
                        0,
                        access,
                        &mut run,
                        tx.as_raw_handle(),
                        null(),
                    ),
                    Some((tx, true)) => RegCreateKeyTransactedW(
                        user.0,
                        SUBKEY.as_ptr(),
                        0,
                        null(),
                        REG_OPTION_NON_VOLATILE,
                        access,
                        null(),
                        &mut run,
                        null_mut(),
                        tx.as_raw_handle(),
                        null(),
                    ),
                }
            };
            match status {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
                    if !matches!(change, Some((_, true))) =>
                {
                    return Ok(None);
                }
                ERROR_SUCCESS => {}
                _ => return Err(LoginError::Failed),
            }
            let run = Key(run);
            let root = user.name()?;
            let target = run.name()?;
            if !is_user_run_key(
                &root.units[..root.bytes as usize / 2],
                &target.units[..target.bytes as usize / 2],
            ) {
                return Err(LoginError::Conflict);
            }
            Ok(Some(run))
        }
    }

    impl Registration {
        fn inspect(&self, key: &Key) -> Result<LoginState, LoginError> {
            let mut data = [0_u16; MAX_UNITS];
            let mut bytes = size_of_val(&data) as u32;
            let mut kind = 0;
            // SAFETY: data is writable for bytes bytes; never interpret it as
            // a terminated string. A malformed or oversize value is foreign.
            let status = unsafe {
                RegQueryValueExW(
                    key.0,
                    VALUE,
                    null(),
                    &mut kind,
                    data.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            match status {
                ERROR_FILE_NOT_FOUND => Ok(LoginState::Disabled),
                ERROR_SUCCESS if self.owns(kind == REG_SZ, &data, bytes) => Ok(LoginState::Enabled),
                ERROR_SUCCESS | ERROR_MORE_DATA => Ok(LoginState::Conflict),
                _ => Err(LoginError::Failed),
            }
        }

        pub(in crate::login) fn state(&self) -> Result<LoginState, LoginError> {
            match Key::run(None) {
                Ok(None) => Ok(LoginState::Disabled),
                Ok(Some(key)) => self.inspect(&key),
                Err(LoginError::Conflict) => Ok(LoginState::Conflict),
                Err(error) => Err(error),
            }
        }

        pub(in crate::login) fn set_enabled(&self, enabled: bool) -> Result<(), LoginError> {
            // SAFETY: default non-inheritable security, local-only transaction,
            // reserved fields zero. Closing without commit rolls back (KTM).
            let transaction = unsafe {
                CreateTransaction(
                    null_mut(),
                    null_mut(),
                    TRANSACTION_DO_NOT_PROMOTE,
                    0,
                    0,
                    5000,
                    null(),
                )
            };
            if transaction == INVALID_HANDLE_VALUE {
                return Err(LoginError::Failed);
            }
            // SAFETY: CreateTransaction returned a new CloseHandle-owned handle.
            let tx = unsafe { OwnedHandle::from_raw_handle(transaction) };
            let Some(key) = Key::run(Some((&tx, enabled)))? else {
                return Ok(()); // Missing key on disable; do not create one.
            };
            // Recheck ownership *inside* the transaction; a previous status
            // read cannot authorize overwriting or removing a new value.
            let status = match (enabled, self.inspect(&key)?) {
                (true, LoginState::Disabled) => {
                    // SAFETY: the live key is transacted; the UTF-16 command
                    // includes the final NUL and is bounded by MAX_UNITS.
                    unsafe {
                        RegSetValueExW(
                            key.0,
                            VALUE,
                            0,
                            REG_SZ,
                            self.0.as_ptr().cast(),
                            size_of_val(self.0.as_slice()) as u32,
                        )
                    }
                }
                (false, LoginState::Enabled) => {
                    // SAFETY: live transacted key and terminated value name.
                    unsafe { RegDeleteValueW(key.0, VALUE) }
                }
                (_, LoginState::Conflict) => return Err(LoginError::Conflict),
                (_, LoginState::Unavailable) => return Err(LoginError::Unavailable),
                _ => return Ok(()),
            };
            drop(key);
            // SAFETY: transaction remains owned until after commit returns.
            if status != ERROR_SUCCESS || unsafe { CommitTransaction(tx.as_raw_handle()) } == 0 {
                return Err(LoginError::Failed);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(profile: &str) -> Option<Registration> {
        Registration::desktop(
            Path::new(r"\\?\C:\Program Files\Anima\anima.exe"),
            Path::new(profile),
        )
    }

    #[test]
    fn run_quotes_the_profile_and_counts_utf16_not_utf8_or_scalars() {
        let entry = registration(r"\\?\D:\Users\雪 & (company)\").unwrap();
        assert_eq!(
            String::from_utf16(&entry.0).unwrap(),
            "\"C:\\Program Files\\Anima\\anima.exe\" --profile \"D:\\Users\\雪 & (company)\\\\\"\0"
        );
        let base = registration(r"C:\x").unwrap().0.len() - 1;
        let profile = format!(r"C:\{}𠀀", "a".repeat(MAX_UNITS - base - 2));
        assert_eq!(registration(&profile).unwrap().0.len(), MAX_UNITS);
        assert!(registration(&format!("{profile}a")).is_none());
    }

    #[test]
    fn run_refuses_commands_that_could_resolve_another_target() {
        for path in [
            r"D:profile",
            r"\\server\share\profile",
            r"\\?\UNC\server\share\profile",
            r"\\.\pipe\name",
            r"C:\%TEMP%",
            r"D:\file:stream",
            r"D:\..\profile",
            r"D:\CON.txt",
            r"D:\com²",
            r"D:\name. ",
            r"D:\a\\b",
            "C:\\a\" --other",
            "C:\\a\0b",
            "D:\\a\nb",
        ] {
            assert!(registration(path).is_none(), "{path:?}");
        }
        assert!(Registration::desktop(Path::new(r"C:\open.cmd"), Path::new(r"C:\x")).is_none());
    }

    #[test]
    fn run_only_owns_exact_typed_bytes_including_the_terminator() {
        let entry = registration(r"D:\profile").unwrap();
        let foreign = registration(r"D:\another").unwrap();
        let bytes = (entry.0.len() * 2) as u32;
        assert!(entry.owns(true, &entry.0, bytes));
        assert!(!entry.owns(false, &entry.0, bytes));
        assert!(!entry.owns(true, &foreign.0, bytes));
        assert!(!entry.owns(true, &entry.0, bytes - 2));
        assert!(!entry.owns(true, &entry.0, bytes - 1));
        assert!(!entry.owns(true, &entry.0, bytes + 2));
        let mut edited = entry.0.clone();
        *edited.last_mut().unwrap() = b'!' as u16;
        assert!(!entry.owns(true, &edited, bytes));
    }

    #[test]
    fn run_rejects_registry_links_to_another_user_or_location() {
        let wide = |path: &str| path.encode_utf16().collect::<Vec<u16>>();
        let user = r"\REGISTRY\USER\S-1-5-21-135-456-123-1000";
        let run = |root: &str| wide(&format!(r"{root}\{RUN_KEY}"));
        assert!(is_user_run_key(&wide(user), &run(user)));
        for other in [
            r"\REGISTRY\MACHINE",
            r"\REGISTRY\USER\.DEFAULT",
            r"\REGISTRY\USER\S-1-5-21-135-456-123-1001",
        ] {
            assert!(!is_user_run_key(&wide(user), &run(other)));
        }
        assert!(!is_user_run_key(
            &wide(user),
            &wide(&format!(r"{user}\Elsewhere"))
        ));
        let default = r"\REGISTRY\USER\.DEFAULT";
        assert!(!is_user_run_key(&wide(default), &run(default)));
    }
}
