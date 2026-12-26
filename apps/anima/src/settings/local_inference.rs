// SPDX-License-Identifier: MIT

//! GGUF defaults do not select an account. Each form has its own baseline and retry.

use std::str::FromStr;

use anima_core::settings::{ConsciousnessSettings, LocalLlmSettings};
use anima_runtime::settings::SettingsError;
use anima_runtime::settings::local_inference::{ChatChoice, LOCAL_LLM_AVAILABLE, valid_model_path};
use rune::{El, TextEdit, col};

use super::StagePage;
use crate::{Screen, State, theme};

const FAILED_AWAY: &str = "Could not save your changes. Open Local inference to retry.";
const RETRY_PENDING: &str = "A change in Local inference failed. Saving another section…";

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Local,
    Chat,
}

#[derive(Clone, Copy, PartialEq)]
enum ReadError {
    Unavailable,
    Stale,
}

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Editing,
    Saved,
    Failed,
}

struct Form<T, const N: usize> {
    baseline: Option<T>,
    fields: [TextEdit; N],
    edited: bool,
    read_error: Option<ReadError>,
    validation: Option<&'static str>,
    status: Status,
}

impl<T, const N: usize> Default for Form<T, N> {
    fn default() -> Self {
        Self {
            baseline: None,
            fields: std::array::from_fn(|_| TextEdit::default()),
            edited: false,
            read_error: None,
            validation: None,
            status: Status::Editing,
        }
    }
}

impl<T: PartialEq, const N: usize> Form<T, N> {
    fn load(&mut self, result: Result<T, SettingsError>, values: impl FnOnce(&T) -> [String; N]) {
        let Ok(next) = result else {
            self.read_error = Some(ReadError::Unavailable);
            return;
        };
        self.read_error = None;
        if self.baseline.as_ref() == Some(&next) {
            return;
        }
        if self.edited {
            // A fresh selection or new primary must not lend its revision to this draft.
            self.read_error = Some(ReadError::Stale);
            return;
        }
        if self.baseline.is_some() {
            self.status = Status::Editing;
        }
        for (field, text) in self.fields.iter_mut().zip(values(&next)) {
            field.replace_text(text);
        }
        self.baseline = Some(next);
    }

    fn changed(&mut self) {
        self.edited = true;
        self.validation = None;
        if self.status == Status::Saved {
            self.status = Status::Editing;
        }
    }

    fn leave(&mut self, saving: bool) {
        if saving || self.status == Status::Failed {
            for field in &mut self.fields {
                field.focused = false;
            }
        } else {
            *self = Self::default();
        }
    }

    #[cfg(feature = "ui-test")]
    fn ready(&self) -> bool {
        self.baseline.is_some() && self.read_error.is_none() && !self.edited
    }

    fn can_save(&self) -> bool {
        self.edited && self.baseline.is_some() && self.read_error.is_none()
    }

    fn finish(&mut self, saved: bool, announce: bool) {
        if saved {
            *self = Self {
                status: if announce {
                    Status::Saved
                } else {
                    Status::Editing
                },
                ..Self::default()
            };
        } else {
            self.status = Status::Failed;
        }
    }
}

#[derive(Default)]
pub(super) struct Editor {
    local: Form<LocalLlmSettings, 5>,
    chat: Form<ChatChoice, 3>,
    model_owner: String,
    request: u64,
    reading: bool,
    saving: Option<Section>,
    away: bool,
}

impl Editor {
    fn begin_save(&mut self, section: Section) -> u64 {
        self.request = self.request.wrapping_add(1);
        self.reading = false;
        self.saving = Some(section);
        self.request
    }

    fn chat_changed(&mut self) {
        let [provider, model, custom] = &mut self.chat.fields;
        let account = provider.text.trim();
        if account != self.model_owner {
            // Never send a previous account's private model name to another provider.
            account.clone_into(&mut self.model_owner);
            model.replace_text(String::new());
            custom.replace_text(String::new());
        }
        self.chat.changed();
    }

