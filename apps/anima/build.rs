// SPDX-License-Identifier: MIT

use std::{env, fs, path::PathBuf, process::Command};

fn needs_resources(os: &str, abi: &str) -> bool {
    os == "windows" && abi == "msvc"
}

fn resource_string(value: &str) -> String {
    let mut quoted = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write;
                write!(quoted, "\\x{:04x}", c as u32).expect("write string");
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn numeric_version(version: &str) -> [u16; 4] {
    let release = version.split(['-', '+']).next().unwrap_or("");
    let mut result = [0; 4];
    let mut count = 0;
    for component in release.split('.') {
        if count == result.len() || !component.bytes().all(|c| c.is_ascii_digit()) {
            return [0; 4];
        }
        let Ok(value) = component.parse() else {
            return [0; 4];
        };
        result[count] = value;
        count += 1;
    }
    if count < 3 { [0; 4] } else { result }
}

fn main() {
    // Do not synthesize stamps: option_env! in the app must see exactly what
    // the caller supplied, including an absent stamp for an unstamped build.
    for key in ["VERSION", "BRANCH", "COMMIT", "BUILT_ON", "RC"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    println!("cargo:rerun-if-changed=windows/anima.rc");
    println!("cargo:rerun-if-changed=windows/app.manifest");
    if !needs_resources(
        &env::var("CARGO_CFG_TARGET_OS").unwrap_or_default(),
        &env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default(),
    ) {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let resources =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"))
            .join("windows");
    let version = env::var("VERSION").ok();
    let numbers = numeric_version(version.as_deref().unwrap_or(""));
    let mut header = format!(
        "// Generated build inputs; no repository or network metadata lookup.\n#define ANIMA_VERSION_NUMBER {},{},{},{}\n",
        numbers[0], numbers[1], numbers[2], numbers[3]
    );
    for key in ["VERSION", "BRANCH", "COMMIT", "BUILT_ON"] {
        let value = env::var(key).unwrap_or_else(|_| "unstamped".into());
        header.push_str(&format!(
            "#define ANIMA_{key} {}\n",
            resource_string(&value)
        ));
    }
    fs::write(out.join("anima-build.h"), header).expect("write Windows build metadata");
    let resource = out.join("anima.res");
    let compiler = env::var_os("RC").unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(compiler)
        .current_dir(resources)
        .arg("/nologo")
        .arg("/c65001")
        .arg("/I").arg(&out)
        .arg("/fo").arg(&resource)
        .arg("anima.rc")
        .status()
        .expect("Windows MSVC resource compiler unavailable; use an MSVC Developer shell or set RC to its executable path");
    assert!(
        status.success(),
        "Windows MSVC resource compilation failed: {status}"
    );
    println!("cargo:rustc-link-arg-bin=anima={}", resource.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_cannot_inject_resource_statements() {
        assert_eq!(
            resource_string("release\"\\\nEND\r\n"),
            "\"release\\\"\\\\\\nEND\\r\\n\""
        );
        assert_eq!(
            resource_string("冬 / feature & fix"),
            "\"冬 / feature & fix\""
        );
    }

    #[test]
    fn numeric_resource_version_uses_real_components_only() {
        assert_eq!(numeric_version("2.14.3-preview.7"), [2, 14, 3, 0]);
        assert_eq!(numeric_version("2.14.3.65535+build.42"), [2, 14, 3, 65535]);
        for invalid in ["unstamped", "70000.2.3", "1.2", "1..3", "1.2.3.4.5"] {
            assert_eq!(
                numeric_version(invalid),
                [0; 4],
                "invalid PE version: {invalid}"
            );
        }
    }

    #[test]
    fn resource_compiler_is_selected_by_target_not_build_host() {
        assert!(needs_resources("windows", "msvc"));
        assert!(!needs_resources("linux", "gnu"));
        assert!(!needs_resources("windows", "gnu"));
        assert!(!needs_resources("macos", ""));
    }
}
