// SPDX-License-Identifier: MIT

use rune::{BackGestureEvent, Color, Cx, Drag, El, Phase, ScrollSpec, Tx, col, el, row, text};

use crate::{Screen, State, chat, settings, stage, theme};

const TABLET_WIDTH: f32 = 768.0;
const RAIL_WIDTH: f32 = 56.0;
const HEADER_HEIGHT: f32 = 56.0;
const SWIPE_DISTANCE: f32 = 56.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Menu,
    Contacts,
    Background,
    Model,
}

#[derive(Clone, Copy, Default)]
enum ReturnTo {
    #[default]
    Menu,
    Contacts,
    Composer,
    Background,
    ChooseModel,
    ChangeModel,
}

impl ReturnTo {
    fn key(self) -> &'static str {
        match self {
            Self::Menu => "mobile-menu",
            Self::Contacts => "mobile-contacts-open",
            Self::Composer => "composer",
            Self::Background => "stage-change-background",
            Self::ChooseModel => "stage-choose-model",
            Self::ChangeModel => "stage-change-model",
        }
    }
}

/// Presentation state only. The shared chat owns the editor, draft and session.
pub struct Mobile {
    overlay: Option<Overlay>,
    return_to: ReturnTo,
    chat_width: f32,
    contacts_visit: u64,
    creation_failed: bool,
    focus_after_load: Option<u64>,
}

impl Default for Mobile {
    fn default() -> Self {
        Self {
            overlay: None,
            return_to: ReturnTo::Menu,
            chat_width: 384.0,
            contacts_visit: 0,
            creation_failed: false,
            focus_after_load: None,
        }
    }
}

fn activate(s: &mut State, overlay: Overlay, return_to: ReturnTo) {
    if s.adaptive.overlay.is_none() {
        s.adaptive.return_to = return_to;
    }
    s.adaptive.focus_after_load = None;
    if overlay == Overlay::Contacts {
        s.adaptive.contacts_visit = s.adaptive.contacts_visit.wrapping_add(1);
        s.adaptive.creation_failed = false;
    }
    s.adaptive.overlay = Some(overlay);
    stage::pause(s, true);
}

fn open(s: &mut State, overlay: Overlay, return_to: ReturnTo, tx: &mut Tx) {
    activate(s, overlay, return_to);
    tx.blur();
}

/// The backdrop's recovery action opens the same editor as the mobile menu.
pub(crate) fn open_background(s: &mut State) {
    activate(s, Overlay::Background, ReturnTo::Background);
}

pub(crate) fn open_model(s: &mut State, tx: &mut Tx, replace: bool) {
    let origin = if replace {
        ReturnTo::ChangeModel
    } else {
        ReturnTo::ChooseModel
    };
    open(s, Overlay::Model, origin, tx);
}

pub(crate) fn close_model(s: &mut State) {
    if s.adaptive.overlay == Some(Overlay::Model) {
        back(s);
    }
}

pub(crate) fn obscured(s: &State) -> bool {
    s.mobile && s.adaptive.overlay.is_some()
}

pub(crate) fn background_open(s: &State) -> bool {
    s.mobile && s.adaptive.overlay == Some(Overlay::Background)
}

/// The shell's fallback Back must stop after closing this surface.
pub(crate) fn back(s: &mut State) -> bool {
    if s.adaptive.overlay.take().is_none() {
        return false;
    }
    s.stage.close_panel();
    let paused = s.window_hidden() || !matches!(s.screen, Screen::Stage | Screen::Chat);
    stage::pause(s, paused);
    true
}

/// Dismissing and reopening Contacts does not change the shell's navigation ID.
pub(crate) fn contacts_visit(s: &State) -> Option<u64> {
    (s.mobile && s.adaptive.overlay == Some(Overlay::Contacts)).then_some(s.adaptive.contacts_visit)
}

pub(crate) fn chat_failed(s: &mut State) {
    s.adaptive.creation_failed = true;
}

