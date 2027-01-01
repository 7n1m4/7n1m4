// SPDX-License-Identifier: MIT
//! A saved image is read only on demand. History and the composer stay mounted.

use super::{delete::Deletion, history_revision, recipient_ready, refresh};
use crate::{State, adaptive, theme};
use anima_runtime::vision::VisionError;
use anima_types::VisionDescribeRequest;
use rune::{
    BackGestureEvent, Color, Cx, El, Key, Pixels, ScrollSpec, SurfaceFit, Tx, col, el, row, text,
};
use std::sync::Arc;

/// Outcome of the explicit one-shot description of one attached draft image.
#[derive(Default)]
pub(super) struct DescribeImage {
    epoch: u64,
    index: Option<usize>,
    generation: u64,
    revision: u64,
    outcome: Option<DescribeOutcome>,
}

pub(super) enum DescribeOutcome {
    Pending,
    Caption(String),
    Failed(&'static str),
}

impl DescribeImage {
    pub(super) fn pending(&self) -> bool {
        matches!(self.outcome, Some(DescribeOutcome::Pending))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Primary,
    Detached,
}

#[derive(Default)]
pub(super) struct Viewer {
    epoch: u64,
    visit: Option<Visit>,
    reading: bool,
}

struct Visit {
    host: Host,
    navigation: u64,
    revision: u64,
    message: Arc<str>,
    index: usize,
    name: String,
    image: Image,
}

enum Image {
    Opening,
    Ready(Pixels),
    Unavailable,
}

impl Viewer {
    pub(super) fn active(&self) -> bool {
        self.visit.is_some()
    }

    pub(super) fn close(&mut self) {
        self.visit = None;
    }

    pub(super) fn recover_after_close(&mut self) {
        // Only Keep editing retires the task epoch and drops the read receipt.
        self.reading = false;
    }
}

fn available(s: &State) -> bool {
    recipient_ready(s)
        && !s.chat.input.is_composing()
        && !adaptive::obscured(s)
        && !matches!(s.chat.deletion, Some(Deletion::Review { .. }))
        && s.chat.send_key_return.is_none()
}

fn current(s: &State) -> Option<&Visit> {
    s.chat.viewer.visit.as_ref().filter(|visit| {
        available(s)
            && visit.navigation == s.chat_navigation()
            && s.chat_host() == Some(visit.host)
            && history_revision(s) == Some(visit.revision)
    })
}

pub(super) fn dismiss_stale(s: &mut State) -> bool {
    if s.chat.viewer.active() && current(s).is_none() {
        s.chat.viewer.close();
        return true;
    }
    false
}

fn name(file: &serde_json::Value) -> &str {
    file.get("fileName")
        .and_then(serde_json::Value::as_str)
        .filter(|name| {
            name.len() <= anima_types::CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES
                && !name.trim().is_empty()
                && !name.contains(['/', '\\', ':'])
                && !name.contains(char::is_control)
        })
        .unwrap_or("Image")
}

fn describe_error(error: &VisionError) -> &'static str {
    match error {
        VisionError::Invalid(message) => message,
        VisionError::Unavailable => {
            "No Vision provider is configured. Choose a cloud provider in Vision settings."
        }
        VisionError::LocalEngine => {
            "The local chat engine cannot describe images. Choose a cloud Vision provider."
        }
        VisionError::Failed | VisionError::Runtime(_) => {
            "Could not describe this image. Try again."
        }
    }
}

/// Explicitly describe one draft attachment through the saved Vision account.
/// The draft text, attachments and history are never modified; the caption
/// stays a read-only preview until another image replaces it.
pub(super) fn describe_image(s: &mut State, index: usize) {
    let Some(file) = s.chat.images.files.get(index).cloned() else {
        return;
    };
    if matches!(
        s.chat.describe.outcome,
        Some(DescribeOutcome::Pending)
    ) {
        return;
    }
    let request = VisionDescribeRequest {
        provider_id: None,
        model: None,
        image: Arc::clone(&file.data),
        mime_type: file.mime_type.clone(),
        prompt: None,
        timeout_ms: None,
    };
    let epoch = s.chat.describe.epoch.wrapping_add(1);
    s.chat.describe.epoch = epoch;
    s.chat.describe.index = Some(index);
    s.chat.describe.generation = s.chat.generation;
    s.chat.describe.revision = s.chat.attachment_revision;
    s.chat.describe.outcome = Some(DescribeOutcome::Pending);
    s.task(
        move |runtime| async move { runtime.describe_vision(request).await },
        move |s, result| {
            let (generation, revision) = (s.chat.generation, s.chat.attachment_revision);
            let describe = &mut s.chat.describe;
            if describe.epoch != epoch
                || describe.generation != generation
                || describe.revision != revision
            {
                return;
            }
            describe.outcome = Some(match result {
                Ok(reply) if !reply.caption.trim().is_empty() => {
                    DescribeOutcome::Caption(reply.caption)
                }
                Ok(_) => DescribeOutcome::Failed("No description available."),
                Err(error) => DescribeOutcome::Failed(describe_error(&error)),
            });
        },
    );
}

/// Read-only description preview for the current draft attachment selection.
pub(super) fn describe_preview(s: &State) -> Option<El> {
    let t = s.conversation_theme();
    let describe = &s.chat.describe;
    let outcome = describe.outcome.as_ref()?;
    let index = describe.index?;
    if index >= s.chat.images.files.len()
        || describe.generation != s.chat.generation
        || describe.revision != s.chat.attachment_revision
    {
        return None;
    }
    Some(match outcome {
        DescribeOutcome::Pending => theme::hint(t, "Describing image…")
            .key("chat-image-describing")
            .role("status"),
        DescribeOutcome::Caption(caption) => col()
            .w_full()
            .min_w(0.)
            .gap(4.)
            .child(theme::hint(t, "Image description").key("chat-image-description-label"))
            .child(
                el()
                    .key("chat-image-description-scroll")
                    .w_full()
                    .min_w(0.)
                    .max_h(160.)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        text(caption.as_str())
                            .key("chat-image-description")
                            .font(t.kit.ty.body)
                            .color(t.text)
                            .w_full()
                            .wrap_anywhere(),
                    ),
            ),
        DescribeOutcome::Failed(message) => theme::hint(t, message)
            .key("chat-image-describe-error")
            .role("alert")
            .color(t.danger),
    })
}

