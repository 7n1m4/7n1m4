// SPDX-License-Identifier: MIT
//! Profile-owned model transfers. A visit owns its confirmations, not the transfer.

use anima_runtime::downloads::{DownloadError, DownloadState, ModelId, ModelSnapshot};
use rune::{El, col, el, row};
use tokio::task::JoinHandle;

use super::{Step, active};
use crate::{Screen, State, settings::StagePage, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Review,
    Start,
    Decline,
    Cancel,
    Remove,
    Delete,
    Check,
}

#[derive(Default)]
struct Panel {
    observer: Option<JoinHandle<()>>,
    snapshot: Option<ModelSnapshot>,
    epoch: u64,
    confirmation: Option<Action>,
    pending: Option<(Action, u64)>,
    error: Option<DownloadError>,
    completed: bool,
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(observer) = self.observer.take() {
            observer.abort();
        }
    }
}

impl Panel {
    fn state(&self) -> DownloadState {
        self.snapshot
            .map_or(DownloadState::Checking, |snapshot| snapshot.state)
    }

    fn dismiss(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.confirmation = None;
        self.completed = false;
    }

    fn receive(&mut self, next: ModelSnapshot) -> bool {
        if let Some(previous) = self.snapshot {
            if previous.revision > next.revision || previous == next {
                return false;
            }
            if previous.revision == next.revision
                && let (
                    DownloadState::Downloading { received: before },
                    DownloadState::Downloading { received: after },
                ) = (previous.state, next.state)
            {
                // A progress update must not move a held Cancel to a different job.
                if after <= before {
                    return false;
                }
                self.snapshot = Some(next);
                return true;
            }
        }
        self.dismiss();
        self.completed = next.verified
            && next.state == DownloadState::Idle
            && self.snapshot.is_some_and(|previous| {
                matches!(previous.state, DownloadState::Downloading { .. })
            });
        self.snapshot = Some(next);
        self.error = None;
        self.pending = None;
        true
    }
}

#[derive(Default)]
pub(super) struct Panels {
    whisper: Panel,
    moondream: Panel,
}

impl Panels {
    pub(super) fn dismiss(&mut self) {
        self.whisper.dismiss();
        self.moondream.dismiss();
    }
}

fn panel(s: &State, id: ModelId) -> &Panel {
    match id {
        ModelId::Whisper => &s.setup.downloads.whisper,
        ModelId::Moondream => &s.setup.downloads.moondream,
    }
}

fn panel_mut(s: &mut State, id: ModelId) -> &mut Panel {
    match id {
        ModelId::Whisper => &mut s.setup.downloads.whisper,
        ModelId::Moondream => &mut s.setup.downloads.moondream,
    }
}

pub(crate) fn leave(s: &mut State) {
    s.setup.downloads.dismiss();
}

pub(crate) fn identity(s: &State, id: ModelId) -> u64 {
    panel(s, id).epoch
}

pub(crate) fn revision(s: &State, id: ModelId) -> Option<u64> {
    panel(s, id).snapshot.map(|snapshot| snapshot.revision)
}

/// Only file availability. Use still needs a fresh runtime check; no engine is implied.
pub(crate) fn ready(s: &State, id: ModelId) -> bool {
    let p = panel(s, id);
    p.confirmation.is_none()
        && p.pending.is_none()
        && p.snapshot.is_some_and(|snapshot| {
            snapshot.verified
                && matches!(
                    snapshot.state,
                    DownloadState::Idle | DownloadState::Cancelled | DownloadState::Failed(_)
                )
        })
}

fn percent(id: ModelId, received: u64) -> u64 {
    received * 100 / id.info().bytes
}