pub(crate) fn chat_opened(s: &mut State) {
    back(s);
    // The composer is disabled until the new session's first read completes.
    s.adaptive.focus_after_load = Some(s.chat_navigation());
}

pub(crate) fn focus_new_chat(s: &mut State, tx: &mut Tx) {
    if s.adaptive.focus_after_load.take() == Some(s.chat_navigation())
        && !s.window_hidden()
        && !s.selecting_chat()
    {
        tx.focus("composer", false);
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    let target = s.adaptive.return_to.key();
    if back(s) {
        tx.focus(target, tx.by_keys());
    }
}

fn navigate(s: &mut State, target: Screen) {
    back(s);
    s.navigate(target);
}

fn page_back(s: &mut State, tx: &mut Tx) -> bool {
    if s.chat.input.focused {
        tx.blur();
        true
    } else if s.screen == Screen::Chat {
        s.back();
        true
    } else {
        false
    }
}

fn modal_back(s: &mut State, event: BackGestureEvent, tx: &mut Tx) -> bool {
    if matches!(event, BackGestureEvent::Committed) {
        dismiss(s, tx);
    }
    true
}

/// Message rows forward their right swipe here; they retain their own left-swipe reply drag.
pub(crate) fn swipe_contacts(s: &mut State, drag: &Drag, tx: &mut Tx) {
    if s.mobile
        && drag.phase == Phase::Up
        && !drag.cancelled()
        && drag.dx >= SWIPE_DISTANCE
        && drag.dx > drag.dy.abs()
    {
        let target = if s.chat.input.focused {
            ReturnTo::Composer
        } else {
            ReturnTo::Contacts
        };
        open(s, Overlay::Contacts, target, tx);
    }
}

fn action(
    t: &theme::Theme,
    key: &str,
    label: &str,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    theme::tx_button(t, key, label, press).min_h(48.0).w_full()
}

fn initial(name: &str) -> String {
    name.chars().next().unwrap_or('A').to_uppercase().collect()
}

fn header(s: &State) -> El {
    let t = s.conversation_theme();
    let title = if s.chat_name.is_empty() {
        "Your companion"
    } else {
        &s.chat_name
    };
    let avatar = el()
        .key("mobile-contacts-open")
        .role("button")
        .label("Open contacts")
        .focusable(true)
        .press_on_return()
        .size(48.0, 48.0)
        .absolute(0.0, 4.0)
        .center()
        .radius(24.0)
        .focus_ring(2.0, 2.0, t.accent)
        .on_press(|s: &mut State, tx: &mut Tx| open(s, Overlay::Contacts, ReturnTo::Contacts, tx))
        .child(
            el().key("mobile-avatar")
                .size(40.0, 40.0)
                .radius(20.0)
                .fill(t.surface)
                .border(1.0, t.border)
                .center()
                .child(text(initial(title)).font(t.kit.ty.ui_medium).color(t.text)),
        );
    let menu = col()
        .key("mobile-menu")
        .role("button")
        .label("Open menu")
        .focusable(true)
        .press_on_return()
        .size(48.0, 48.0)
        .pin(None, Some(4.0), Some(0.0), None)
        .center()
        .gap(4.0)
        .radius(24.0)
        .fill(t.surface)
        .focus_ring(2.0, 2.0, t.accent)
        .on_press(|s: &mut State, tx: &mut Tx| open(s, Overlay::Menu, ReturnTo::Menu, tx))
        .child(el().size(18.0, 2.0).radius(1.0).fill(t.text))
        .child(el().size(18.0, 2.0).radius(1.0).fill(t.text))
        .child(el().size(18.0, 2.0).radius(1.0).fill(t.text));
    el().key("mobile-header")
        .w_full()
        .h(HEADER_HEIGHT)
        .child(avatar)
        .child(
            el().key("mobile-title")
                .pin(Some(56.0), Some(0.0), Some(56.0), Some(0.0))
                .center()
                .child(theme::title(t, title).min_w(0.0).max_w_full().max_lines(1)),
        )
        .child(menu)
}

fn rail(s: &State, key: &str) -> El {
    let t = s.conversation_theme();
    let mut cards = col()
        .key(key)
        .w(RAIL_WIDTH)
        .h_full()
        .min_h(0.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .fill(t.surface)
        .scroll(ScrollSpec::default());
    for card in &s.cards {
        let id = card.id.clone();
        let selected = card.id == s.chat_card_id;
        cards = cards.child(
            el().key(format!("mobile-contact-{}", card.id))
                .role("button")
                .label(card.name.clone())
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .size(48.0, 48.0)
                .radius(24.0)
                .fill(if selected { t.subtle } else { t.surface })
                .border(
                    if selected { 2.0 } else { 1.0 },
                    if selected { t.accent } else { t.border },
                )
                .focus_ring(2.0, 2.0, t.accent)
                .center()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    back(s);
                    s.start_chat(id.clone());
                    tx.focus("composer", false);
                })
                .child(
                    text(initial(&card.name))
                        .font(t.kit.ty.ui_medium)
                        .color(t.text),
                ),
        );
    }
    cards.child(
        el().key("mobile-manage-contacts")
            .role("button")
            .label("Manage characters")
            .focusable(true)
            .press_on_return()
            .size(48.0, 48.0)
            .radius(24.0)
            .fill(t.subtle)
            .focus_ring(2.0, 2.0, t.accent)
            .center()
            .on_press(|s: &mut State| navigate(s, Screen::Cards))
            .child(text("+").font(t.kit.ty.ui_medium).color(t.text)),
    )
}