fn open(s: &mut State, message: &Arc<str>, index: usize, tx: &mut Tx) {
    let Some(host) = s.chat_host() else { return };
    if !available(s) || s.chat.viewer.active() {
        return;
    }
    let revision = s.chat.history_revision;
    if history_revision(s) != Some(revision) {
        refresh(s);
        return;
    }
    let Some(file) = s
        .chat
        .history
        .iter()
        .find(|row| row.role == "user" && row.id == message.as_ref())
        .and_then(|row| row.metadata.get("attachments"))
        .and_then(|files| files.get(index))
    else {
        return;
    };
    let visit = Visit {
        host,
        navigation: s.chat_navigation(),
        revision,
        message: message.clone(),
        index,
        name: name(file).to_owned(),
        image: Image::Opening,
    };
    s.chat.add.close();
    s.chat.enter.reset();
    s.chat.viewer.epoch = s.chat.viewer.epoch.wrapping_add(1);
    s.chat.viewer.visit = Some(visit);
    tx.focus("chat-image-close", tx.by_keys());
    read_image(s);
}

// A dismissed decode may still be running. Keep only the latest request behind
// it, so repeated Close/Open cannot queue an unbounded number of image buffers.
fn read_image(s: &mut State) {
    if s.chat.viewer.reading {
        return;
    }
    let Some(visit) = &s.chat.viewer.visit else {
        return;
    };
    let epoch = s.chat.viewer.epoch;
    let session = s.chat.session.clone();
    let message = visit.message.clone();
    let index = visit.index;
    let revision = visit.revision;
    s.chat.viewer.reading = true;
    s.task(
        move |runtime| async move {
            runtime
                .preview_message_image(&session, &message, index, revision)
                .await
        },
        move |s, result| {
            s.chat.viewer.reading = false;
            if dismiss_stale(s) || !s.chat.viewer.active() {
                return;
            }
            if s.chat.viewer.epoch != epoch {
                read_image(s);
                return;
            }
            if let Some(visit) = &mut s.chat.viewer.visit {
                visit.image = match result {
                    Ok(Some(image)) => Image::Ready(Pixels::from_rgba(
                        image.width(),
                        image.height(),
                        image.into_raw(),
                    )),
                    _ => Image::Unavailable,
                };
            }
        },
    );
}

fn opener(id: &str, index: usize) -> String {
    format!("chat-image-open-{index}-{id}")
}