    fn can_open_providers(&self) -> bool {
        self.saving.is_none() && !self.local.edited && !self.chat.edited
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.local_inference.saving.is_some()
}

pub(super) fn save_failed(s: &State) -> bool {
    let editor = &s.settings.local_inference;
    // A retry in flight is drained by Quit. Its sibling still needs recovery.
    (editor.saving != Some(Section::Local) && editor.local.status == Status::Failed)
        || (editor.saving != Some(Section::Chat) && editor.chat.status == Status::Failed)
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    let editor = &s.settings.local_inference;
    !editor.away
        && !editor.reading
        && editor.saving.is_none()
        && editor.local.ready()
        && editor.chat.ready()
}

pub(super) fn open(s: &mut State) {
    if matches!(s.notice.as_deref(), Some(FAILED_AWAY | RETRY_PENDING)) {
        s.notice = None;
    }
    s.settings.local_inference.away = false;
    refresh(s);
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.local_inference;
    editor.away = true;
    editor.request = editor.request.wrapping_add(1);
    editor.reading = false;
    editor.local.leave(editor.saving == Some(Section::Local));
    editor.chat.leave(editor.saving == Some(Section::Chat));
    if !editor.chat.edited {
        editor.model_owner.clear();
    }
    if save_failed(s) && s.interactive() {
        let message = if saving(s) {
            RETRY_PENDING
        } else {
            FAILED_AWAY
        };
        s.notice.get_or_insert_with(|| message.into());
    }
}

pub(super) fn refresh(s: &mut State) {
    if saving(s) || !s.settings.editing(StagePage::LocalInference) {
        return;
    }
    let editor = &mut s.settings.local_inference;
    editor.reading = true;
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { tokio::join!(handle.local_inference(), handle.chat_choice()) },
        move |s, (local, chat)| {
            let editor = &mut s.settings.local_inference;
            if editor.request != request {
                return;
            }
            editor.reading = false;
            editor.local.load(local, |options| {
                [
                    options.model_path.clone(),
                    options.context_size.to_string(),
                    options.temperature.to_string(),
                    options.max_tokens.to_string(),
                    options.gpu_layers.to_string(),
                ]
            });
            editor.chat.load(chat, |choice| {
                let route = &choice.selection;
                [
                    route.active_provider.clone(),
                    route.active_model.clone(),
                    route.active_custom_model.clone(),
                ]
            });
            if !editor.chat.edited {
                editor.chat.fields[0]
                    .text
                    .trim()
                    .clone_into(&mut editor.model_owner);
            }
        },
    );
}

fn number<T: FromStr>(field: &TextEdit, loaded: T) -> Option<T> {
    let text = &field.text;
    if text.len() > 64
        || text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    let text = text.trim();
    if text.is_empty() {
        Some(loaded)
    } else {
        text.parse().ok()
    }
}

fn options(
    fields: &[TextEdit; 5],
    loaded: &LocalLlmSettings,
) -> Result<LocalLlmSettings, &'static str> {
    let [path, context, temperature, tokens, gpu] = fields;
    if !valid_model_path(&path.text) {
        return Err("Enter an absolute path to a local .gguf file, or clear the path.");
    }
    Ok(LocalLlmSettings {
        model_path: path.text.trim().to_owned(),
        context_size: number(context, loaded.context_size)
            .ok_or("Context size must be an integer.")?,
        temperature: number(temperature, loaded.temperature)
            .filter(|value| value.is_finite())
            .ok_or("Temperature must be a number.")?,
        max_tokens: number(tokens, loaded.max_tokens).ok_or("Max tokens must be an integer.")?,
        gpu_layers: number(gpu, loaded.gpu_layers).ok_or("GPU layers must be an integer.")?,
    })
}

