// SPDX-License-Identifier: MIT
//! The same conversation picker row in Classic and mobile Contacts.

use anima_store::StoredSession;
use rune::{El, Tx, col, text};

use crate::{
    State,
    theme::{Selected, Theme},
};

// Imported IDs can be long, have identical ends or differ only in whitespace.
// FNV-1a over the exact bytes gives a compact display hint independent of the
// title, timestamps, other rows and Rust's choice of default hasher.
fn identity(id: &str) -> String {
    let code = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("#{:08x} {:08x}", code >> 32, code as u32)
}

pub(crate) struct Rows<'a> {
    theme: &'a Theme,
    selected: &'a str,
}

impl<'a> Rows<'a> {
    pub(crate) fn new(s: &'a State) -> Self {
        Self {
            theme: s.conversation_theme(),
            selected: &s.session_id,
        }
    }

    pub(crate) fn button(
        &self,
        session: &StoredSession,
        key: String,
        open: fn(&mut State, &mut Tx, String),
    ) -> El {
        let t = self.theme;
        let selected = session.id == self.selected;
        let id = session.id.clone();
        let title = if session.title.trim().is_empty() {
            "Untitled conversation"
        } else {
            &session.title
        };
        let secondary = identity(&id);
        col()
            .key(key)
            .role("button")
            .label(format!("{title}, {secondary}"))
            .selected(selected)
            .focusable(true)
            .press_on_return()
            .focus_ring(2.0, 0.0, t.accent)
            .w_full()
            .min_w(0.0)
            .min_h(48.0)
            .px(12.0)
            .py(6.0)
            .radius(8.0)
            .fill(t.subtle)
            .border(if selected { 2.0 } else { 0.0 }, t.accent)
            .hover_fill(t.text.alpha(0.05))
            .press_fill(t.text.alpha(0.08))
            .on_press(move |s: &mut State, tx: &mut Tx| open(s, tx, id.clone()))
            .child(
                text(title)
                    .font(t.kit.ty.ui_medium)
                    .color(t.text)
                    .w_full()
                    .min_w(0.0)
                    .truncate()
                    .a11y_hidden(),
            )
            .child(
                text(secondary)
                    .font(t.kit.ty.small)
                    .color(t.muted)
                    .w_full()
                    .min_w(0.0)
                    .wrap_anywhere()
                    .a11y_hidden(),
            )
    }
}
