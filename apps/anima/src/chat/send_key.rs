// SPDX-License-Identifier: MIT

//! The desktop toolbar edits the same shortcut as Chat preferences. The menu
//! borrows the composer's validated snapshot; opening it never starts a read.

use anima_core::settings::ChatSendMode;
use rune::{El, el};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Menu, MenuItem, Placement, glyphs};

use super::{Shortcuts, recipient_ready};
use crate::{State, settings};

const KEY: &str = "chat-send-key";
const LABEL: &str = "Send key";

fn label(mode: ChatSendMode) -> &'static str {
    match mode {
        ChatSendMode::Enter => "Enter",
        ChatSendMode::CtrlEnter => "Ctrl + Enter",
        ChatSendMode::DoubleEnter => "Double Enter",
    }
}

pub(super) fn available(s: &State) -> bool {
    !s.mobile
        && recipient_ready(s)
        && !s.activating_session()
        && matches!(&s.chat.shortcuts, Shortcuts::Ready(_))
        && settings::send_key_issue(s).is_none()
}

fn open(s: &mut State) {
    if available(s) {
        s.chat.enter.reset();
        s.chat.send_key_epoch = s.chat.send_key_epoch.wrapping_add(1);
        s.chat.send_key_return = Some(if s.chat.input.focused {
            "composer"
        } else {
            KEY
        });
    }
}

fn choose(s: &mut State, mode: ChatSendMode) {
    if s.chat.send_key_return.take().is_none() || !available(s) {
        return;
    }
    if let Shortcuts::Ready(base) = &s.chat.shortcuts
        && base.send_mode != mode
    {
        // Clone only on submission. An unseen edit must be compared against
        // the selection the user actually saw, not a new read at click time.
        let base = base.clone();
        settings::save_send_key(s, base, mode);
    }
}

pub(super) fn trigger(s: &State) -> El {
    let kit = &s.conversation_theme().kit;
    let enabled = available(s);
    let open_menu = enabled && s.chat.send_key_return.is_some();
    let description = match &s.chat.shortcuts {
        Shortcuts::Ready(prefs) => label(prefs.send_mode),
        Shortcuts::Loading => "Loading chat preferences…",
        Shortcuts::Saving => "Saving chat preferences…",
        Shortcuts::Unavailable => "Chat shortcuts are unavailable.",
    };
    let button = IconButton::new(&glyphs::KEYBOARD)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .side(48.)
        .label(LABEL)
        .help(LABEL)
        .expanded(open_menu)
        .aria_disabled(!enabled)
        .on_press(open)
        .build(kit)
        .key(KEY)
        .description(description)
        .preserve_focus_on_press(true);
    Menu::new(KEY)
        .trigger(button)
        .open(open_menu)
        .build_trigger(kit)
}

pub(super) fn overlay(s: &State, layout: El) -> El {
    let (Some(target), Shortcuts::Ready(prefs)) = (s.chat.send_key_return, &s.chat.shortcuts)
    else {
        return layout;
    };
    if !available(s) {
        return layout;
    }
    let mut menu = Menu::new(KEY)
        .label(LABEL)
        .open(true)
        .placement(Placement::TopEnd)
        .gutter(8.)
        .min_width(180.)
        .check_color(s.theme.accent)
        .focus_return(target)
        .on_close(|s: &mut State| s.chat.send_key_return = None);
    for (mode, key) in [
        (ChatSendMode::Enter, "chat-send-key-enter"),
        (ChatSendMode::CtrlEnter, "chat-send-key-ctrl"),
        (ChatSendMode::DoubleEnter, "chat-send-key-double"),
    ] {
        menu = menu.item(
            MenuItem::new(label(mode))
                .key(key)
                .wrap(true)
                .radio(prefs.send_mode == mode)
                .on_select(move |s: &mut State| choose(s, mode)),
        );
    }
    // Keep the composer mounted and the modal above the entire conversation,
    // outside the wrapping action row and transcript viewport.
    let mut layer = Vec::new();
    menu.build_overlay(&s.conversation_theme().kit, &mut layer);
    // A pointer held across dismissal must not select a row in a newly opened
    // menu, even when its mode and screen coordinates happen to match.
    layout.child(
        el().key(format!("chat-send-key-open-{}", s.chat.send_key_epoch))
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .children(layer),
    )
}
