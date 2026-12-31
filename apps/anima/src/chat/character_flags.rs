// SPDX-License-Identifier: MIT
//! Character-local actions shared by Conversations, View and mobile Contacts.

use super::new_chat_character;
use crate::{State, adaptive, theme};
use anima_runtime::{cards::CardFlag, settings::ChatWindowMode};
use anima_store::CardMetadata;
use rune::{El, col, text};

#[derive(Default)]
pub(super) struct Flags {
    owner: Option<String>,
    session: String,
    confirmed: Option<CardMetadata>,
    epoch: u64,
    busy: bool,
    refresh_again: bool,
    read_failed: bool,
    save_failed: bool,
    // Writes for conversations we have since left still need to drain on Quit.
    outstanding: usize,
}

impl Flags {
    fn advance(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.epoch
    }
}

pub(crate) fn committing(s: &State) -> bool {
    s.chat.flags.outstanding != 0
}

pub(crate) fn bind(s: &mut State) {
    let owner = new_chat_character(s);
    if s.chat.flags.owner.as_deref() == owner && s.chat.flags.session == s.session_id {
        return;
    }
    let owner = owner.map(str::to_owned);
    let flags = &mut s.chat.flags;
    *flags = Flags {
        owner,
        session: s.session_id.clone(),
        epoch: flags.epoch.wrapping_add(1),
        outstanding: flags.outstanding,
        ..Flags::default()
    };
    refresh(s);
}

pub(super) fn recover(s: &mut State) {
    // The shell retired the old read's callback. Resume starts a fresh read.
    s.chat.flags.busy = false;
    s.chat.flags.refresh_again = false;
}

pub(crate) fn refresh(s: &mut State) {
    let flags = &mut s.chat.flags;
    if flags.busy {
        // CardFlagsChanged may arrive before the writer's own receipt. Never
        // invalidate that receipt or race it with a speculative read.
        flags.refresh_again = true;
        return;
    }
    let Some(id) = flags.owner.clone() else {
        return;
    };
    flags.busy = true;
    flags.read_failed = false;
    let epoch = flags.advance();
    s.task(
        move |h| async move { h.card_metadata(&id).await },
        move |s, result| {
            let flags = &mut s.chat.flags;
            if flags.epoch != epoch {
                return;
            }
            flags.busy = false;
            if std::mem::take(&mut flags.refresh_again) {
                refresh(s);
                return;
            }
            match result {
                Ok(pair) => flags.confirmed = Some(pair),
                Err(_) => flags.read_failed = true,
            }
        },
    );
}

pub(crate) fn retire_surface(s: &mut State) {
    s.chat.style_visit = s.chat.style_visit.wrapping_add(1);
}

pub(super) fn in_column(s: &State) -> bool {
    s.window.mode == ChatWindowMode::Legacy && !s.window.legacy_sessions_collapsed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Column(u64),
    View(u64),
    Contacts(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Action {
    navigation: u64,
    epoch: u64,
    surface: Surface,
}

impl Action {
    fn current(s: &State) -> Option<Self> {
        let surface = if s.mobile {
            Surface::Contacts(adaptive::contacts_visit(s)?)
        } else if !s.desktop_chat_presented() {
            return None;
        } else if in_column(s) {
            Surface::Column(s.chat.style_visit)
        } else if s.chat.style_menu {
            Surface::View(s.chat.style_visit)
        } else {
            return None;
        };
        Some(Self {
            navigation: s.chat_navigation(),
            epoch: s.chat.flags.epoch,
            surface,
        })
    }

    fn allowed(self, s: &State) -> bool {
        s.interactive()
            && !s.selecting_chat()
            && !s.chat.creating
            && !s.chat.flags.busy
            && s.session_id == s.chat.flags.session
            && s.chat.flags.owner.as_deref() == Some(s.chat_card_id.as_str())
            && Self::current(s) == Some(self)
    }

    fn save(self, s: &mut State, flag: CardFlag) {
        if !self.allowed(s) || s.chat.flags.read_failed || new_chat_character(s).is_none() {
            return;
        }
        let id = s.chat_card_id.clone();
        let flags = &mut s.chat.flags;
        flags.busy = true;
        flags.save_failed = false;
        flags.outstanding += 1;
        let epoch = flags.advance();
        s.task(
            move |h| async move { h.set_card_flag(&id, flag).await },
            move |s, result| {
                let flags = &mut s.chat.flags;
                flags.outstanding -= 1;
                if flags.epoch != epoch {
                    return;
                }
                flags.busy = false;
                match result {
                    Ok(pair) => flags.confirmed = Some(pair),
                    Err(_) => flags.save_failed = true,
                }
                if std::mem::take(&mut flags.refresh_again) {
                    refresh(s);
                }
            },
        );
    }
}

pub(crate) fn group(s: &State) -> Option<El> {
    let flags = &s.chat.flags;
    let owner = flags.owner.as_deref()?;
    let action = Action::current(s)?;
    let t = s.conversation_theme();
    // Rune resolves a held press against the current handler at pointer-up.
    // Retire only this group, not the session list, transcript or draft.
    let mut group = col()
        .key(format!(
            "chat-flags-{:?}-{}-{}-{owner}",
            action.surface, action.navigation, action.epoch
        ))
        .role("group")
        .label(&s.chat_name)
        .w_full()
        .min_w(0.)
        .gap(6.)
        .child(
            text(s.chat_name.as_str())
                .font(t.kit.ty.body_medium)
                .color(t.text)
                .wrap_anywhere(),
        );
    let disabled = !action.allowed(s);
    if let Some(pair) = flags.confirmed {
        for (key, label, checked, change) in [
            (
                "chat-like",
                if pair.liked { "Liked" } else { "Like" },
                pair.liked,
                CardFlag::Liked(!pair.liked),
            ),
            (
                "chat-bookmark",
                if pair.bookmarked {
                    "Bookmarked"
                } else {
                    "Bookmark"
                },
                pair.bookmarked,
                CardFlag::Bookmarked(!pair.bookmarked),
            ),
        ] {
            group = group.child(
                theme::wrapping_button(t, key, label, checked, move |s| action.save(s, change))
                    .role("switch")
                    .checked(checked)
                    .w_full()
                    .disabled(disabled || flags.read_failed),
            );
        }
    }
    if flags.read_failed {
        group = group
            .child(
                theme::hint(t, "Could not load likes and bookmarks.")
                    .role("alert")
                    .color(t.danger),
            )
            .child(
                theme::wrapping_button(t, "chat-flags-retry", "Retry", false, move |s| {
                    if action.allowed(s) && s.chat.flags.read_failed {
                        refresh(s);
                    }
                })
                .disabled(disabled),
            );
    } else if flags.save_failed {
        group = group.child(
            theme::hint(t, "Could not save the change. Try again.")
                .key("chat-flags-save-error")
                .role("alert")
                .color(t.danger),
        );
    } else if flags.confirmed.is_none() {
        group = group.child(theme::hint(t, "Loading…").role("status"));
    }
    Some(group)
}