fn contacts(s: &State) -> El {
    let t = s.conversation_theme();
    let mut sessions = col()
        .key("mobile-contact-sessions")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(16.0)
        .gap(12.0)
        .scroll(ScrollSpec::default())
        .child(theme::title(t, "Conversations").wrap_anywhere());
    let character = chat::new_chat_character(s);
    if let Some(id) = character {
        sessions = sessions.child(
            col()
                .key(format!("mobile-new-chat-for-{id}"))
                .w_full()
                .child(
                    theme::primary(t, "mobile-new-chat", "New chat", |s| {
                        s.adaptive.creation_failed = false;
                        chat::create_conversation(s, None);
                    })
                    .w_full()
                    .disabled(s.selecting_chat() || s.chat.creation_blocked()),
                ),
        );
        if s.adaptive.creation_failed {
            sessions = sessions.child(
                theme::hint(t, "Could not create a conversation. Tap New chat to retry.")
                    .key("mobile-new-chat-error")
                    .role("alert")
                    .color(t.danger),
            );
        }
    } else {
        sessions = sessions.child(theme::hint(
            t,
            "Choose a character to start a conversation.",
        ));
    }
    // The unsaved composer and unscoped conversations inherit the stage speaker,
    // not whichever character was most recently opened from the rail.
    let resume = character == Some(s.card_id.as_str()) && s.chat.has_parked_draft();
    if resume {
        sessions = sessions.child(theme::wrapping_button(
            t,
            "mobile-resume-draft",
            "Resume unsent draft",
            false,
            |s| {
                s.open_session(String::new());
                chat_opened(s);
            },
        ));
    }
    if let Some(flags) = chat::character_flags::group(s) {
        sessions = sessions.child(flags);
    }
    let rows = chat::session_row::Rows::new(s);
    let mut any = resume;
    for session in s.chat_sessions() {
        let speaker = session
            .metadata
            .get("characterId")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(&s.card_id);
        if speaker.is_empty() || speaker != s.chat_card_id {
            continue;
        }
        any = true;
        sessions = sessions.child(rows.button(
            session,
            format!("mobile-session-{}", session.id),
            |s, tx, id| {
                back(s);
                s.open_session(id);
                tx.focus("composer", false);
            },
        ));
    }
    if !any && character.is_some() {
        sessions = sessions.child(theme::hint(t, "No conversations yet."));
    }
    sessions = sessions
        .child(theme::wrapping_button(
            t,
            "mobile-all-sessions",
            "All conversations",
            false,
            |s| navigate(s, Screen::Sessions),
        ))
        .child(action(t, "mobile-contacts-menu", "Menu", |s, tx| {
            open(s, Overlay::Menu, ReturnTo::Menu, tx)
        }));
    row()
        .grow(1.0)
        .min_h(0.0)
        .child(rail(s, "mobile-contacts-rail"))
        .child(sessions)
}