fn save_local(s: &mut State) {
    let editor = &mut s.settings.local_inference;
    if editor.saving.is_some() || !editor.local.can_save() {
        return;
    }
    let expected = editor.local.baseline.as_ref().expect("loaded options");
    let next = match options(&editor.local.fields, expected) {
        Ok(next) => next,
        Err(message) => {
            editor.local.validation = Some(message);
            return;
        }
    };
    let expected = expected.clone();
    let visit = editor.begin_save(Section::Local);
    s.task(
        move |handle| async move { handle.update_local_inference(expected, next).await },
        move |s, result| finish(s, visit, result),
    );
}

fn save_chat(s: &mut State) {
    let editor = &mut s.settings.local_inference;
    if editor.saving.is_some() || !editor.chat.can_save() {
        return;
    }
    let [provider, model, custom] = &editor.chat.fields;
    if provider.text.trim().is_empty() {
        editor.chat.validation = Some("Choose a saved chat account first.");
        return;
    }
    let expected = editor.chat.baseline.clone().expect("loaded chat selection");
    let next = ConsciousnessSettings {
        active_provider: provider.text.clone(),
        active_model: model.text.clone(),
        active_custom_model: custom.text.clone(),
    };
    let visit = editor.begin_save(Section::Chat);
    s.task(
        move |handle| async move { handle.update_chat_choice(expected, next).await },
        move |s, result| finish(s, visit, result),
    );
}

fn finish(s: &mut State, visit: u64, result: Result<(), SettingsError>) {
    let editor = &mut s.settings.local_inference;
    // Back invalidates the receipt's announcement, not the write or a rejected sibling.
    let announce = editor.request == visit;
    match editor.saving.take().expect("one pending settings write") {
        Section::Local => editor.local.finish(result.is_ok(), announce),
        Section::Chat => editor.chat.finish(result.is_ok(), announce),
    }
    if !editor.away {
        refresh(s);
    } else if save_failed(s)
        && s.interactive()
        && matches!(s.notice.as_deref(), None | Some(RETRY_PENDING))
    {
        s.notice = Some(FAILED_AWAY.into());
    }
}

fn discard(s: &mut State, section: Section) {
    let editor = &mut s.settings.local_inference;
    if editor.saving.is_some() {
        return;
    }
    match section {
        Section::Local => editor.local = Form::default(),
        Section::Chat => {
            editor.chat = Form::default();
            editor.model_owner.clear();
        }
    }
    refresh(s);
}

type Field = (&'static str, &'static str, fn(&mut State) -> &mut TextEdit);

