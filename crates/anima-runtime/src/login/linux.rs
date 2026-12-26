// SPDX-License-Identifier: MIT

use std::path::Path;

use super::{safe_path, FileRegistration, LoginError, LoginState};

pub(super) struct Registration(FileRegistration);

impl Registration {
    pub(super) fn desktop(executable: &Path, profile: &Path) -> Option<Self> {
        let uid = rustix::process::geteuid();
        if uid.is_root() || uid != rustix::process::getuid() {
            return None;
        }
        let config = match std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
            Some(directory) => directory.into(),
            None => dirs::home_dir()?.join(".config"),
        };
        Self::in_directory(executable, profile, &config)
    }

    pub(super) fn in_directory(executable: &Path, profile: &Path, config: &Path) -> Option<Self> {
        if !safe_path(config) {
            return None;
        }
        FileRegistration::new(
            config.join("autostart/anima-rune.desktop"),
            desktop_entry(executable, profile)?.into_bytes(),
        )
        .map(Self)
    }

    pub(super) fn state(&self) -> Result<LoginState, LoginError> {
        self.0.state()
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<(), LoginError> {
        self.0.set_enabled(enabled)
    }
}

fn desktop_entry(executable: &Path, profile: &Path) -> Option<String> {
    if !safe_path(executable) || !safe_path(profile) || executable.to_str()?.contains('=') {
        return None;
    }
    let mut entry = String::from("[Desktop Entry]\nType=Application\nName=Anima\nExec=");
    argument(&mut entry, executable.to_str()?);
    entry.push_str(" --profile ");
    argument(&mut entry, profile.to_str()?);
    entry.push_str("\nTerminal=false\nX-Anima-Managed=true\n");
    Some(entry)
}

// Desktop Entry §7: undoing key-file escapes precedes unquoting the Exec
// arguments. Escape both layers; a literal percent is never a field code.
fn argument(entry: &mut String, value: &str) {
    entry.push('"');
    for c in value.chars() {
        match c {
            '%' => entry.push_str("%%"),
            '\\' => entry.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                entry.push_str(r"\\");
                entry.push(c);
            }
            _ => entry.push(c),
        }
    }
    entry.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_exec_preserves_literal_arguments_and_refuses_unsafe_paths() {
        let entry = desktop_entry(
            Path::new(r#"/opt/Anima "β"\%F"#),
            Path::new(r#"/home/me/support = $name `date`; '%u'"#),
        )
        .unwrap();
        assert_eq!(
            entry.lines().find(|line| line.starts_with("Exec=")),
            Some(
                r#"Exec="/opt/Anima \\"β\\"\\\\%%F" --profile "/home/me/support = \\$name \\`date\\`; '%%u'""#
            )
        );
        let profile = Path::new("/home/me/preview");
        let executable = Path::new("/opt/anima");
        assert!(desktop_entry(Path::new("/opt/a=b"), profile).is_none());
        for invalid in [
            "relative",
            "/opt/../other",
            "/tmp/a\nHidden=true",
            "/a\rb",
            "/x\0y",
        ] {
            assert!(desktop_entry(Path::new(invalid), profile).is_none());
            assert!(desktop_entry(executable, Path::new(invalid)).is_none());
        }
        use std::os::unix::ffi::OsStrExt;
        let invalid = std::ffi::OsStr::from_bytes(b"/home/\xff");
        assert!(desktop_entry(executable, Path::new(invalid)).is_none());
    }
}
