// SPDX-License-Identifier: MIT

use std::time::UNIX_EPOCH;

use anima_runtime::profile::ProfileHealth;
use rune::{El, col};

use crate::{Screen, State, theme};

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Checking,
    Report(String),
    Failed,
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    status: Status,
}

fn active(s: &State) -> bool {
    s.interactive()
        && s.screen == Screen::About
        && matches!(s.settings.about, super::AboutPage::Overview)
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.health;
    editor.request = editor.request.wrapping_add(1);
    editor.status = Status::Idle;
}

pub(super) fn check(s: &mut State) {
    if !active(s) || matches!(s.settings.health.status, Status::Checking) {
        return;
    }
    let editor = &mut s.settings.health;
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    editor.status = Status::Checking;
    s.task_with_tx(
        |handle| async move { handle.profile_health().await },
        move |s, result, tx| {
            // Leaving for Notices and returning can keep the same screen and runtime.
            if !active(s) || s.settings.health.request != request {
                return;
            }
            let (status, key) = match result {
                Ok(snapshot) => (Status::Report(report(snapshot)), "about-health-result"),
                Err(_) => (Status::Failed, "about-health-error"),
            };
            s.settings.health.status = status;
            tx.scroll_into_view(key);
        },
    );
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    matches!(s.settings.health.status, Status::Report(_))
}

fn report(snapshot: ProfileHealth) -> String {
    let bound = |count| {
        if count == ProfileHealth::COUNT_LIMIT {
            "≥"
        } else {
            ""
        }
    };
    let seconds = match snapshot.checked_at.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs() as i64,
        Err(error) => -(error.duration().as_secs_f64().ceil() as i64),
    }
    .rem_euclid(86_400);
    format!(
        "Local profile readable\nAnima package: {}\nSessions: {}{}\nMessages: {}{}\n\
         Checked at: {:02}:{:02}:{:02} UTC\nProfile uptime: {:.3} s",
        env!("CARGO_PKG_VERSION"),
        bound(snapshot.sessions),
        snapshot.sessions,
        bound(snapshot.messages),
        snapshot.messages,
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        snapshot.uptime.as_secs_f64(),
    )
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let status = &s.settings.health.status;
    let card = col()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(t.surface)
        .child(theme::title(t, "Local profile"))
        .child(theme::hint(
            t,
            "Read chat counts on this device. Nothing is sent to a provider.",
        ))
        .child(
            theme::button(t, "about-health-check", "Check local profile", check)
                .w_full()
                .disabled(matches!(status, Status::Checking)),
        );
    let feedback = match status {
        Status::Idle => return card,
        Status::Checking => theme::hint(t, "Checking local chat counts…")
            .key("about-health-checking")
            .role("status"),
        Status::Report(text) => theme::hint(t, text)
            .key("about-health-result")
            .role("status"),
        Status::Failed => theme::hint(t, "Could not read local chat counts. Try again.")
            .key("about-health-error")
            .role("alert")
            .color(t.danger),
    };
    card.child(feedback.w_full().wrap_anywhere())
}
