// SPDX-License-Identifier: MIT

use super::{can_submit, send};
use crate::{Screen, State, theme};
use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings};
use anima_runtime::{RuntimeHandle, chat::TurnOutcome};
use rune::{El, col, row};

/// Explicit preferences, not dispatch availability. A saved account can supply
/// its own model, and even a complete selection can point at a removed account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Selection {
    NoProvider,
    NoModel,
    Complete,
    Unreadable,
}

impl Selection {
    fn from_fields(provider: &str, model: &str) -> Self {
        if provider.trim().is_empty() {
            Self::NoProvider
        } else if model.trim().is_empty() {
            Self::NoModel
        } else {
            Self::Complete
        }
    }
}

async fn read(runtime: RuntimeHandle) -> Selection {
    let Ok(saved) = runtime.settings::<ChatProviderSettings>().await else {
        return Selection::Unreadable;
    };
    let selection = Selection::from_fields(&saved.active_provider, &saved.active_model);
    if selection != Selection::NoModel {
        return selection;
    }
    // A custom model overrides a blank picker. The profile editor's chat_choice
    // also enumerates eligible accounts; this hint only needs the two settings.
    match runtime.settings::<ConsciousnessSettings>().await {
        Ok(row) if !row.active_custom_model.trim().is_empty() => Selection::Complete,
        Ok(_) => Selection::NoModel,
        Err(_) => Selection::Unreadable,
    }
}

#[derive(Default)]
pub(super) struct Hint {
    request: u64,
    pending: bool,
    selection: Option<Selection>,
}

impl Hint {
    fn begin(&mut self) -> u64 {
        self.request = self.request.wrapping_add(1);
        self.pending = true;
        self.request
    }

    fn finish(&mut self, request: u64, selection: Selection) {
        if self.request == request {
            self.pending = false;
            self.selection = Some(selection);
        }
    }
}

/// The selection is profile-wide. Transcript and streaming updates reuse it.
pub(super) fn refresh(s: &mut State) {
    if !s.chat.provider_hint.pending && s.chat.provider_hint.selection.is_none() {
        invalidate(s);
    }
}

pub(crate) fn invalidate(s: &mut State) {
    if !s.interactive() {
        return;
    }
    let request = s.chat.provider_hint.begin();
    s.task(read, move |s, selection| {
        s.chat.provider_hint.finish(request, selection);
    });
}

fn can_open(s: &State) -> bool {
    s.interactive()
        && !s.selecting_chat()
        && !s.chat.creating
        && (s.screen != Screen::Providers || s.window_hidden())
}

fn open(s: &mut State) {
    if can_open(s) {
        s.navigate(Screen::Providers);
    }
}

fn missing_reply(s: &State) -> bool {
    s.chat
        .turn
        .as_ref()
        .is_some_and(|turn| turn.outcome == Some(TurnOutcome::MissingProvider))
}

#[cfg(feature = "ui-test")]
pub(crate) fn capture_ready(s: &State) -> bool {
    can_submit(s)
        && !s.chat.session.is_empty()
        && s.chat.restored
        && !s.chat.refresh_busy
        && !s.chat.refresh_again
        && !s.chat.history_error
        && s.chat.error.is_none()
        && !missing_reply(s)
        && !s.chat.provider_hint.pending
        && s.chat.provider_hint.selection == Some(Selection::NoProvider)
        && can_open(s)
}