fn observe(s: &mut State, id: ModelId) {
    if panel(s, id).observer.is_some() {
        return;
    }
    let Some(runtime) = s.runtime_handle() else {
        return;
    };
    let app = s.app.clone();
    let observer = s.executor.spawn(async move {
        let subscription = runtime.watch_model(id).await;
        drop(runtime);
        let task = tokio::task::id();
        // The same profile can return from a failed Quit. Keep receiving its
        // updates even while the shell is closing and editor reads are paused.
        let current = move |s: &State| {
            panel(s, id)
                .observer
                .as_ref()
                .is_some_and(|job| job.id() == task)
        };
        let error = match subscription {
            Ok(mut changes) => {
                let mut last_progress = None;
                loop {
                    let snapshot = *changes.borrow_and_update();
                    let progress = match snapshot.state {
                        DownloadState::Downloading { received } => {
                            Some((snapshot.revision, percent(id, received)))
                        }
                        _ => None,
                    };
                    // Deliver every observed transition, but only one update per percent
                    // and at most one outstanding transaction, including while hidden.
                    if progress.is_none() || progress != last_progress {
                        last_progress = progress;
                        let (ack, applied) = tokio::sync::oneshot::channel();
                        app.update_if(move |s, _| {
                            if !current(s) {
                                return false;
                            }
                            let changed = panel_mut(s, id).receive(snapshot);
                            let _ = ack.send(());
                            changed
                        });
                        if applied.await.is_err() {
                            return;
                        }
                    }
                    if changes.changed().await.is_err() {
                        break DownloadError::Closed;
                    }
                }
            }
            Err(error) => error,
        };
        app.update_if(move |s, _| {
            if !current(s) {
                return false;
            }
            let p = panel_mut(s, id);
            p.observer = None;
            p.snapshot = None;
            p.pending = None;
            p.dismiss();
            p.error = Some(error);
            true
        });
    });
    let p = panel_mut(s, id);
    p.observer = Some(observer);
    p.error = None;
}

pub(crate) fn in_settings(s: &State) -> bool {
    s.interactive()
        && !s.window_hidden()
        && s.screen == Screen::Settings
        && s.settings.editing(StagePage::LocalInference)
}

fn present(s: &State, id: ModelId) -> bool {
    if s.screen == Screen::Settings {
        return in_settings(s);
    }
    match id {
        ModelId::Whisper => {
            active(s, Step::Hearing)
                && anima_runtime::onboarding::hearing_engine(
                    s.setup.draft["sttProvider"].as_str().unwrap_or_default(),
                ) == "whisper-local"
        }
        ModelId::Moondream => {
            active(s, Step::Screen)
                && s.setup.draft["screenWatcherTier"].as_str().map(str::trim) == Some("moondream")
        }
    }
}

fn act(s: &mut State, id: ModelId, epoch: u64, action: Action) {
    if !present(s, id) || identity(s, id) != epoch {
        return;
    }
    let p = panel_mut(s, id);
    if p.pending.is_some() {
        return;
    }
    if action == Action::Check {
        observe(s, id);
        return;
    }
    let Some(snapshot) = p.snapshot else {
        return;
    };
    if snapshot.state == DownloadState::Checking {
        return;
    }
    let confirmation = p.confirmation;
    p.dismiss();
    p.error = None;
    match action {
        Action::Review | Action::Remove => {
            p.confirmation = Some(if action == Action::Review {
                Action::Start
            } else {
                Action::Delete
            });
            return;
        }
        Action::Decline => return,
        Action::Start | Action::Delete if confirmation == Some(action) => {}
        Action::Cancel if matches!(snapshot.state, DownloadState::Downloading { .. }) => {}
        _ => return,
    }
    let pending = (action, p.epoch);
    let revision = snapshot.revision;
    let Some(runtime) = s.runtime_handle() else {
        return;
    };
    panel_mut(s, id).pending = Some(pending);
    let app = s.app.clone();
    s.executor.spawn(async move {
        let result = match action {
            Action::Start => runtime.start_model_download(id, revision).await,
            Action::Delete => runtime.delete_model(id, revision).await,
            Action::Cancel => runtime.cancel_model_download(id, revision),
            _ => unreachable!("only confirmed transfer commands reach the runtime"),
        };
        // Admission isn't proof of completion. Success comes from the observer.
        // Rejections need not change its snapshot; deliver them for this exact
        // command even if Keep editing has meanwhile retired the editor epoch.
        if let Err(error) = result {
            app.update_if(move |s, _| {
                let p = panel_mut(s, id);
                if p.pending != Some(pending)
                    || !p
                        .snapshot
                        .is_some_and(|current| current.revision == revision)
                {
                    return false;
                }
                p.pending = None;
                p.error = Some(error);
                p.dismiss();
                true
            });
        }
    });
}

fn prefix(id: ModelId) -> &'static str {
    match id {
        ModelId::Whisper => "model-whisper",
        ModelId::Moondream => "model-moondream",
    }
}

