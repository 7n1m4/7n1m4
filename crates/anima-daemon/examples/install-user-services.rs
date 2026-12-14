// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(not(target_os = "linux"))]
fn main() -> Result<(), &'static str> {
    Err("User service installation requires Linux")
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::env;
    use std::fs::{self, File};
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{self, Command};

    fn env_path(key: &str) -> Option<PathBuf> {
        env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn find_daemon(dir: &Path) -> io::Result<PathBuf> {
        let artifact = env::var("ANIMA_ARTIFACT")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "linux-x64".into());
        let suffix = format!("-{artifact}-anima-daemon");
        let mut first = None;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let bytes = name.as_encoded_bytes();
            if !bytes.starts_with(b".") && bytes.ends_with(suffix.as_bytes()) {
                let path = entry.path();
                if path.is_file() && first.as_ref().is_none_or(|old| path < *old) {
                    first = Some(path);
                }
            }
        }
        let path = first.unwrap_or_else(|| dir.join("anima-daemon"));
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Missing anima-daemon or *{suffix} under {}", dir.display()),
            ));
        }
        Ok(path)
    }

    // Replace the executable atomically so upgrades work while it is running.
    fn install(src: &Path, dir: &Path, name: &str, mode: u32) -> io::Result<()> {
        let mut input = File::open(src)?;
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{name}.{}", process::id()));
        let mut output = File::create_new(&tmp)?;
        let result = (|| {
            io::copy(&mut input, &mut output)?;
            output.set_permissions(fs::Permissions::from_mode(mode))?;
            fs::rename(&tmp, dir.join(name))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = env_path("ANIMA_BIN_DIR").unwrap_or_else(|| root.join("dist-daemon"));
    let daemon = find_daemon(&source)?;
    let home = env_path("HOME").ok_or("HOME is unset")?;
    let bin = env_path("ANIMA_USER_BIN").unwrap_or_else(|| home.join(".local/bin"));
    let systemd = env_path("ANIMA_SYSTEMD_USER_DIR").unwrap_or_else(|| {
        env_path("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("systemd/user")
    });
    let dbus = env_path("ANIMA_DBUS_SERVICES_DIR").unwrap_or_else(|| {
        env_path("XDG_DATA_HOME")
            .unwrap_or_else(|| home.join(".local/share"))
            .join("dbus-1/services")
    });

    install(&daemon, &bin, "anima-daemon", 0o755)?;
    install(
        &root.join("packaging/systemd/airi-daemon.service"),
        &systemd,
        "anima-daemon.service",
        0o644,
    )?;
    let activation = "org.moeru.airi.Daemon1.service";
    install(
        &root.join("packaging/dbus").join(activation),
        &dbus,
        activation,
        0o644,
    )?;
    println!("Installed daemon, systemd unit, and D-Bus activation");
    match Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
    {
        Ok(status) if status.success() => {
            println!("Run: systemctl --user enable --now anima-daemon.service");
        }
        Ok(status) => return Err(format!("systemctl --user daemon-reload failed: {status}").into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
