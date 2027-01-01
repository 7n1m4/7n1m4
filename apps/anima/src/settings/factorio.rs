// SPDX-License-Identifier: MIT

//! Saved Factorio connection details and an explicit reachability check.
//!
//! Nothing dials on open, refresh or save: the check runs only when pressed.

use anima_core::settings::FactorioSettings;
use anima_runtime::factorio::Endpoint;
use anima_runtime::settings::SettingsError;
use rune::{El, TextEdit, col, row};

use crate::{State, theme};

const CHANGED: &str = "Factorio settings changed elsewhere. Reload before saving.";
const FAILED_AWAY: &str = "Could not save Factorio settings. Open Factorio to retry.";
const INVALID_PORT: &str =
    "Server port must be a whole number between 1 and 65535, or blank to leave it unset.";
const INVALID_HOST: &str = "Server address must be a host name or IP address, without a port.";
const MISSING_ENDPOINT: &str = "Set a server address and port before checking.";

// A pasted "+1" or "1e3" is not a port, even where an integer parser accepts it.
fn parse_port(text: &str) -> Result<u16, ()> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse::<u16>().map_err(|_| ())
    } else {
        Err(())
    }
}

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Unloaded,
    Editing,
    Saving,
    SavingAway,
    Saved,
    SaveFailed,
}

/// Only an explicit check sets anything but `Unchecked`.
#[derive(Default, PartialEq)]
enum Reach {
    #[default]
    Unchecked,
    Checking,
    Reachable,
    Failed,
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    loaded: Option<FactorioSettings>,
    load_error: Option<&'static str>,
    enabled: bool,
    address: TextEdit,
    port: TextEdit,
    username: TextEdit,
    reach: Reach,
    reach_request: u64,
    status: Status,
}

impl Editor {
    fn saving(&self) -> bool {
        matches!(self.status, Status::Saving | Status::SavingAway)
    }

    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            // Retire any in-flight check before the editor is rebuilt.
            reach_request: self.reach_request.wrapping_add(1),
            ..Default::default()
        };
    }

    fn editable(&self) -> bool {
        self.loaded.is_some() && self.load_error.is_none() && !self.saving()
    }

    fn submitted(&self) -> Result<FactorioSettings, ()> {
        let address = self.address.text.trim().to_owned();
        if !address.is_empty() && !Endpoint::valid_host(&address) {
            return Err(());
        }
        let port = match self.port.text.trim() {
            "" => 0,
            text => parse_port(text)?,
        };
        Ok(FactorioSettings {
            enabled: self.enabled,
            server_address: address,
            server_port: port,
            username: self.username.text.trim().to_owned(),
        })
    }

    fn port_error(&self) -> bool {
        let text = self.port.text.trim();
        !text.is_empty() && parse_port(text).is_err()
    }

    fn host_error(&self) -> bool {
        let text = self.address.text.trim();
        !text.is_empty() && !Endpoint::valid_host(text)
    }

    fn endpoint(&self) -> Result<Endpoint, ()> {
        let draft = self.submitted()?;
        Endpoint::parse(&draft.server_address, draft.server_port).map_err(|_| ())
    }

    fn edited(&self) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|saved| self.submitted().is_ok_and(|draft| draft != *saved))
    }

    fn can_save(&self) -> bool {
        self.editable() && self.edited() && self.submitted().is_ok()
    }

    fn can_check(&self) -> bool {
        self.editable() && self.endpoint().is_ok() && self.reach != Reach::Checking
    }

    /// An edit changes the endpoint, so a previous result no longer describes it.
    fn forget_reach(&mut self) {
        if self.reach != Reach::Unchecked {
            self.reach_request = self.reach_request.wrapping_add(1);
            self.reach = Reach::Unchecked;
        }
    }

    fn apply(&mut self, next: FactorioSettings) {
        if self.edited() || self.status == Status::SaveFailed {
            // A refreshed row must never lend its values to an older draft.
            self.load_error = (self.loaded.as_ref() != Some(&next)).then_some(CHANGED);
            return;
        }
        self.load_error = None;
        if self.loaded.as_ref() == Some(&next) {
            return;
        }
        if self.status != Status::Saved {
            self.status = Status::Editing;
        }
        self.enabled = next.enabled;
        self.address.replace_text(next.server_address.clone());
        self.port
            .replace_text(if next.server_port == 0 {
                String::new()
            } else {
                next.server_port.to_string()
            });
        self.username.replace_text(next.username.clone());
        self.loaded = Some(next);
        self.forget_reach();
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.factorio.saving()
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings.factorio.status == Status::SaveFailed
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    s.settings.factorio.loaded.is_some()
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(FAILED_AWAY) {
        s.notice = None;
    }
    if saving(s) {
        s.settings.factorio.status = Status::Saving;
    } else {
        refresh(s);
    }
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.factorio;
    if editor.saving() {
        editor.status = Status::SavingAway;
    } else {
        editor.clear();
    }
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.factorio;
    if editor.saving() {
        // Every active Save settles with a fresh read, including rejected writes.
        return;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { handle.saved_settings::<FactorioSettings>().await },
        move |s, result| {
            let editor = &mut s.settings.factorio;
            if editor.request != request {
                return;
            }
            match result {
                Ok(Some(saved)) => editor.apply(saved),
                Ok(None) => editor.apply(FactorioSettings::default()),
                Err(SettingsError::Invalid) => {
                    editor.load_error =
                        Some("The saved Factorio settings have an unsupported format.");
                }
                Err(_) => editor.load_error = Some("Could not load Factorio settings."),
            }
        },
    );
}

