// SPDX-License-Identifier: MIT
//! Per-user registration for the next graphical login. Writing the plist does
//! not load a job, grant background permission or restart a running app.

use std::path::Path;

const LABEL: &str = "com.example.animaControl.preview.login";

fn plist(executable: &Path, profile: &Path) -> Option<Vec<u8>> {
    // launchd.plist(5): absent Program, argv[0] is the executable. Each path
    // is XML character data in its own argument, never shell syntax.
    fn argument(xml: &mut String, path: &Path) -> Option<()> {
        let path = path.to_str()?;
        if !path.starts_with('/') {
            return None;
        }
        xml.push_str("<string>");
        for ch in path.chars() {
            match ch {
                '&' => xml.push_str("&amp;"),
                '<' => xml.push_str("&lt;"),
                '>' => xml.push_str("&gt;"),
                '\u{fffe}' | '\u{ffff}' => return None,
                ch if ch.is_control() => return None,
                ch => xml.push(ch),
            }
        }
        xml.push_str("</string>\n");
        Some(())
    }

    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
<key>Label</key><string>{LABEL}</string>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>RunAtLoad</key><true/>
<key>ProgramArguments</key>
<array>
"#
    );
    argument(&mut xml, executable)?;
    xml.push_str("<string>--profile</string>\n");
    argument(&mut xml, profile)?;
    xml.push_str("</array>\n</dict>\n</plist>\n");
    Some(xml.into_bytes())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct Registration(super::FileRegistration);

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Registration {
    #[cfg(target_os = "macos")]
    pub(super) fn desktop(executable: &Path, profile: &Path) -> Option<Self> {
        let uid = rustix::process::geteuid();
        if uid.is_root()
            || uid != rustix::process::getuid()
            || std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
        {
            return None;
        }
        Self::in_home(&dirs::home_dir()?, executable, profile)
    }

    fn in_home(home: &Path, executable: &Path, profile: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;

        // Never manufacture a Library tree under a missing/redirected home.
        // The shared file backend also walks the path no-follow on every use.
        let library = home.join("Library");
        for dir in [home, library.as_path()] {
            let metadata = dir.symlink_metadata().ok()?;
            if !metadata.is_dir()
                || metadata.uid() != rustix::process::geteuid().as_raw()
                || metadata.mode() & 0o022 != 0
            {
                return None;
            }
        }
        let path = library.join("LaunchAgents").join(format!("{LABEL}.plist"));
        super::FileRegistration::new(path, plist(executable, profile)?).map(Self)
    }

    pub(super) fn state(&self) -> Result<super::LoginState, super::LoginError> {
        self.0.state()
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<(), super::LoginError> {
        self.0.set_enabled(enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_agent_keeps_metacharacters_inside_two_literal_paths() {
        let xml = String::from_utf8(
            plist(
                Path::new("/Applications/A & B.app/Contents/MacOS/anima"),
                Path::new("/Users/me/雪 <tag> &amp; \"$(open)\""),
            )
            .unwrap(),
        )
        .unwrap();
        let arguments = xml
            .split_once("<array>\n")
            .unwrap()
            .1
            .split_once("</array>")
            .unwrap()
            .0;
        assert_eq!(
            arguments,
            "<string>/Applications/A &amp; B.app/Contents/MacOS/anima</string>\n\
             <string>--profile</string>\n\
             <string>/Users/me/雪 &lt;tag&gt; &amp;amp; \"$(open)\"</string>\n"
        );
        assert!(xml.contains("<key>RunAtLoad</key><true/>"));
        assert!(xml.contains("<key>LimitLoadToSessionType</key><string>Aqua</string>"));
        assert!(!xml.contains("KeepAlive"));
        for invalid in ["relative", "/bad\rpath", "/bad\0path", "/bad\u{ffff}"] {
            assert!(plist(Path::new("/anima"), Path::new(invalid)).is_none());
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn launch_agent_refuses_redirected_library_and_preserves_another_profile() {
        use super::super::{LoginError, LoginState};
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let scratch = tempfile::tempdir().unwrap();
        let home = scratch.path().canonicalize().unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        let library = home.join("Library");
        symlink(&home, &library).unwrap();
        let registration = |profile: &str| {
            Registration::in_home(&home, Path::new("/Applications/anima"), Path::new(profile))
        };
        assert!(registration("/first").is_none());
        fs::remove_file(&library).unwrap();
        fs::create_dir(&library).unwrap();
        fs::set_permissions(&library, fs::Permissions::from_mode(0o700)).unwrap();
        let first = registration("/first").unwrap();
        let other = registration("/second").unwrap();
        let agents = library.join("LaunchAgents");
        let path = agents.join("com.example.animaControl.preview.login.plist");
        assert!(matches!(first.state(), Ok(LoginState::Disabled)));
        assert!(!agents.exists());
        first.set_enabled(true).unwrap();
        let saved = fs::read(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(matches!(other.state(), Ok(LoginState::Conflict)));
        for enabled in [true, false] {
            assert!(matches!(
                other.set_enabled(enabled),
                Err(LoginError::Conflict)
            ));
            assert_eq!(fs::read(&path).unwrap(), saved);
        }
        first.set_enabled(false).unwrap();
        assert!(!path.exists());
    }
}