pub(super) fn attachment(
    s: &State,
    message: &Arc<str>,
    user: bool,
    file: &serde_json::Value,
    index: usize,
    count: usize,
) -> El {
    let t = s.conversation_theme();
    let name = name(file);
    let filename = text(name)
        .key(format!("message-{message}-image-{index}"))
        .font(t.kit.ty.body)
        .color(t.text)
        .wrap_anywhere();
    if !user {
        return filename.label("Attached image");
    }
    let host = s.chat_host();
    let owner = format!(
        "chat-image-owner-{host:?}-{}-{}-{index}-{message}",
        s.chat.generation,
        s.chat_navigation()
    );
    let message = message.clone();
    let button = row()
        .key(opener(&message, index))
        .role("button")
        .label(format!("View image: {name}, {} of {count}", index + 1))
        .focusable(true)
        .press_on_return()
        .focus_ring(2., 0., t.accent)
        .disabled(host.is_none() || !available(s))
        .on_press(move |s: &mut State, tx: &mut Tx| open(s, &message, index, tx))
        .w_full()
        .min_w(0.)
        .min_h(48.)
        .px(8.)
        .py(4.)
        .gap(8.)
        .center_y()
        .radius(8.)
        .fill(t.surface)
        .hover_fill(t.text.alpha(0.05))
        .press_fill(t.text.alpha(0.08))
        .child(filename.grow(1.).min_w(0.).shrink().a11y_hidden())
        .child(
            text("View image")
                .font(t.kit.ty.small)
                .color(t.muted)
                .max_w_full()
                .wrap_anywhere()
                .a11y_hidden(),
        );
    // A pointer release resolves today's handler by keyed path, even if an
    // import reused the message ID and the same filename in the same slot.
    el().key(owner).w_full().min_w(0.).child(button)
}

pub(crate) fn overlay(s: &State, cx: &Cx<State>, host: Host, body: El) -> El {
    let Some(visit) = current(s).filter(|visit| visit.host == host) else {
        return body;
    };
    let epoch = s.chat.viewer.epoch;
    let dismiss = move |s: &mut State, tx: &mut Tx| {
        if s.chat.viewer.epoch != epoch {
            return;
        }
        if tx.by_keys()
            && let Some(visit) = current(s)
        {
            tx.focus(opener(&visit.message, visit.index), true);
        }
        s.chat.viewer.close();
    };
    let t = s.conversation_theme();
    let image = match &visit.image {
        Image::Opening => theme::hint(t, "Opening image…")
            .key("chat-image-opening")
            .role("status"),
        Image::Unavailable => {
            super::error(t, "chat-image-unavailable", "This image is unavailable.")
        }
        Image::Ready(pixels) => el()
            .key("chat-image-content")
            .role("img")
            .label(visit.name.as_str())
            .w_full()
            .h_full()
            .pixels_fit(pixels, SurfaceFit::Fit),
    };
    let safe = cx.safe_area();
    let bottom = safe[2].max(cx.keyboard_inset());
    let height = (cx.window_size().1 - safe[0] - bottom).max(0.);
    let panel = col()
        .key("chat-image-preview")
        .role("dialog")
        .label("Image preview")
        .w_full()
        .h_full()
        .max_w(1080.)
        .max_h(1080.)
        .min_h(0.)
        .min_w(0.)
        .padding(12.)
        .gap(8.)
        .radius(16.)
        .fill(t.surface)
        .modal_tx(true, dismiss)
        .on_escape(move |s: &mut State, tx: &mut Tx| {
            if !tx.key_repeat() {
                dismiss(s, tx);
            }
        })
        .key_layer(move |s: &mut State, event, tx| {
            if !matches!(event.key, Key::BrowserBack) {
                return false;
            }
            if !tx.key_repeat() {
                dismiss(s, tx);
            }
            true
        })
        .on_back_gesture(move |s: &mut State, event, tx| {
            if matches!(event, BackGestureEvent::Committed) {
                dismiss(s, tx);
            }
            true
        })
        .child(theme::tx_button(t, "chat-image-close", "Close", dismiss))
        .child(
            col()
                .w_full()
                .min_w(0.)
                .max_h(height * 0.2)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text(visit.name.as_str())
                        .font(t.kit.ty.body)
                        .color(t.text)
                        .w_full()
                        .wrap_anywhere(),
                ),
        )
        .child(el().w_full().grow(1.).min_h(0.).center().child(image));
    body.child(
        el().key(format!("chat-image-visit-{epoch}"))
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .fill(Color::BLACK.alpha(0.5))
            .child(
                el().pin(Some(safe[3]), Some(safe[0]), Some(safe[1]), Some(bottom))
                    .padding(12.)
                    .center()
                    .child(panel),
            ),
    )
}