fn menu(s: &State) -> El {
    let t = &s.theme;
    col()
        .gap(8.0)
        .child(action(
            t,
            "mobile-menu-contacts",
            "Characters and conversations",
            |s, tx| {
                open(s, Overlay::Contacts, ReturnTo::Contacts, tx);
            },
        ))
        .child(action(
            t,
            "mobile-menu-model",
            "Choose a model file",
            stage::choose_model,
        ))
        .child(stage::outfit_controls(s))
        .child(theme::button(
            t,
            "mobile-menu-view",
            "Stage controls",
            |s| {
                back(s);
                settings::open_stage(s, settings::StagePage::Controls);
            },
        ))
        .child(action(
            t,
            "mobile-menu-background",
            "Background",
            |s, tx| {
                open(s, Overlay::Background, ReturnTo::Menu, tx);
            },
        ))
        .child(theme::button(
            t,
            "mobile-menu-voice",
            "Voice and volume",
            |s| navigate(s, Screen::Voice),
        ))
        .child(theme::button(t, "mobile-menu-theme", "Theme", |s| {
            navigate(s, Screen::Appearance)
        }))
        .child(theme::button(t, "mobile-menu-settings", "Settings", |s| {
            navigate(s, Screen::Settings)
        }))
        .child(theme::button(t, "mobile-menu-about", "About", |s| {
            navigate(s, Screen::About)
        }))
        .child(action(
            t,
            "mobile-menu-visibility",
            stage::visibility_label(s),
            |s, tx| {
                dismiss(s, tx);
                stage::toggle_visibility(s);
            },
        ))
        .child(
            action(
                t,
                "mobile-menu-captions",
                stage::caption_label(s),
                |s, tx| {
                    dismiss(s, tx);
                    stage::caption_settings::toggle(s);
                },
            )
            .role("switch")
            .checked(stage::caption_settings::visible(s))
            .disabled(!stage::caption_settings::can_toggle(s)),
        )
}