fn button(s: &State, id: ModelId, action: Action, key: &str, label: &str) -> El {
    let epoch = identity(s, id);
    let key = format!("{}-{key}", prefix(id));
    let press = move |s: &mut State| act(s, id, epoch, action);
    let button = if action == Action::Start {
        theme::primary(&s.theme, &key, label, press)
    } else {
        theme::button(&s.theme, &key, label, press)
            .disabled(action == Action::Review && panel(s, id).state() == DownloadState::Checking)
    };
    // Rune resolves Up against the current handler. Remount its immediate parent
    // on a different action lifetime, never on a new byte count.
    col()
        .key(format!("{key}-at-{epoch}"))
        .w_full()
        .min_w(0.0)
        .child(button.w_full().description(id.info().name))
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

fn message(error: DownloadError) -> &'static str {
    match error {
        DownloadError::Network => "Download interrupted. Check your connection, then retry.",
        DownloadError::Memory => "Not enough memory. Close other apps, then retry.",
        DownloadError::Integrity => {
            "Verification failed. The file size or checksum didn’t match. Retry the download."
        }
        DownloadError::Storage => {
            "Storage unavailable. Check free space and write access, then retry."
        }
        DownloadError::Cancelled => "Download cancelled.",
        DownloadError::Busy => {
            "Another model operation is in progress. Wait for it to finish, then retry."
        }
        DownloadError::Stale => {
            "The download changed. Check its current status before trying again."
        }
        DownloadError::Closed => "The model service is unavailable. Reopen Anima to try again.",
        DownloadError::Worker => "The model operation stopped unexpectedly. Try again.",
        DownloadError::Missing => {
            "The downloaded file is missing. Download it again to restore it."
        }
    }
}

fn confirmation(s: &State, id: ModelId, action: Action) -> El {
    let info = id.info();
    let t = &s.theme;
    let mut body = col().w_full().min_w(0.0).gap(8.0);
    if action == Action::Start {
        body = body
            .child(theme::hint(t, &format!("Source: {}", info.source)).wrap_anywhere())
            .child(theme::hint(t, info.attribution).wrap_anywhere())
            .child(theme::hint(t, &format!(
                "Download {} bytes to this profile? Anima verifies the size and SHA-256 checksum before saving. Downloading a file does not start the engine or change your selection.",
                info.bytes
            )))
            .child(button(s, id, action, "start", "Start download"));
    } else {
        body = body
            .child(theme::hint(t, "Remove this download from the profile? If selected, it won’t work until downloaded again. Your own files and selections won’t change."))
            .child(button(s, id, action, "delete", "Confirm removal"));
    }
    let target = format!("{}-decline", prefix(id));
    body.child(button(s, id, Action::Decline, "decline", "Not now"))
        .on_mount(move |_: &mut State, tx| tx.scroll_into_view(target.clone()))
}

fn progress(s: &State, id: ModelId, received: u64) -> El {
    let t = &s.theme;
    let value = percent(id, received);
    let text = format!(
        "Downloading · {value}% · {} of {}",
        size(received),
        size(id.info().bytes)
    );
    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(
            theme::hint(t, &text)
                .key(format!("{}-status", prefix(id)))
                .role("status"),
        )
        .child(
            row()
                .w_full()
                .h(6.0)
                .radius(3.0)
                .fill(t.subtle)
                .child(el().h_full().grow(value as f32).radius(3.0).fill(t.accent))
                .child(el().grow((100 - value) as f32)),
        );
    if value == 100 {
        body = body.child(theme::hint(t, "Verifying the file…"));
    }
    body.child(button(s, id, Action::Cancel, "cancel", "Cancel download"))
}

