// SPDX-License-Identifier: MIT

//! One Add menu for both composer layouts. Only a selection can start a
//! picker or suggestion request; the trigger and all dismissal paths are local.

use rune::{BackGestureEvent, El, Key, Tx, el};
use rune_kit::{
    ControlSize, IconButton, IconButtonVariant, Menu, MenuItem, Placement, PopupRowMetrics, glyphs,
};

use super::{can_pick_images, pick_images, recipient_ready, suggest};
use crate::{State, adaptive};

const KEY: &str = "chat-add";
const LABEL: &str = "Add";

#[derive(Default)]
pub(super) struct AddMenu {
    epoch: u64,
    visit: Option<Visit>,
}

struct Visit {
    navigation: u64,
    draft: u64,
    return_to: &'static str,
}

impl AddMenu {
    pub(super) fn close(&mut self) -> bool {
        self.visit.take().is_some()
    }
}

fn available(s: &State) -> bool {
    recipient_ready(s)
        && !s.chat.busy()
        && !s.chat.input.is_composing()
        && !adaptive::obscured(s)
        && s.chat.send_key_return.is_none()
        && (can_pick_images(s) || !s.chat.suggestions_visible())
}

fn current(s: &State) -> Option<&Visit> {
    s.chat.add.visit.as_ref().filter(|visit| {
        visit.navigation == s.chat_navigation() && visit.draft == s.chat.version && available(s)
    })
}

pub(super) fn dismiss_stale(s: &mut State) -> bool {
    s.chat.add.visit.is_some() && current(s).is_none() && s.chat.add.close()
}

fn open(s: &mut State) {
    // Moving focus to a modal would implicitly commit an IME preedit.
    if !available(s) {
        return;
    }
    s.chat.enter.reset();
    s.chat.add.epoch = s.chat.add.epoch.wrapping_add(1);
    s.chat.add.visit = Some(Visit {
        navigation: s.chat_navigation(),
        draft: s.chat.version,
        return_to: if s.chat.input.focused {
            "composer"
        } else {
            KEY
        },
    });
}

fn close(s: &mut State) {
    s.chat.add.close();
}

fn back(s: &mut State, tx: &mut Tx) {
    if let Some(visit) = s.chat.add.visit.take() {
        tx.focus(visit.return_to, tx.by_keys());
    }
}

pub(super) fn trigger(s: &State) -> El {
    let kit = &s.conversation_theme().kit;
    let expanded = current(s).is_some();
    let button = IconButton::new(&glyphs::PLUS)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .side(48.)
        .label(LABEL)
        .help("Add images or get suggestions")
        .expanded(expanded)
        .aria_disabled(!available(s))
        .press_on_return(true)
        .on_press(open)
        .build(kit)
        .key(KEY)
        .description(s.chat.shortcuts.suggest_description())
        .preserve_focus_on_press(true);
    Menu::new(KEY)
        .trigger(button)
        .open(expanded)
        .build_trigger(kit)
}

pub(crate) fn overlay(s: &State, layout: El) -> El {
    let Some(visit) = current(s) else {
        return layout;
    };
    let mut menu = Menu::new(KEY)
        .label(LABEL)
        .open(true)
        .placement(Placement::TopStart)
        .gutter(8.)
        .min_width(200.)
        .focus_return(visit.return_to)
        .on_close(close)
        .item(
            MenuItem::new("Images")
                .key("chat-add-image")
                .wrap(true)
                .aria_disabled(!can_pick_images(s))
                .on_select_tx(|s: &mut State, tx| {
                    if current(s).is_some() {
                        close(s);
                        pick_images(s, tx);
                    }
                }),
        )
        .item(
            MenuItem::new("Suggest")
                .key("chat-suggest")
                .wrap(true)
                .aria_disabled(s.chat.suggestions_visible())
                .a11y_description(s.chat.shortcuts.suggest_description())
                .on_select(|s: &mut State| {
                    if current(s).is_some() && !s.chat.suggestions_visible() {
                        close(s);
                        suggest(s, false);
                    }
                }),
        );
    if s.mobile {
        menu = menu.boundary("mobile-content");
    }
    let mut kit = s.conversation_theme().kit.clone();
    let mut row = kit
        .metrics
        .popup_row
        .unwrap_or_else(|| PopupRowMetrics::kit(&kit));
    row.height = row.height.max(48.);
    kit.metrics.popup_row = Some(row);
    let mut layer = Vec::new();
    menu.build_overlay(&kit, &mut layer);
    // This flat menu mounts the scrim first, then the modal surface. Back must
    // be handled inside that scope, not by the conversation underneath it.
    let surface = layer.pop().expect("open Add menu has a surface");
    let surface = surface
        .on_back_gesture(|s: &mut State, event, tx| {
            if matches!(event, BackGestureEvent::Committed) {
                back(s, tx);
            }
            true
        })
        .chain_on_key_preview(|s: &mut State, event, tx| {
            if event.key != Key::BrowserBack {
                return false;
            }
            if !tx.key_repeat() {
                back(s, tx);
            }
            true
        });
    layout.child(
        el().key(format!("chat-add-open-{}", s.chat.add.epoch))
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .children(layer)
            .child(surface),
    )
}
