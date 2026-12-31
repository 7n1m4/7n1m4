// SPDX-License-Identifier: MIT

//! The choice belongs to this foreground visit, never to a saved draft. Reviewing
//! a card does not grant speech, and only the next ordinary Send can take it.

use anima_runtime::chat::{FillerOffer, TurnAdmission};
use rune::{El, ScrollSpec, col, row, text};

use super::recipient_ready;
use crate::{State, theme};

#[derive(Default)]
pub(super) struct Pacing {
    epoch: u64,
    // Also covers an in-flight review or an unavailable offer. A poll is not a retry.
    reviewed: bool,
    choice: Option<Choice>,
    // The draft drops its admission at the send receipt. Keep only this exact
    // cancellation capability until replacement or loss of foreground ownership.
    active: Option<TurnAdmission>,
}

struct Choice {
    offer: FillerOffer,
    armed: bool,
}

impl Pacing {
    fn retire(&mut self) {
        if let Some(admission) = self.active.take() {
            admission.cancel_filler();
        }
    }

    pub(super) fn send_key(&self) -> u64 {
        if self.choice.as_ref().is_some_and(|choice| choice.armed) {
            self.epoch
        } else {
            0
        }
    }
}

pub(crate) fn invalidate_filler(s: &mut State) {
    let pacing = &mut s.chat.pacing;
    if pacing.reviewed || pacing.active.is_some() {
        pacing.retire();
        pacing.epoch = pacing.epoch.wrapping_add(1);
        pacing.reviewed = false;
        pacing.choice = None;
    }
}

fn foreground(s: &State) -> bool {
    !s.chat.muted_busy && s.filler_foreground()
}

pub(super) fn poll(s: &mut State) -> bool {
    if !foreground(s) {
        let visible = s.chat.pacing.choice.is_some();
        invalidate_filler(s);
        return visible;
    }
    let changed = s
        .chat
        .pacing
        .choice
        .as_ref()
        .is_some_and(|choice| choice.offer.output_changed());
    if changed {
        invalidate_filler(s);
    }
    if s.chat.pacing.reviewed || !recipient_ready(s) || s.chat.busy() {
        return changed;
    }
    s.chat.pacing.reviewed = true;
    let epoch = s.chat.pacing.epoch;
    let card = s.chat_card_id.clone();
    s.task(
        move |runtime| async move { runtime.review_filler(&card).await },
        move |s, result| {
            if s.chat.pacing.epoch != epoch {
                return;
            }
            if let Ok(Some(offer)) = result {
                if !foreground(s) || offer.output_changed() {
                    invalidate_filler(s);
                    return;
                }
                s.chat.pacing.choice = Some(Choice {
                    offer,
                    armed: false,
                });
            }
        },
    );
    changed
}

fn current(s: &State) -> Option<&Choice> {
    let choice = s.chat.pacing.choice.as_ref()?;
    (foreground(s) && recipient_ready(s) && !s.chat.busy() && !choice.offer.output_changed())
        .then_some(choice)
}

pub(super) fn admission(s: &mut State, retry: bool) -> TurnAdmission {
    let allow = !retry && current(s).is_some_and(|choice| choice.armed);
    let pacing = &mut s.chat.pacing;
    pacing.retire();
    if let Some(mut choice) = pacing.choice.take() {
        pacing.epoch = pacing.epoch.wrapping_add(1);
        if allow {
            pacing.reviewed = false;
            let admission = TurnAdmission::with_filler(choice.offer);
            pacing.active = Some(admission.clone());
            return admission;
        }
        choice.armed = false;
        pacing.choice = Some(choice);
    }
    TurnAdmission::default()
}

const DISCLOSURE: &str = "Your saved speech provider may charge for one extra synthesis.";

pub(super) fn notice(s: &State) -> Option<El> {
    let choice = current(s)?;
    let epoch = s.chat.pacing.epoch;
    let armed = choice.armed;
    let t = s.conversation_theme();
    let phrase = format!("Next Send only, while waiting: “{}”", choice.offer.text());
    let label = if armed { "Speak · On" } else { "Speak · Off" };
    let switch = theme::wrapping_button(t, "chat-filler", label, armed, move |s| {
        if s.chat.pacing.epoch == epoch && current(s).is_some() {
            s.chat.pacing.epoch = epoch.wrapping_add(1);
            s.chat.pacing.choice.as_mut().unwrap().armed = !armed;
        }
    })
    .chain_on_press(|_: &mut State, tx: &mut rune::Tx| {
        // Re-keying the switch must not hand the next Enter to the editor.
        if tx.by_keys() {
            tx.focus("chat-filler", true);
        }
    })
    .role("switch")
    .label("Speak on next Send only")
    .checked(armed)
    .description(format!("{phrase}. {DISCLOSURE}"))
    .preserve_focus_on_press(true);
    // Remount only this choice on grant, revoke or replacement. A held press
    // cannot follow a different phrase or turn a pending revoke into consent.
    let notice = row()
        .key(format!("chat-filler-review-{epoch}"))
        .w_full()
        .min_w(0.)
        .center_y()
        .flex_wrap()
        .gap(6.)
        .child(
            col()
                .w(260.)
                .max_w_full()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .child(
                    text(phrase)
                        .key("chat-filler-phrase")
                        .font(t.kit.ty.body_medium)
                        .color(t.text)
                        .wrap_anywhere(),
                )
                .child(
                    text(DISCLOSURE)
                        .key("chat-filler-cost")
                        .font(t.kit.ty.small)
                        .color(t.muted)
                        .wrap_anywhere(),
                ),
        )
        .child(if s.mobile { switch.w_full() } else { switch });
    // Mobile already scrolls all notices together, outside the field and Send.
    Some(if s.mobile {
        notice
    } else {
        col()
            .key("chat-filler-notice")
            .w_full()
            .min_w(0.)
            .max_h(160.)
            .scroll(ScrollSpec::default())
            .scroll_margin(4.)
            .child(notice.py(4.))
    })
}