fn overlay(s: &State, kind: Overlay, size: (f32, f32), safe: [f32; 4], bottom: f32) -> El {
    let t = if kind == Overlay::Contacts {
        s.conversation_theme()
    } else {
        &s.theme
    };
    let width = (size.0 - safe[1] - safe[3]).max(0.0);
    let height = (size.1 - safe[0] - bottom).max(0.0);
    let (key, title) = match kind {
        Overlay::Menu => ("mobile-drawer", "Your companion"),
        Overlay::Contacts => ("mobile-contacts", "Contacts"),
        Overlay::Background => ("mobile-background", "Background"),
        Overlay::Model => ("mobile-model-format", "Choose a model format"),
    };
    let heading = row().w_full().gap(16.0).center_y();
    let heading_title = theme::title(t, title).min_w(0.0);
    let heading = if kind == Overlay::Contacts {
        // Keep the title's natural width so Close moves to the next line before
        // the title has to break inside a word at large text sizes.
        heading
            .flex_wrap()
            .justify_between()
            .child(heading_title.max_w_full().wrap_anywhere())
    } else {
        heading.child(heading_title.grow(1.0).shrink())
    }
    .child(theme::tx_button(
        t,
        "mobile-overlay-close",
        "Close",
        dismiss,
    ));
    let mut panel = col()
        .key(key)
        .role("dialog")
        .label(title)
        .min_h(0.0)
        .fill(t.surface)
        .modal_tx(true, dismiss)
        .on_escape(dismiss)
        .on_back_gesture(modal_back)
        .focus_return(s.adaptive.return_to.key());
    if kind == Overlay::Contacts {
        panel = panel
            .pin(Some(safe[3]), Some(safe[0]), None, Some(bottom))
            .w(width.min(384.0))
            .child(heading.px(16.0).py(8.0))
            .child(contacts(s));
    } else {
        let panel_width = width.min(512.0);
        let panel_height = (height * 0.9).min(560.0);
        let handle = el()
            .key("mobile-drawer-handle")
            .role("button")
            .label("Close drawer")
            .focusable(true)
            .h(48.0)
            .w_full()
            .center()
            .focus_ring(2.0, 0.0, t.accent)
            .on_press(dismiss)
            .touch_drag_axis(false)
            .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
                if drag.phase == Phase::Up
                    && !drag.cancelled()
                    && drag.dy >= SWIPE_DISTANCE
                    && drag.dy > drag.dx.abs()
                {
                    dismiss(s, tx);
                }
            })
            .child(el().size(40.0, 4.0).radius(2.0).fill(t.muted));
        let content = match kind {
            Overlay::Menu => menu(s),
            Overlay::Model => stage::model_formats(s),
            Overlay::Background => stage::scene_controls(s),
            Overlay::Contacts => unreachable!(),
        };
        // Keep Remove separated from Close even after the inner padding scrolls away.
        let header_gap = if kind == Overlay::Background {
            8.0
        } else {
            0.0
        };
        panel = panel
            .pin(
                Some(safe[3] + (width - panel_width) * 0.5),
                None,
                None,
                Some(bottom),
            )
            .w(panel_width)
            .h(panel_height)
            .corners([32.0, 32.0, 0.0, 0.0])
            .px(20.0)
            .pb(16.0)
            .child(handle)
            .child(heading)
            .child(
                col()
                    .key("mobile-drawer-body")
                    .grow(1.0)
                    .min_h(0.0)
                    .mt(header_gap)
                    .pt(16.0 - header_gap)
                    .scroll(ScrollSpec::default())
                    .child(content),
            );
    }
    el().key("mobile-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.35,
        })
        .child(panel)
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (window_w, window_h) = cx.window_size();
    let safe = cx.safe_area();
    let bottom = safe[2].max(cx.keyboard_inset());
    let width = (window_w - safe[1] - safe[3]).max(0.0);
    let workspace_h = (window_h - safe[0] - bottom - HEADER_HEIGHT).max(0.0);
    let tablet = window_w >= TABLET_WIDTH && width >= RAIL_WIDTH + 240.0 + 320.0;
    let max_chat = (width - RAIL_WIDTH - 240.0).clamp(320.0, 512.0);
    let chat_width = s.adaptive.chat_width.clamp(320.0, max_chat);
    let chat_left = if tablet { width - chat_width } else { 0.0 };
    let no_card = s.chat_card_id.is_empty();

    // These keyed parents never change at the breakpoint: Rune retains scroll, caret and editor.
    let mut conversation = el()
        .key("mobile-conversation")
        .pin(
            Some(chat_left),
            Some(if tablet { 0.0 } else { workspace_h * 0.28 }),
            Some(0.0),
            Some(0.0),
        )
        .min_h(0.0)
        .min_w(0.0)
        .fill(if tablet {
            s.theme.surface
        } else {
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        })
        .child(chat::body(s, cx).hidden(no_card))
        .child(
            col()
                .key("mobile-no-character")
                .w_full()
                .h_full()
                .padding(16.0)
                .gap(16.0)
                .justify_end()
                .hidden(!no_card)
                .child(theme::hint(
                    s.conversation_theme(),
                    "Choose a character to start chatting.",
                ))
                .child(theme::primary(
                    s.conversation_theme(),
                    "mobile-choose-character",
                    "Choose a character",
                    |s| {
                        s.navigate(Screen::Cards);
                    },
                )),
        );
    if !tablet {
        conversation = conversation
            .clip_fade(0.0, 24.0, 0.0, 0.0)
            .touch_drag_axis(true)
            .claims_drag_axis(true)
            .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| swipe_contacts(s, drag, tx));
    }
    let resize = el()
        .key("mobile-chat-resize")
        .role("separator")
        .label("Resize conversation")
        .pin(Some(chat_left - 24.0), Some(0.0), None, Some(0.0))
        .w(48.0)
        .hidden(!tablet)
        .center()
        .touch_drag_axis(true)
        .on_drag(move |s: &mut State, drag: &mut Drag, _| match drag.phase {
            Phase::Down => drag.data = s.adaptive.chat_width.clamp(320.0, max_chat),
            Phase::Move => s.adaptive.chat_width = (drag.data - drag.dx).clamp(320.0, max_chat),
            Phase::Up if drag.cancelled() => s.adaptive.chat_width = drag.data,
            Phase::Up => s.adaptive.chat_width = (drag.data - drag.dx).clamp(320.0, max_chat),
        })
        .child(el().w(2.0).h(48.0).radius(1.0).fill(s.theme.border));
    let tablet_rail = if tablet {
        rail(s, "mobile-rail").pin(Some(0.0), Some(0.0), None, Some(0.0))
    } else {
        el().key("mobile-rail").hidden(true)
    };
    let workspace = el()
        .key("mobile-workspace")
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().key("mobile-stage")
                .pin(
                    Some(if tablet { RAIL_WIDTH } else { 0.0 }),
                    Some(0.0),
                    Some(if tablet { chat_width } else { 0.0 }),
                    Some(0.0),
                )
                .clip_soft(0.0)
                .on_background_press(|_: &mut State, tx: &mut Tx| tx.blur())
                .child(stage::backdrop(s, cx)),
        )
        .child(tablet_rail)
        .child(conversation)
        .child(resize);
    let mut root = el()
        .key("mobile-root")
        .w_full()
        .h_full()
        .fill(s.theme.bg)
        .on_back_gesture(|s: &mut State, event, tx| {
            if s.chat.input.focused || s.screen == Screen::Chat {
                if matches!(event, BackGestureEvent::Committed) {
                    page_back(s, tx);
                }
                true
            } else {
                false
            }
        })
        .child(
            col()
                .key("mobile-content")
                .pin(Some(safe[3]), Some(safe[0]), Some(safe[1]), Some(bottom))
                .min_h(0.0)
                .child(header(s))
                .child(workspace),
        );
    if s.chat.input.focused || s.screen == Screen::Chat {
        root = root.on_escape(|s: &mut State, tx: &mut Tx| {
            if !tx.key_repeat() {
                page_back(s, tx);
            }
        });
    }
    // Keep the popup outside the conversation's clip and inside the safe/IME boundary.
    root = chat::add::overlay(s, root);
    if let Some(kind) = s.adaptive.overlay {
        root = root.child(overlay(s, kind, (window_w, window_h), safe, bottom));
    }
    root
}

#[cfg(feature = "ui-test")]
pub(crate) fn seed(s: &mut State, scene: &str) {
    if matches!(scene, "phone" | "tablet" | "contacts" | "drawer") {
        s.mobile = true;
        s.screen = Screen::Stage;
        s.adaptive = Mobile::default();
        s.adaptive.overlay = match scene {
            "contacts" => Some(Overlay::Contacts),
            "drawer" => Some(Overlay::Menu),
            _ => None,
        };
        if s.adaptive.overlay.is_some() {
            stage::pause(s, true);
        }
    }
}