pub(super) fn view(s: &State) -> Option<El> {
    let t = s.conversation_theme();
    // Keep the accepted message's retry until the user asks for a new reply,
    // even if settings have changed since the original send.
    if missing_reply(s) {
        return Some(
            col()
                .key("chat-provider-setup")
                .role("status")
                .w_full()
                .min_w(0.)
                .padding(12.0)
                .gap(8.0)
                .radius(16.0)
                .fill(t.surface)
                .child(
                    theme::hint(
                        t,
                        "Your message is saved. No chat provider was available for the reply.",
                    )
                    .wrap_anywhere(),
                )
                .child(
                    theme::wrapping_button(
                        t,
                        "chat-open-providers",
                        "Set up a provider",
                        true,
                        open,
                    )
                    .disabled(!can_open(s)),
                )
                .child(
                    theme::wrapping_button(t, "chat-retry-reply", "Try reply again", false, |s| {
                        send(s, true)
                    })
                    .disabled(!can_submit(s)),
                ),
        );
    }
    if s.chat_card_id.is_empty() || s.chat.busy() {
        return None;
    }
    let (key, message) = match s.chat.provider_hint.selection? {
        Selection::NoProvider => ("chat-provider-nudge", "No chat provider configured"),
        Selection::NoModel => ("chat-provider-nudge", "No explicit chat model selected"),
        Selection::Complete => return None,
        Selection::Unreadable => (
            "chat-provider-selection-error",
            "Could not read your chat provider settings.",
        ),
    };
    Some(
        row()
            .key(key)
            .role("status")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(8.0)
            .px(12.0)
            .py(4.0)
            .radius(12.0)
            .fill(t.surface)
            .child(
                theme::hint(t, message)
                    .wrap_anywhere()
                    .min_w(104.0)
                    .grow(1.0)
                    .shrink(),
            )
            .child(
                theme::wrapping_button(
                    t,
                    "chat-provider-nudge-open-settings",
                    "Open provider settings",
                    false,
                    open,
                )
                .disabled(!can_open(s)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_blank_fields_trigger_setup_not_opaque_ids_or_padding() {
        use Selection::{Complete, NoModel, NoProvider};
        for (provider, model, expected) in [
            ("", "", NoProvider),
            ("null", "null", Complete),
            ("openai", "gpt-4o", Complete),
            ("\t", "\n", NoProvider),
            ("-", "-", Complete),
            ("null", "", NoModel),
            ("", "null", NoProvider),
            ("openai", "null", Complete),
            ("null", "gpt-4o", Complete),
            ("openai", "   ", NoModel),
            ("none", "undefined", Complete),
            (" openai", "gpt-4o ", Complete),
            ("  openai  ", "  gpt-4o  ", Complete),
            ("", "gpt-4o", NoProvider),
            ("openai", "", NoModel),
            ("   ", "gpt-4o", NoProvider),
            ("\t\n ", "\r ", NoProvider),
            ("a", "b", Complete),
            ("null", "   ", NoModel),
            ("   ", "null", NoProvider),
            ("0", "0", Complete),
            ("x", "y", Complete),
            (" x ", " y ", Complete),
            ("x", " ", NoModel),
            (" ", "y", NoProvider),
        ] {
            assert_eq!(
                Selection::from_fields(provider, model),
                expected,
                "provider={provider:?}, model={model:?}",
            );
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_blank_selection_cannot_restore_setup_after_a_newer_choice() {
        use std::time::{Duration, Instant};

        let size = (970., 800.);
        let mut ui = crate::test_app("floating", size).headless_runtime(size, rune::Env::default());
        let settle = |ui: &mut rune::Runtime<State>, selection| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                ui.frame(0.);
                let hint = &ui.state.chat.provider_hint;
                if !hint.pending && hint.selection == Some(selection) && can_submit(&ui.state) {
                    return;
                }
                assert!(Instant::now() < deadline, "selection did not settle");
                std::thread::yield_now();
            }
        };
        let visible = |ui: &rune::Runtime<State>| {
            ui.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("chat-provider-nudge"))
        };
        settle(&mut ui, Selection::NoProvider);
        let handle = ui.state.runtime_handle().unwrap();
        // Hold a real read's receipt across a newer settings invalidation.
        let old = ui.state.chat.provider_hint.begin();
        let blank = ui.state.executor.block_on(read(handle.clone()));
        assert_eq!(blank, Selection::NoProvider);
        ui.frame(0.);
        assert!(visible(&ui));
        ui.state
            .executor
            .block_on(handle.update::<ChatProviderSettings>(|row| {
                row.active_provider = "chosen".into();
                row.active_model = "picked-model".into();
            }))
            .unwrap();
        settle(&mut ui, Selection::Complete);
        assert!(!visible(&ui));
        ui.update(|s, _| s.chat.provider_hint.finish(old, blank));
        ui.frame(0.);
        assert!(!visible(&ui));
        assert!(!ui.elements().iter().any(|el| {
            !el.exiting
                && (el.key.as_deref() == Some("chat-provider-nudge-open-settings")
                    || el.text.as_deref() == Some("No chat provider configured"))
        }));
    }
}
