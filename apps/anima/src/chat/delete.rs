// SPDX-License-Identifier: MIT
//! Review one stored message, never a live prefix or an index in a paged list.

use super::{Chat, history_revision, refresh};
use crate::{State, theme};
use anima_runtime::sessions::SessionError;
use rune::{BackGestureEvent, El, Key, Tx, col, el, row, text};
use std::sync::Arc;

pub(super) enum Deletion {
    Review {
        session: String,
        message: Arc<str>,
        revision: u64,
        navigation: u64,
    },
    Writing,
    // SessionsChanged can arrive before the receipt proves which edit won.
    Reloaded(Option<(String, String)>),
    Failed(&'static str),
}

impl Chat {
    pub(super) fn deleting(&self) -> bool {
        matches!(
            self.deletion,
            Some(Deletion::Writing | Deletion::Reloaded(_))
        )
    }

    pub(super) fn replace_history(&mut self, revision: u64) {
        let writing = matches!(self.deletion, Some(Deletion::Writing));
        let reply = self.reply.take();
        self.reset_history(revision);
        // Only the first same-session revision change can belong to this write.
        // A session switch or a second replacement drops the marker entirely.
        if writing {
            self.deletion = Some(Deletion::Reloaded(reply));
        }
    }
}

fn available(s: &State) -> bool {
    s.interactive()
        && !s.selecting_chat()
        && !crate::adaptive::obscured(s)
        && !s.chat.input.is_composing()
        && !s.chat.viewer.active()
        && !s.chat.session.is_empty()
        && s.chat.session == s.session_id
        && !s.chat.loading
        && !s.chat.creation_blocked()
        && !s.chat.busy()
}

pub(super) fn dismiss_stale(s: &mut State) -> bool {
    if let Some(Deletion::Review { navigation, .. }) = &s.chat.deletion
        && (*navigation != s.chat_navigation() || !available(s))
    {
        s.chat.deletion = None;
        return true;
    }
    false
}

fn open(s: &mut State, message: &Arc<str>, tx: &mut Tx) {
    if !available(s) {
        return;
    }
    let revision = s.chat.history_revision;
    if history_revision(s) != Some(revision)
        || !s.chat.history.iter().any(|row| row.id == message.as_ref())
    {
        refresh(s);
        return;
    }
    s.chat.delete_epoch = s.chat.delete_epoch.wrapping_add(1);
    s.chat.deletion = Some(Deletion::Review {
        session: s.chat.session.clone(),
        message: message.clone(),
        revision,
        navigation: s.chat_navigation(),
    });
    if tx.by_keys() {
        tx.focus("chat-delete-cancel", true);
        tx.scroll_into_view("chat-delete-review");
    }
}

fn cancel(s: &mut State, epoch: u64, tx: &mut Tx) {
    let Some(Deletion::Review {
        message,
        revision,
        navigation,
        ..
    }) = &s.chat.deletion
    else {
        return;
    };
    if s.chat.delete_epoch != epoch {
        return;
    }
    if tx.by_keys()
        && *navigation == s.chat_navigation()
        && available(s)
        && history_revision(s) == Some(*revision)
    {
        tx.focus(format!("chat-delete-open-{message}"), true);
    }
    s.chat.deletion = None;
}

fn confirm(s: &mut State, epoch: u64) {
    if s.chat.delete_epoch != epoch || !available(s) {
        return;
    }
    let Some(Deletion::Review {
        session,
        message,
        revision,
        navigation,
    }) = s.chat.deletion.take()
    else {
        return;
    };
    if navigation != s.chat_navigation() || session != s.chat.session {
        return;
    }
    if history_revision(s) != Some(revision)
        || !s.chat.history.iter().any(|row| row.id == message.as_ref())
    {
        refresh(s);
        s.chat.deletion = Some(Deletion::Failed(
            "The conversation changed. Review the messages before deleting.",
        ));
        return;
    }
    s.chat.deletion = Some(Deletion::Writing);
    s.task(
        move |runtime| async move {
            let result = runtime.delete_message(&session, &message, revision).await;
            (message, result)
        },
        move |s, (message, result)| {
            if s.chat.delete_epoch != epoch || !s.chat.deleting() {
                return;
            }
            // Receipt first and event first both use the authoritative history reset.
            if history_revision(s) != Some(s.chat.history_revision) {
                refresh(s);
            }
            let deletion = s.chat.deletion.take();
            if navigation != s.chat_navigation() || !s.interactive() {
                return;
            }
            match (deletion, result) {
                (Some(Deletion::Reloaded(Some(reply))), Ok(Some(post)))
                    if post == s.chat.history_revision
                        && history_revision(s) == Some(post)
                        && reply.0 != message.as_ref() =>
                {
                    s.chat.reply = Some(reply);
                }
                (Some(Deletion::Writing), Ok(None)) => {
                    s.chat.deletion = Some(Deletion::Failed(
                        "The message is no longer available. Review the conversation.",
                    ));
                }
                (Some(Deletion::Writing), Err(SessionError::Busy)) => {
                    s.chat.deletion = Some(Deletion::Failed(
                        "Wait for the reply to finish before deleting a message.",
                    ));
                }
                (Some(Deletion::Writing), Err(_)) => {
                    s.chat.deletion = Some(Deletion::Failed(
                        "The message could not be deleted. Please try again.",
                    ));
                }
                _ => {}
            }
        },
    );
}

pub(super) fn failure(s: &State) -> Option<El> {
    let Some(Deletion::Failed(message)) = &s.chat.deletion else {
        return None;
    };
    let epoch = s.chat.delete_epoch;
    let t = s.conversation_theme();
    Some(
        col()
            .key(format!("chat-delete-failure-{epoch}"))
            .w_full()
            .min_w(0.)
            .gap(8.)
            .child(super::error(t, "chat-delete-error", message))
            .child(theme::button(
                t,
                "chat-delete-dismiss",
                "Dismiss",
                move |s| {
                    if s.chat.delete_epoch == epoch
                        && matches!(s.chat.deletion, Some(Deletion::Failed(_)))
                    {
                        s.chat.deletion = None;
                    }
                },
            )),
    )
}

pub(super) fn trigger(s: &State, message: Arc<str>) -> El {
    let key = format!("chat-delete-open-{message}");
    el().key(format!(
        "chat-delete-owner-{}-{}-{message}",
        s.chat.generation,
        s.chat_navigation()
    ))
    .child(
        theme::tx_button(s.conversation_theme(), &key, "Delete", move |s, tx| {
            open(s, &message, tx);
        })
        .label("Delete message")
        .disabled(!available(s)),
    )
}

pub(super) fn reviewing(s: &State, id: &str) -> bool {
    matches!(&s.chat.deletion, Some(Deletion::Review { message, .. }) if message.as_ref() == id)
}

pub(super) fn review(s: &State, id: &str) -> Option<El> {
    if !reviewing(s, id) {
        return None;
    }
    let t = s.conversation_theme();
    let epoch = s.chat.delete_epoch;
    let actions = row()
        .w_full()
        .min_w(0.)
        .flex_wrap()
        .gap(8.)
        .child(theme::tx_button(
            t,
            "chat-delete-cancel",
            "Cancel",
            move |s, tx| cancel(s, epoch, tx),
        ))
        .child(
            theme::button(t, "chat-delete-confirm", "Delete", move |s| {
                confirm(s, epoch)
            })
            .label("Delete message")
            .border(1., t.danger)
            .disabled(!available(s)),
        );
    let review = col()
        .key("chat-delete-review")
        .w_full()
        .min_w(0.)
        .gap(8.)
        .child(
            text("Delete this message?")
                .color(t.text)
                .font(t.kit.ty.body_medium)
                .wrap_anywhere(),
        )
        .child(actions);
    Some(
        col()
            .key(format!("chat-delete-visit-{epoch}"))
            .w_full()
            .child(review),
    )
}

// Keep Back available even if scrolling unmounts the reviewed virtual row.
pub(super) fn with_back(s: &State, body: El) -> El {
    if !matches!(s.chat.deletion, Some(Deletion::Review { .. })) {
        return body;
    }
    let epoch = s.chat.delete_epoch;
    body.on_escape(move |s: &mut State, tx: &mut Tx| {
        if !tx.key_repeat() {
            cancel(s, epoch, tx);
        }
    })
    .key_layer(move |s: &mut State, event, tx| {
        if event.key != Key::BrowserBack {
            return false;
        }
        if !tx.key_repeat() {
            cancel(s, epoch, tx);
        }
        true
    })
    .on_back_gesture(move |s: &mut State, event, tx| {
        if matches!(event, BackGestureEvent::Committed) {
            cancel(s, epoch, tx);
        }
        true
    })
}