fn save(s: &mut State) {
    let editor = &mut s.settings.factorio;
    if !editor.can_save() {
        return;
    }
    let Ok(draft) = editor.submitted() else {
        return;
    };
    editor.request = editor.request.wrapping_add(1);
    editor.status = Status::Saving;
    s.task(
        move |handle| async move {
            handle
                .update::<FactorioSettings>(move |saved| *saved = draft.clone())
                .await
        },
        |s, result| {
            let editor = &mut s.settings.factorio;
            let away = editor.status == Status::SavingAway;
            match result {
                Ok(saved) => {
                    editor.clear();
                    if !away {
                        editor.apply(saved);
                        editor.status = Status::Saved;
                    }
                }
                Err(error) => {
                    editor.status = Status::SaveFailed;
                    if matches!(error, SettingsError::Invalid) {
                        editor.load_error = Some(CHANGED);
                    }
                    if away && s.interactive() {
                        s.notice = Some(FAILED_AWAY.into());
                    }
                }
            }
            if !away {
                refresh(s);
            }
        },
    );
}

fn check(s: &mut State) {
    let editor = &mut s.settings.factorio;
    if !editor.can_check() {
        return;
    }
    let Ok(endpoint) = editor.endpoint() else {
        return;
    };
    editor.reach_request = editor.reach_request.wrapping_add(1);
    let request = editor.reach_request;
    editor.reach = Reach::Checking;
    s.task(
        move |handle| async move {
            handle
                .check_factorio_reachability(endpoint.host, endpoint.port)
                .await
        },
        move |s, result| {
            let editor = &mut s.settings.factorio;
            if editor.reach_request != request {
                return;
            }
            // A malformed endpoint cannot reach here: can_check validates first.
            editor.reach = match result {
                Ok(true) => Reach::Reachable,
                _ => Reach::Failed,
            };
        },
    );
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.factorio;
    let mut body = col().key("factorio-editor").w_full().gap(12.0)
        .child(theme::title(t, "Factorio"))
        .child(theme::hint(t, "These values stay on this profile. Checking reachability dials the address you enter here."));
    if let Some(error) = editor.load_error {
        let stale = error == CHANGED;
        body = body
            .child(
                theme::hint(t, error)
                    .key(if stale {
                        "factorio-stale"
                    } else {
                        "factorio-load-error"
                    })
                    .role("alert")
                    .color(t.danger),
            )
            .child(if stale {
                theme::button(t, "factorio-reload", "Discard draft and reload", |s| {
                    s.settings.factorio.clear();
                    refresh(s);
                })
            } else {
                theme::button(t, "factorio-retry", "Retry", refresh)
            });
    } else if editor.loaded.is_none() {
        return body.child(theme::hint(t, "Loading Factorio settings…").role("status"));
    }
    if editor.loaded.is_none() {
        return body;
    }
    let invalid_port = editor.port_error();
    let invalid_host = editor.host_error();
    body = body.child(
        col()
            .w_full()
            .gap(12.0)
            .disabled(editor.saving())
            .child(
                theme::button(
                    t,
                    "factorio-enabled",
                    if editor.enabled {
                        "Factorio module · On"
                    } else {
                        "Factorio module · Off"
                    },
                    |s| {
                        let editor = &mut s.settings.factorio;
                        editor.enabled = !editor.enabled;
                        editor.forget_reach();
                    },
                )
                .role("switch")
                .checked(editor.enabled),
            )
            .child(theme::id_field_changed(
                t,
                "factorio-server-address",
                "Server address (host or IP)",
                &editor.address,
                |s| &mut s.settings.factorio.address,
                |s, _| s.settings.factorio.forget_reach(),
            ))
            .child(theme::id_field_changed(
                t,
                "factorio-server-port",
                "Server port",
                &editor.port,
                |s| &mut s.settings.factorio.port,
                |s, _| s.settings.factorio.forget_reach(),
            ))
            .child(theme::id_field_changed(
                t,
                "factorio-username",
                "Username",
                &editor.username,
                |s| &mut s.settings.factorio.username,
                |s, _| s.settings.factorio.forget_reach(),
            )),
    );
    if invalid_host {
        body = body.child(
            theme::hint(t, INVALID_HOST)
                .key("factorio-address-error")
                .role("alert")
                .color(t.danger),
        );
    }
    if invalid_port {
        body = body.child(
            theme::hint(t, INVALID_PORT)
                .key("factorio-port-error")
                .role("alert")
                .color(t.danger),
        );
    }
    if !invalid_port {
        body = body.child(theme::hint(t, "Leave the port blank to mark it unset."));
    }
    if editor.load_error.is_none() && editor.status == Status::SaveFailed {
        body = body.child(
            theme::hint(
                t,
                "Could not save Factorio settings. Your edit is still here. Try saving again.",
            )
            .key("factorio-save-error")
            .role("alert")
            .color(t.danger),
        );
    } else if editor.load_error.is_none() && editor.status == Status::Saved && !editor.edited() {
        body = body.child(
            theme::hint(t, "Factorio settings saved.")
                .key("factorio-saved")
                .role("status"),
        );
    }
    body = body.child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(8.0)
            .child(
                theme::primary(
                    t,
                    "factorio-save",
                    if editor.saving() {
                        "Saving…"
                    } else {
                        "Save Factorio settings"
                    },
                    save,
                )
                .disabled(!editor.can_save()),
            )
            .child(
                theme::button(t, "factorio-check", "Check reachability", check)
                    .disabled(!editor.can_check()),
            ),
    );
    if matches!(editor.reach, Reach::Unchecked) && editor.endpoint().is_err() {
        body = body.child(
            theme::hint(t, MISSING_ENDPOINT)
                .key("factorio-check-hint")
                .role("status"),
        );
    }
    match editor.reach {
        Reach::Unchecked => body,
        Reach::Checking => body.child(
            theme::hint(t, "Checking reachability…")
                .key("factorio-reachability")
                .role("status"),
        ),
        Reach::Reachable => body.child(
            theme::hint(t, "Reachable.")
                .key("factorio-reachability")
                .role("status"),
        ),
        Reach::Failed => body.child(
            theme::hint(t, "Not reachable.")
                .key("factorio-reachability")
                .role("status"),
        ),
    }
}