fn form<T: PartialEq, const N: usize>(
    s: &State,
    section: Section,
    form: &Form<T, N>,
    fields: [Field; N],
) -> El {
    let t = &s.theme;
    let editor = &s.settings.local_inference;
    let busy = editor.saving.is_some();
    let local = section == Section::Local;
    let prefix = if local { "local-llm" } else { "chat-choice" };
    let mut body = col().w_full().gap(10.0);
    if let Some(error) = form.read_error {
        let stale = error == ReadError::Stale;
        let message = match (section, stale) {
            (Section::Local, false) => "Could not load local model settings.",
            (Section::Chat, false) => "Could not load the saved chat selection.",
            (Section::Local, true) => "Local model settings changed. Reload before saving.",
            (Section::Chat, true) => {
                "The selection or saved accounts changed. Reload before saving."
            }
        };
        body = body.child(
            theme::hint(t, message)
                .role("alert")
                .color(t.danger)
                .key(format!(
                    "{prefix}-{}",
                    if stale { "stale" } else { "load-error" }
                )),
        );
        if !stale {
            body = body.child(
                theme::button(t, &format!("{prefix}-retry"), "Retry", refresh).disabled(busy),
            );
        }
    } else if form.baseline.is_none() {
        return body.child(theme::hint(t, "Loading settings…").role("status"));
    }
    if form.baseline.is_none() {
        return body;
    }
    for ((key, label, edit), value) in fields.into_iter().zip(&form.fields) {
        let field = theme::id_field_changed(t, key, label, value, edit, move |s, _| {
            let editor = &mut s.settings.local_inference;
            match section {
                Section::Local => editor.local.changed(),
                Section::Chat => editor.chat_changed(),
            }
        });
        body = body.child(field.disabled(busy || form.read_error.is_some()));
    }
    if form.read_error.is_none() {
        if let Some(error) = form.validation {
            body = body.child(
                theme::hint(t, error)
                    .role("alert")
                    .color(t.danger)
                    .key(format!("{prefix}-validation")),
            );
        } else if form.status == Status::Failed && editor.saving != Some(section) {
            let message = if local {
                "Settings could not be saved."
            } else {
                "Could not save the chat selection. Check the enabled account and model, then retry."
            };
            body = body.child(
                theme::hint(t, message)
                    .role("alert")
                    .color(t.danger)
                    .key(format!("{prefix}-save-error")),
            );
        } else if form.status == Status::Saved {
            let message = if local {
                "Local model settings saved."
            } else {
                "Chat selection saved."
            };
            body = body.child(
                theme::hint(t, message)
                    .role("status")
                    .key(format!("{prefix}-saved")),
            );
        }
    }
    if form.read_error == Some(ReadError::Stale) || form.status == Status::Failed {
        body = body.child(
            theme::button(
                t,
                &format!("{prefix}-reload"),
                "Discard draft and reload",
                move |s| discard(s, section),
            )
            .disabled(busy),
        );
    }
    let label = if editor.saving == Some(section) {
        "Saving…"
    } else if local {
        "Save local model settings"
    } else {
        "Use for chat"
    };
    body.child(
        theme::primary(
            t,
            &format!("{prefix}-save"),
            label,
            if local { save_local } else { save_chat },
        )
        .disabled(busy || !form.can_save()),
    )
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.local_inference;
    let availability = if LOCAL_LLM_AVAILABLE {
        "This build supports llama.cpp. To use GGUF, choose a saved llama-cpp-local account. Saving these settings does not check or load the file."
    } else {
        "Local inference is unavailable in this build. You can still save model settings."
    };
    col().key("local-inference-editor").w_full().gap(12.0)
        .child(theme::title(t, "Local model"))
        .child(theme::hint(t, availability).key("local-llm-availability").role("status"))
        .child(theme::hint(t, "Enter an absolute .gguf file path. AIRI_QT_LLAMA_MODEL takes precedence when set. Saving here does not switch chat accounts."))
        .child(theme::hint(t, "Blank numbers keep their saved values. GPU layers: 0 for CPU only, negative for all layers. A chat request can override temperature and max tokens."))
        .child(form(s, Section::Local, &editor.local, [
            ("local-llm-path", "GGUF model path", |s| &mut s.settings.local_inference.local.fields[0]),
            ("local-llm-context", "Context size", |s| &mut s.settings.local_inference.local.fields[1]),
            ("local-llm-temperature", "Temperature", |s| &mut s.settings.local_inference.local.fields[2]),
            ("local-llm-tokens", "Max tokens", |s| &mut s.settings.local_inference.local.fields[3]),
            ("local-llm-gpu", "GPU layers", |s| &mut s.settings.local_inference.local.fields[4]),
        ]))
        .child(theme::title(t, "Chat account and model"))
        .child(theme::hint(t, "Use an enabled provider ID or provider:instance from Providers. Changing the account clears both model fields. A custom model overrides the model ID."))
        .child(theme::button(t, "chat-choice-providers", "Open Providers", |s| {
            if s.settings.local_inference.can_open_providers() {
                s.navigate(Screen::Providers);
            }
        }).disabled(!editor.can_open_providers()))
        .child(form(s, Section::Chat, &editor.chat, [
            ("chat-choice-provider", "Provider ID", |s| &mut s.settings.local_inference.chat.fields[0]),
            ("chat-choice-model", "Model ID", |s| &mut s.settings.local_inference.chat.fields[1]),
            ("chat-choice-custom", "Custom model (optional)", |s| &mut s.settings.local_inference.chat.fields[2]),
        ]))
}
