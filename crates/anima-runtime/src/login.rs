// SPDX-License-Identifier: MIT

//! Explicit desktop login registration. The current user's entry is the only
//! source of truth. A legacy General preference or a restored vault cannot
//! authorize a change, and no second copy of the OS state is persisted.

use std::path::Path;

use crate::{ProfilePaths, RuntimeError, RuntimeHandle};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "linux")]
use linux::Registration;
#[cfg(target_os = "macos")]
use macos::Registration;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix::FileRegistration;
#[cfg(windows)]
use windows::Registration;

/// What this host can establish about its own launch-at-login entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginState {
    /// The host did not grant desktop access or cannot safely register this launch.
    Unavailable,
    /// No entry exists at the application's registration location.
    Disabled,
    /// The entry matches this executable and this exact profile.
    Enabled,
    /// Another profile, edited entry or unsafe object occupies the location.
    Conflict,
}

/// Registration failures contain neither filesystem paths nor command lines.
#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    /// This host or launch cannot use the desktop login service.
    #[error("Launch at login is unavailable for this application or profile.")]
    Unavailable,
    /// The existing registration is not this application's to change.
    #[error("Another or modified login entry must be resolved in your desktop settings.")]
    Conflict,
    /// The operating system could not read, update or confirm the entry.
    #[error("Could not confirm launch at login. Check your desktop settings and retry.")]
    Failed,
    /// The profile was closed or its worker failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Host authority for one launch. Default runtimes, previews and offscreen
/// scenes do not discover or access desktop settings.
#[derive(Default)]
pub struct LoginRegistration {
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    entry: Option<(ProfilePaths, Registration)>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn safe_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && path
            .to_str()
            .is_some_and(|value| !value.contains(char::is_control))
}

impl LoginRegistration {
    /// Bind the native desktop entry point to its explicit `--profile` root and
    /// the running executable. Call on the host's profile-opening worker. This
    /// does not create a login entry or apply any saved preference.
    pub fn desktop(profile_root: &Path) -> Self {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            Self::bind(profile_root, Registration::desktop)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = profile_root;
            Self::default()
        }
    }

    /// Use a private XDG tree strictly inside this disposable profile. This
    /// exercises the native file operations without consulting user settings.
    #[cfg(target_os = "linux")]
    pub fn isolated(profile_root: &Path, config_home: &Path) -> Self {
        Self::bind(profile_root, |executable, profile| {
            if !config_home.starts_with(profile) || config_home == profile {
                return None;
            }
            Registration::in_directory(executable, profile, config_home)
        })
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn bind(root: &Path, make: impl FnOnce(&Path, &Path) -> Option<Registration>) -> Self {
        let entry = (|| {
            if !safe_path(root) {
                return None;
            }
            let paths = ProfilePaths::preview(root).ok()?;
            let profile = paths.data.parent()?;
            let executable = std::env::current_exe().ok()?;
            if !std::fs::symlink_metadata(&executable).ok()?.is_file() {
                return None;
            }
            let executable = executable.canonicalize().ok()?;
            if !safe_path(&executable) || !safe_path(profile) {
                return None;
            }
            let registration = make(&executable, profile)?;
            Some((paths, registration))
        })();
        Self { entry }
    }

    fn access(&self, paths: &ProfilePaths, change: Option<bool>) -> Result<LoginState, LoginError> {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if let Some((bound, entry)) = &self.entry {
            if bound.data == paths.data
                && bound.support == paths.support
                && bound.cache == paths.cache
            {
                let current = entry.state()?;
                let Some(enabled) = change else {
                    return Ok(current);
                };
                let wanted = if enabled {
                    LoginState::Enabled
                } else {
                    LoginState::Disabled
                };
                match current {
                    LoginState::Conflict => return Err(LoginError::Conflict),
                    LoginState::Unavailable => return Err(LoginError::Unavailable),
                    state if state == wanted => return Ok(state),
                    _ => entry.set_enabled(enabled)?,
                }
                return match entry.state()? {
                    state if state == wanted => Ok(state),
                    LoginState::Conflict => Err(LoginError::Conflict),
                    _ => Err(LoginError::Failed),
                };
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let _ = paths;
        if change.is_some() {
            Err(LoginError::Unavailable)
        } else {
            Ok(LoginState::Unavailable)
        }
    }
}

impl RuntimeHandle {
    /// Inspect the desktop entry without creating files. Serialize reads with
    /// changes so another view cannot observe an in-progress removal.
    pub async fn login_state(&self) -> Result<LoginState, LoginError> {
        self.write(|services| services.login.access(&services.paths, None))
            .await
    }

    /// Apply an explicit user choice and verify the resulting OS registration.
    /// An error is not a receipt: refresh the state before offering another change.
    pub async fn set_login_enabled(&self, enabled: bool) -> Result<LoginState, LoginError> {
        self.write(move |services| services.login.access(&services.paths, Some(enabled)))
            .await
    }
}