pub(crate) fn view(s: &State, id: ModelId) -> El {
    let t = &s.theme;
    let p = panel(s, id);
    let info = id.info();
    let key = prefix(id);
    let mut body = col()
        .key(key)
        .role("group")
        .label(info.name)
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .on_mount(move |s: &mut State, _| observe(s, id))
        .child(theme::title(t, info.name).wrap())
        .child(
            theme::hint(
                t,
                &format!("{} · {} · {}", info.format, size(info.bytes), info.license),
            )
            .wrap_anywhere(),
        );
    if p.confirmation != Some(Action::Start) {
        let source = info
            .source
            .split_once("/blob/")
            .map_or(info.source, |(repo, _)| repo);
        body = body.child(theme::hint(t, &format!("Source: {source}")).wrap_anywhere());
    }
    let state = p.state();
    if s.screen == Screen::Onboarding {
        if p.confirmation == Some(Action::Start)
            || matches!(state, DownloadState::Downloading { .. })
        {
            body = body.child(theme::hint(
                t,
                "Downloads continue when you leave this page.",
            ));
        }
        body = body.child(theme::hint(
            t,
            "Manage downloads in Settings → Local inference.",
        ));
    }
    if let Some(action) = p.confirmation {
        return body.child(confirmation(s, id, action));
    }
    let status = |text: &str| {
        theme::hint(t, text)
            .key(format!("{key}-status"))
            .role("status")
    };
    if let Some((action, _)) = p.pending {
        return body.child(status(match action {
            Action::Start => "Starting download…",
            Action::Cancel => "Cancelling download…",
            Action::Delete => "Removing download…",
            _ => unreachable!("only transfer commands can be pending"),
        }));
    }
    if let Some(error) = p.error.or(match state {
        DownloadState::Failed(error) => Some(error),
        _ => None,
    }) {
        body = body.child(
            theme::hint(t, message(error))
                .key(format!("{key}-error"))
                .role("alert")
                .color(t.danger),
        );
        if p.snapshot.is_none() {
            return body.child(button(s, id, Action::Check, "check", "Check again"));
        }
    }
    match state {
        DownloadState::Checking => body = body.child(status("Checking downloaded files…")),
        DownloadState::Downloading { received } => return body.child(progress(s, id, received)),
        DownloadState::Cancelling => return body.child(status("Cancelling download…")),
        DownloadState::Deleting => return body.child(status("Removing download…")),
        DownloadState::Cancelled => body = body.child(status("Download cancelled.")),
        DownloadState::Idle if !ready(s, id) => body = body.child(status("Not downloaded.")),
        DownloadState::Failed(_) | DownloadState::Idle => {}
    }
    if ready(s, id) {
        let label = if p.completed {
            "Download complete. File verified."
        } else if state == DownloadState::Idle {
            "Downloaded and verified."
        } else {
            "A verified file is available."
        };
        body = body.child(
            theme::hint(t, label)
                .key(format!("{key}-verified"))
                .role("status"),
        );
    }
    let (suffix, label) = match state {
        // Keep the action's footprint while the initial cache read settles, so
        // controls below it don't jump out from under a scroll or press.
        DownloadState::Checking => ("checking", "Download model"),
        DownloadState::Failed(_) | DownloadState::Cancelled => ("retry", "Retry download"),
        _ if ready(s, id) => ("review", "Download again"),
        _ => ("review", "Download model"),
    };
    body = body.child(button(s, id, Action::Review, suffix, label));
    if s.screen == Screen::Settings && ready(s, id) {
        body = body.child(button(s, id, Action::Remove, "remove", "Remove file"));
    }
    body
}

#[cfg(feature = "ui-test")]
impl State {
    /// Deliver one typed worker observation to the production reducer. Commands
    /// still require the runtime's own current revision and explicit consent.
    pub fn preview_model_snapshot(&mut self, snapshot: ModelSnapshot) {
        panel_mut(self, snapshot.id).receive(snapshot);
    }
}

#[cfg(feature = "ui-test")]
pub(crate) fn settled(s: &State, id: ModelId) -> bool {
    panel(s, id)
        .snapshot
        .is_some_and(|snapshot| snapshot.state == DownloadState::Idle)
}

#[cfg(feature = "ui-test")]
pub(crate) fn failed(s: &State, id: ModelId) -> bool {
    panel(s, id)
        .snapshot
        .is_some_and(|snapshot| snapshot.state == DownloadState::Failed(DownloadError::Integrity))
}

#[cfg(feature = "ui-test")]
pub(crate) fn reviewing(s: &State, id: ModelId) -> bool {
    panel(s, id).confirmation == Some(Action::Start)
}

#[cfg(feature = "ui-test")]
pub(super) fn review_whisper(s: &mut State) {
    let id = ModelId::Whisper;
    if settled(s, id) {
        act(s, id, identity(s, id), Action::Review);
    }
}
