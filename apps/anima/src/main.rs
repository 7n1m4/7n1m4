// SPDX-License-Identifier: MIT
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    match anima_app::start() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Anima: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
