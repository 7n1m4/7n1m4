// SPDX-License-Identifier: MIT

//! Local voice profiles. The saved playback route, an editable copy and the
//! spoken-text sample have separate lifetimes; preview never opens an engine.

use anima_core::providers::is_retired_provider_id;
use anima_runtime::{
    RuntimeHandle,
    settings::{
        VoiceProfile, VoiceProfileError, VoiceProfileRead, VoiceProfiles, valid_voice_profile_id,
    },
    voice::{
        BracketAction, CodeBlockAction, LegacyMode, LinkMode, UstOptions, apply_ust,
        is_virtual_provider,
    },
};
use rune::{El, TextEdit, Tx, col, row, text};

use super::{Panel, ROUTE, STUDIO};
use crate::{
    Screen, State,
    theme::{self, Selected, Theme},
};

const MISSING: &str =
    "This voice profile was removed. Your edits are still here. Cancel to return to the list.";
const ROUTE_PENDING: &str =
    "Save or discard your voice choice edits in Voice settings before choosing a profile.";

#[derive(Default)]
pub(super) struct Profiles {
    saved: Option<VoiceProfiles>,
    load_error: Option<String>,
    draft: Option<Box<Draft>>,
    confirming: bool,
    reloading: bool,
    error: Option<String>,
    failed_write: bool,
    status: Option<&'static str>,
    return_key: Option<String>,
    preview_version: u64,
    preview_running: bool,
    #[cfg(feature = "ui-test")]
    open_selected: bool,
}

impl Profiles {
    pub(super) fn editing(&self) -> bool {
        self.draft.is_some()
    }

    pub(super) fn cancel_read(&mut self) {
        self.reloading = false;
    }

    fn get(&self, id: &str) -> Option<&VoiceProfile> {
        self.saved.as_ref()?.profiles.iter().find(|p| p.id == id)
    }

    fn dismiss(&mut self) {
        self.error = None;
        self.failed_write = false;
        self.status = None;
    }

    fn close(&mut self) {
        if let Some(d) = self.draft.take() {
            self.return_key = Some(
                d.original
                    .as_ref()
                    .filter(|profile| self.get(&profile.id).is_some())
                    .map_or_else(
                        || "voice-profile-add".to_owned(),
                        |profile| format!("voice-profile-edit-{}", profile.id),
                    ),
            );
        }
        self.dismiss();
        self.confirming = false;
        self.reloading = false;
    }
}

struct Draft {
    // Keep the exact opaque revision from Edit through Save/Delete, even when
    // a later invalidation refreshes the list behind this form.
    original: Option<VoiceProfile>,
    id: TextEdit,
    name: TextEdit,
    provider: TextEdit,
    model: TextEdit,
    voice: TextEdit,
    ust: UstOptions,
    tilde: TextEdit,
    custom_start: TextEdit,
    custom_end: TextEdit,
    strip_chars: TextEdit,
    advanced: bool,
    sample: TextEdit,
    preview: Option<Result<String, &'static str>>,
}

impl Draft {
    fn new(original: Option<VoiceProfile>) -> Self {
        let field =
            |get: fn(&VoiceProfile) -> &str| TextEdit::new(original.as_ref().map_or("", get));
        let ust = original.as_ref().map(|p| p.ust.clone()).unwrap_or_default();
        Self {
            id: field(|p| &p.id),
            name: field(|p| &p.name),
            provider: field(|p| &p.base_provider),
            model: field(|p| &p.base_model),
            voice: field(|p| &p.base_voice),
            tilde: TextEdit::new(ust.tilde_replacement.as_deref().unwrap_or_default()),
            custom_start: TextEdit::new(&ust.custom_bracket_start),
            custom_end: TextEdit::new(&ust.custom_bracket_end),
            strip_chars: TextEdit::new(&ust.legacy_custom_strip_chars),
            ust,
            original,
            advanced: false,
            sample: TextEdit::new("Hello~ *smiles*"),
            preview: None,
        }
    }

    fn profile(&self) -> VoiceProfile {
        VoiceProfile {
            id: self.id.text.clone(),
            name: self.name.text.clone(),
            base_provider: self.provider.text.clone(),
            base_model: self.model.text.clone(),
            base_voice: self.voice.text.clone(),
            ust: self.ust.clone(),
            ..VoiceProfile::default()
        }
    }
}

fn draft(s: &mut State) -> &mut Draft {
    s.voice
        .profiles
        .draft
        .as_deref_mut()
        .expect("profile fields mount only in the editor")
}

/// Refresh just speech on a settings invalidation. This must not revoke a
/// pending microphone request or change its captured listening route.
pub(crate) fn speech_changed(s: &mut State) {
    if !s.interactive() || s.screen != Screen::Voice || s.voice.saving[0] || s.voice.speech_loading
    {
        return;
    }
    s.voice.speech_generation = s.voice.speech_generation.wrapping_add(1);
    let generation = s.voice.speech_generation;
    s.voice.speech_loading = true;
    s.task(
        |h| async move { h.voice_profile_settings().await },
        move |s, result| {
            let v = &mut s.voice;
            if generation != v.speech_generation {
                return;
            }
            v.speech_loading = false;
            // Invalidations join the outstanding read. Only a commit that
            // raced its snapshot, or lost history, needs a trailing read.
            let saved = match result.and_then(VoiceProfileRead::into_current) {
                Ok(None) => {
                    speech_changed(s);
                    return;
                }
                Ok(Some((speech, profiles))) => {
                    if std::mem::take(&mut v.resetting_route) {
                        v.dirty[0] &= !ROUTE;
                    }
                    v.install_speech(speech);
                    profiles.map_err(|error| error.to_string())
                }
                Err(_) => {
                    v.resetting_route = false;
                    v.speech_ready = false;
                    v.load_errors[0] = true;
                    Err("Voice profiles couldn’t be read. Reload to try again.".into())
                }
            };
            let p = &mut v.profiles;
            let reload = std::mem::take(&mut p.reloading);
            match saved {
                Ok(saved) => {
                    if p.saved.as_ref() != Some(&saved) {
                        p.status = None;
                    }
                    p.saved = Some(saved);
                    p.load_error = None;
                }
                Err(error) => {
                    p.saved = None;
                    p.load_error = Some(error);
                    return;
                }
            }
            // Only an explicit discard may replace the current edit. A missing
            // record is never reinterpreted as a new profile with the old ID.
            if reload && let Some(original) = p.draft.as_ref().and_then(|d| d.original.as_ref()) {
                match p.get(&original.id).cloned() {
                    Some(profile) => open(s, Some(profile)),
                    None => p.error = Some(MISSING.into()),
                }
                return;
            }
            #[cfg(feature = "ui-test")]
            if std::mem::take(&mut p.open_selected)
                && let Some(id) = p
                    .saved
                    .as_ref()
                    .and_then(|saved| saved.selected_id.as_deref())
                && let Some(profile) = p.get(id).cloned()
            {
                open(s, Some(profile));
                return;
            }
            if !p.preview_running && p.draft.as_ref().is_some_and(|d| d.preview.is_none()) {
                preview(s);
            }
        },
    );
}

pub(super) fn restore_route(s: &mut State) {
    s.voice.resetting_route = true;
    s.voice.error = None;
    speech_changed(s);
}

fn open(s: &mut State, original: Option<VoiceProfile>) {
    let p = &mut s.voice.profiles;
    p.dismiss();
    p.draft = Some(Box::new(Draft::new(original)));
    p.confirming = false;
    p.return_key = None;
    preview(s);
}

fn edit(s: &mut State, id: &str) {
    if let Some(profile) = s.voice.profiles.get(id).cloned() {
        open(s, Some(profile));
    }
}

fn reload(s: &mut State) {
    s.voice.profiles.reloading = true;
    speech_changed(s);
}

/// Back dismisses the destructive decision before the underlying form. An
/// accepted write can be left, not cancelled, and keeps its original target.
pub(crate) fn back(s: &mut State) -> bool {
    if s.voice.panel != Panel::Profiles || s.voice.saving[0] {
        return false;
    }
    let p = &mut s.voice.profiles;
    if p.confirming {
        p.confirming = false;
        p.dismiss();
        p.return_key = Some("voice-profile-delete".into());
    } else if p.editing() {
        p.close();
    } else if p.failed_write {
        p.dismiss();
    } else {
        return false;
    }
    true
}

/// A failed confirmed change must remain recoverable even across a close.
pub(crate) fn profile_failed(s: &State) -> bool {
    s.voice.profiles.failed_write
}

/// The host retired prior read callbacks. Refresh will restart any outstanding
/// local preview after the normal interactive task epoch has resumed.
pub(crate) fn recover_profiles(s: &mut State) {
    s.voice.panel = Panel::Profiles;
    let p = &mut s.voice.profiles;
    p.reloading = false;
    p.preview_running = false;
    p.return_key = None;
}

#[cfg(feature = "ui-test")]
pub(crate) fn open_profiles(s: &mut State) {
    s.voice.panel = Panel::Profiles;
    s.voice.profiles.open_selected = true;
}

#[cfg(feature = "ui-test")]
pub(crate) fn profiles_ready(s: &State) -> bool {
    let v = &s.voice;
    let p = &v.profiles;
    s.screen == Screen::Voice
        && v.panel == Panel::Profiles
        && v.loading.is_none()
        && !v.speech_loading
        && p.draft.as_ref().is_some_and(|d| {
            d.preview.as_ref().is_some_and(Result::is_ok)
                && d.original.as_ref().is_some_and(|row| {
                    p.saved.as_ref().and_then(|s| s.selected_id.as_ref()) == Some(&row.id)
                })
        })
}

// Keep at most one regex pass in flight. Edits supersede its result, and only
// the latest sample and options are copied when a worker becomes available.
fn preview(s: &mut State) {
    let p = &mut s.voice.profiles;
    let Some(d) = &mut p.draft else { return };
    p.preview_version = p.preview_version.wrapping_add(1);
    d.preview = None;
    if p.preview_running {
        return;
    }
    if d.sample.text.chars().nth(512).is_some() || d.tilde.text.chars().nth(128).is_some() {
        d.preview = Some(Err(
            "Preview up to 512 characters with a tilde phrase of up to 128 characters.",
        ));
        return;
    }
    p.preview_running = true;
    let version = p.preview_version;
    let sample = d.sample.text.clone();
    let options = d.ust.clone();
    s.task(
        move |_| async move {
            tokio::task::spawn_blocking(move || apply_ust(&sample, Some(&options))).await
        },
        move |s, result| {
            let p = &mut s.voice.profiles;
            p.preview_running = false;
            if version != p.preview_version {
                preview(s);
            } else if let Some(d) = &mut p.draft {
                d.preview = Some(match result {
                    Ok(output) if output.trim().is_empty() => {
                        Err("No speakable text, or the result is too large.")
                    }
                    Ok(output) if output.chars().nth(2048).is_some() => {
                        Err("The result is too long to preview. Try a shorter sample.")
                    }
                    Ok(output) => Ok(output),
                    Err(_) => Err("Could not preview this sample. Edit the text to try again."),
                });
            }
        },
    );
}

fn commit<F>(
    s: &mut State,
    status: &'static str,
    write: impl FnOnce(RuntimeHandle) -> F + Send + 'static,
) where
    F: Future<Output = Result<VoiceProfiles, VoiceProfileError>> + Send + 'static,
{
    let v = &mut s.voice;
    if v.saving[0] || v.profiles.reloading || v.profiles.saved.is_none() {
        return;
    }
    v.profiles.dismiss();
    v.begin_speech_write();
    s.task(write, move |s, result| {
        let v = &mut s.voice;
        v.saving[0] = false;
        match result {
            Ok(saved) => {
                if v.dirty[0] & ROUTE == 0 {
                    v.install_route(
                        saved.active_provider.clone(),
                        saved.active_model.clone(),
                        saved.voice.clone(),
                    );
                }
                v.profiles.saved = Some(saved);
                v.profiles.close();
                // The runtime already revoked the old route at commit. A later
                // playback (including one started after Back) is not ours to stop.
                v.profiles.status = Some(status);
            }
            Err(error) => {
                v.profiles.failed_write = true;
                v.profiles.error = Some(error.to_string());
            }
        }
        speech_changed(s);
    });
}

fn save(s: &mut State) {
    let d = draft(s);
    let id = &d.id.text;
    if !valid_voice_profile_id(id) {
        let error = if id.trim().is_empty() {
            VoiceProfileError::EmptyId
        } else {
            VoiceProfileError::InvalidId
        };
        s.voice.profiles.error = Some(error.to_string());
        return;
    }
    if is_retired_provider_id(&d.provider.text) {
        s.voice.profiles.error = Some(super::RETIRED_SPEECH.into());
        return;
    }
    let profile = d.profile();
    let expected = d.original.clone();
    commit(s, "Voice profile saved.", move |h| async move {
        match expected {
            Some(old) => h.edit_voice_profile(old, profile).await,
            None => h.create_voice_profile(profile).await,
        }
    });
}

fn select(s: &mut State, id: &str) {
    if s.voice.dirty[0] & ROUTE != 0 {
        s.voice.profiles.error = Some(ROUTE_PENDING.into());
        return;
    }
    if let Some(profile) = s.voice.profiles.get(id).cloned() {
        commit(s, "Playback voice selected.", move |h| async move {
            h.select_voice_profile(profile).await
        });
    }
}

fn delete(s: &mut State) {
    if s.voice.profiles.confirming
        && let Some(profile) = draft(s).original.clone()
    {
        commit(s, "Voice profile deleted.", move |h| async move {
            h.delete_voice_profile(profile).await
        });
    }
}

fn actions() -> El {
    row().w_full().min_w(0.).flex_wrap().gap(8.)
}

fn card(t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.)
        .gap(12.)
        .padding(12.)
        .radius(12.)
        .fill(t.surface)
}

fn list(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let p = &v.profiles;
    let mut body = super::section(t, "Voice profiles").key("voice-profile-list")
        .child(theme::hint(t, "Save a voice and its speech rules here. Choose Use voice to change playback without changing Your profile. Nothing plays automatically."));
    let Some(saved) = &p.saved else { return body };
    if is_virtual_provider(&saved.active_provider) && saved.selected_id.is_none() {
        body = body.child(theme::hint(t, "The saved playback profile is missing or ambiguous. Choose another voice or change Voice settings.")
            .key("voice-profile-missing").role("alert").color(t.danger));
    }
    if v.dirty[0] & ROUTE != 0 {
        body = body.child(
            theme::hint(t, ROUTE_PENDING)
                .key("voice-profile-route-pending")
                .role("status"),
        );
    }
    body = body.child(theme::primary(
        t,
        "voice-profile-add",
        "Add voice profile",
        |s| open(s, None),
    ));
    if saved.profiles.is_empty() {
        body = body.child(theme::hint(t, "No voice profiles yet."));
    }
    for profile in &saved.profiles {
        let id = &profile.id;
        let selected = saved.selected_id.as_ref() == Some(id);
        let mut item = card(t).key(format!("voice-profile-row-{id}"));
        if !profile.name.is_empty() {
            item = item.child(
                text(&profile.name)
                    .font(t.kit.ty.ui_medium)
                    .color(t.text)
                    .wrap(),
            );
        }
        item = item.child(theme::hint(t, &format!("ID · {id}")));
        if selected {
            item = item.child(
                theme::hint(t, "Selected for playback").key(format!("voice-profile-current-{id}")),
            );
        }
        let retired = is_retired_provider_id(&profile.base_provider);
        if retired {
            item = item.child(theme::hint(t, "This provider is no longer available. Edit the profile to choose another provider."));
        } else if profile.base_voice.is_empty() || profile.base_provider.is_empty() {
            item = item.child(theme::hint(
                t,
                "Edit this profile to add a provider and voice.",
            ));
        } else {
            item = item.child(theme::hint(
                t,
                &format!("{} · {}", profile.base_provider, profile.base_voice),
            ));
        }
        let edit_id = id.clone();
        let use_id = id.clone();
        item = item.child(
            actions()
                .child(
                    theme::button(t, &format!("voice-profile-edit-{id}"), "Edit", move |s| {
                        edit(s, &edit_id)
                    })
                    .label(format!("Edit voice profile {id}")),
                )
                .child(
                    theme::button(
                        t,
                        &format!("voice-profile-use-{id}"),
                        "Use voice",
                        move |s| select(s, &use_id),
                    )
                    .label(format!("Use voice profile {id} for playback"))
                    .selected(selected)
                    .disabled(
                        retired
                            || v.dirty[0] & ROUTE != 0
                            || (selected && saved.active_provider == STUDIO && saved.voice == *id),
                    ),
                ),
        );
        body = body.child(item);
    }
    body.disabled(v.saving[0] || v.resetting_route)
}

fn switch(t: &Theme, key: &str, label: &str, checked: bool, set: fn(&mut UstOptions, bool)) -> El {
    row()
        .w_full()
        .min_w(0.)
        .gap(8.)
        .center_y()
        .child(
            text(label)
                .font(t.kit.ty.ui_medium)
                .color(t.text)
                .wrap()
                .grow(1.)
                .min_w(0.),
        )
        .child(
            theme::button(t, key, if checked { "On" } else { "Off" }, move |s| {
                set(&mut draft(s).ust, !checked);
                preview(s);
            })
            .role("switch")
            .label(label)
            .checked(checked),
        )
}

fn choices<T: Copy + Eq + 'static>(
    t: &Theme,
    key: &str,
    label: &str,
    value: T,
    values: &[(T, &str, &str)],
    set: fn(&mut UstOptions, T),
) -> El {
    let mut buttons = actions();
    for &(option, suffix, name) in values {
        let key = format!("voice-profile-{key}-{suffix}");
        let press = move |s: &mut State| {
            set(&mut draft(s).ust, option);
            preview(s);
        };
        let button = if option == value {
            theme::primary(t, &key, name, press)
        } else {
            theme::button(t, &key, name, press)
        };
        buttons = buttons.child(
            button
                .selected(option == value)
                .label(format!("{label} · {name}")),
        );
    }
    col()
        .w_full()
        .gap(6.)
        .child(theme::hint(t, label))
        .child(buttons)
}

const BRACKETS: &[(Option<BracketAction>, &str, &str)] = &[
    (None, "auto", "Auto"),
    (Some(BracketAction::Mute), "mute", "Mute"),
    (Some(BracketAction::Flatten), "flatten", "Flatten"),
    (Some(BracketAction::PassThrough), "pass", "Keep"),
    (Some(BracketAction::Ignore), "ignore", "Ignore"),
    (Some(BracketAction::Token), "token", "Token"),
];

fn advanced(t: &Theme, d: &Draft) -> El {
    let u = &d.ust;
    let mut body = card(t)
        .child(theme::hint(t, "Mute skips the whole aside. Flatten keeps the words. Token marks a cue. Auto uses the legacy policy unless another bracket has an explicit rule."))
        .child(choices(t, "asterisks", "Asterisks · *…*", u.asterisks, BRACKETS, |u, value| u.asterisks = value))
        .child(choices(t, "square", "Square brackets · […]", u.square_brackets, BRACKETS, |u, value| u.square_brackets = value))
        .child(choices(t, "parentheses", "Parentheses · (…)", u.parentheses, BRACKETS, |u, value| u.parentheses = value))
        .child(choices(t, "angle", "Angle brackets · <…>", u.angle_brackets, BRACKETS, |u, value| u.angle_brackets = value))
        .child(switch(t, "voice-profile-custom", "Custom delimiters", u.custom_bracket_enabled, |u, value| u.custom_bracket_enabled = value));
    if u.custom_bracket_enabled {
        body = body
            .child(theme::field_changed(
                t,
                "voice-profile-start",
                "Opening delimiter",
                &d.custom_start,
                |s| &mut draft(s).custom_start,
                |s, _| {
                    let d = draft(s);
                    d.ust.custom_bracket_start.clone_from(&d.custom_start.text);
                    preview(s);
                },
            ))
            .child(theme::field_changed(
                t,
                "voice-profile-end",
                "Closing delimiter",
                &d.custom_end,
                |s| &mut draft(s).custom_end,
                |s, _| {
                    let d = draft(s);
                    d.ust.custom_bracket_end.clone_from(&d.custom_end.text);
                    preview(s);
                },
            ))
            .child(choices(
                t,
                "custom",
                "Custom pair",
                Some(u.custom_bracket_action),
                &BRACKETS[1..],
                |u, value| {
                    if let Some(action) = value {
                        u.custom_bracket_action = action;
                    }
                },
            ));
    }
    body = body
        .child(choices(
            t,
            "links",
            "Markdown links",
            u.links,
            &[
                (LinkMode::ExtractText, "label", "Label"),
                (LinkMode::Mute, "mute", "Mute"),
                (LinkMode::Raw, "raw", "Raw"),
            ],
            |u, value| u.links = value,
        ))
        .child(choices(
            t,
            "code",
            "Code blocks in preview",
            u.code_blocks,
            &[
                (CodeBlockAction::Mute, "mute", "Mute"),
                (CodeBlockAction::PassThrough, "pass", "Keep"),
                (CodeBlockAction::Ignore, "ignore", "Ignore"),
            ],
            |u, value| u.code_blocks = value,
        ))
        .child(choices(
            t,
            "legacy",
            "Legacy bracket policy",
            u.legacy_mode,
            &[
                (None, "auto", "Default"),
                (Some(LegacyMode::Mute), "mute", "Mute"),
                (Some(LegacyMode::Flatten), "flatten", "Flatten"),
                (Some(LegacyMode::Custom), "custom", "Custom"),
            ],
            |u, value| u.legacy_mode = value,
        ));
    if u.legacy_mode == Some(LegacyMode::Custom) {
        body = body.child(theme::field_changed(
            t,
            "voice-profile-strip",
            "Characters to omit",
            &d.strip_chars,
            |s| &mut draft(s).strip_chars,
            |s, _| {
                let d = draft(s);
                d.ust
                    .legacy_custom_strip_chars
                    .clone_from(&d.strip_chars.text);
                preview(s);
            },
        ));
    }
    body.child(switch(
        t,
        "voice-profile-html",
        "Remove HTML tags",
        u.strip_html,
        |u, v| u.strip_html = v,
    ))
    .child(switch(
        t,
        "voice-profile-pauses",
        "Clean up list and heading markers",
        u.normalize_block_pauses,
        |u, v| u.normalize_block_pauses = v,
    ))
    .child(switch(
        t,
        "voice-profile-math",
        "Protect math operators",
        u.preserve_math_operators,
        |u, v| u.preserve_math_operators = v,
    ))
    .child(switch(
        t,
        "voice-profile-emoji",
        "Remove emoji",
        u.strip_emojis,
        |u, v| u.strip_emojis = v,
    ))
    .child(switch(
        t,
        "voice-profile-symbols",
        "Remove symbols before tilde replacement",
        u.strip_symbols,
        |u, v| u.strip_symbols = v,
    ))
}

fn sample(t: &Theme, d: &Draft) -> El {
    let u = &d.ust;
    let mut body = card(t)
        .child(switch(
            t,
            "voice-profile-ust",
            "Speech cleanup (UST)",
            u.enabled,
            |u, v| u.enabled = v,
        ))
        .child(theme::field_changed(
            t,
            "voice-profile-sample",
            "Try some text",
            &d.sample,
            |s| &mut draft(s).sample,
            |s, _| preview(s),
        ))
        .child(theme::hint(
            t,
            "Spoken text · silent preview, no audio sent",
        ));
    let output = match &d.preview {
        Some(Ok(sample)) => text(sample)
            .font(t.kit.ty.body_medium)
            .color(t.text)
            .wrap()
            .key("voice-profile-preview"),
        Some(Err(message)) => theme::hint(t, message).key("voice-profile-no-preview"),
        None => theme::hint(t, "Preparing preview…").key("voice-profile-preview-pending"),
    };
    body = body.child(output.role("status"));
    if !u.enabled {
        body = body.child(theme::hint(
            t,
            "Cleanup is off. Rules are kept but won’t change this text.",
        ));
    }
    body.child(theme::field_changed(
        t,
        "voice-profile-tilde",
        "Say ~ as",
        &d.tilde,
        |s| &mut draft(s).tilde,
        |s, _| {
            let d = draft(s);
            d.ust.tilde_replacement = Some(d.tilde.text.clone());
            preview(s);
        },
    ))
    .child(
        choices(
            t,
            "tilde",
            "When the phrase is blank",
            u.tilde_replacement.is_none(),
            &[(true, "keep", "Keep ~"), (false, "omit", "Omit ~")],
            |u, keep| u.tilde_replacement = (!keep).then(String::new),
        )
        .disabled(!d.tilde.text.is_empty()),
    )
}

fn editor(s: &State, d: &Draft) -> El {
    let t = &s.theme;
    let p = &s.voice.profiles;
    let editing = d.original.is_some();
    let busy = s.voice.saving[0] || p.reloading;
    let mut body = super::section(
        t,
        if editing {
            "Edit voice profile"
        } else {
            "New voice profile"
        },
    )
    .key("voice-profile-editor");
    if editing {
        body = body.child(
            theme::hint(t, &format!("Profile ID · {}", d.id.text)).key("voice-profile-fixed-id"),
        );
    } else {
        body = body.child(theme::id_field(
            t,
            "voice-profile-id",
            "Profile ID · permanent",
            &d.id,
            |s| &mut draft(s).id,
        ));
    }
    body = body
        .child(theme::field(
            t,
            "voice-profile-name",
            "Display name",
            &d.name,
            |s| &mut draft(s).name,
        ))
        .child(sample(t, d))
        .child(
            theme::button(
                t,
                "voice-profile-advanced",
                if d.advanced {
                    "Hide speech rules"
                } else {
                    "More speech rules"
                },
                |s| {
                    let d = draft(s);
                    d.advanced = !d.advanced;
                },
            )
            .selected(d.advanced),
        );
    if d.advanced {
        body = body.child(advanced(t, d));
    }
    body = body.child(theme::title(t, "Playback source"))
        .child(theme::hint(t, "Use a saved speech account and its voice ID. Saving doesn’t test the provider or turn on speech."))
        .child(theme::id_field(t, "voice-profile-provider", "Provider / account ID", &d.provider, |s| &mut draft(s).provider))
        .child(theme::id_field(t, "voice-profile-model", "Model (if required)", &d.model, |s| &mut draft(s).model))
        .child(theme::id_field(t, "voice-profile-voice", "Provider voice ID", &d.voice, |s| &mut draft(s).voice));
    let mut controls = actions()
        .child(
            theme::primary(
                t,
                "voice-profile-save",
                if s.voice.saving[0] {
                    "Saving…"
                } else {
                    "Save profile"
                },
                save,
            )
            .disabled(p.saved.is_none()),
        )
        .child(theme::button(t, "voice-profile-cancel", "Cancel", |s| {
            back(s);
        }));
    if editing {
        controls = controls
            .child(theme::button(
                t,
                "voice-profile-reload",
                "Discard edits and reload",
                reload,
            ))
            .child(
                theme::button(t, "voice-profile-delete", "Delete profile…", |s| {
                    s.voice.profiles.confirming = true;
                })
                .disabled(p.saved.is_none()),
            );
    }
    body.child(controls).disabled(busy)
}

fn confirmation(s: &State, d: &Draft) -> El {
    let t = &s.theme;
    card(t).key("voice-profile-confirmation")
        .child(theme::title(t, "Delete this voice profile?"))
        .child(text(&d.id.text).color(t.text).wrap())
        .child(theme::hint(t, "The saved profile and its speech rules will be permanently removed. This cannot be undone."))
        .child(actions()
            .child(theme::button(t, "voice-profile-keep", "Cancel", |s| { back(s); }))
            .child(theme::primary(t, "voice-profile-confirm", "Delete", delete).disabled(s.voice.profiles.saved.is_none())))
        .disabled(s.voice.saving[0])
}

fn mount(s: &mut State, tx: &mut Tx) {
    let p = &mut s.voice.profiles;
    if let Some(key) = p.return_key.take() {
        tx.scroll_into_view(key.clone());
        tx.return_focus(key, tx.focus_visible());
    } else if p.failed_write {
        tx.scroll_into_view("voice-profile-error");
        tx.focus("voice-back", tx.focus_visible());
    } else if p.confirming {
        tx.scroll_into_view("voice-profile-keep");
        tx.focus("voice-profile-keep", tx.focus_visible());
    } else if p.editing() {
        tx.scroll_to_instant("voice-scroll", 0., 0.);
        tx.focus("voice-back", tx.focus_visible());
    }
}

pub(super) fn view(s: &State) -> El {
    let p = &s.voice.profiles;
    let t = &s.theme;
    // The Voice page inserts and removes a loading notice before this subtree.
    // Keep the editor mounted so a refresh cannot repeat its initial focus/scroll.
    let mut body = col().key("voice-profiles").w_full().gap(12.);
    if let Some(message) = &p.load_error {
        body = body
            .child(
                theme::hint(t, message)
                    .key("voice-profile-load-error")
                    .role("alert")
                    .color(t.danger),
            )
            .child(theme::button(
                t,
                "voice-profile-retry",
                "Retry loading",
                speech_changed,
            ));
    }
    if let Some(message) = &p.error {
        body = body.child(
            theme::hint(t, message)
                .key("voice-profile-error")
                .role("alert")
                .color(t.danger)
                .on_mount(|_: &mut State, tx| tx.scroll_into_view("voice-profile-error")),
        );
        if !p.editing() {
            body = body.child(theme::button(t, "voice-profile-dismiss", "Dismiss", |s| {
                s.voice.profiles.dismiss()
            }));
        }
    } else if let Some(status) = p.status {
        body = body.child(
            theme::hint(t, status)
                .key("voice-profile-status")
                .role("status")
                .on_mount(|_: &mut State, tx| tx.scroll_into_view("voice-profile-status")),
        );
    }
    let panel = match &p.draft {
        Some(d) if p.confirming => confirmation(s, d),
        Some(d) => editor(s, d),
        None => list(s),
    };
    body.child(panel.on_mount(mount))
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_core::settings::SpeechSettings;
    use std::time::{Duration, Instant};

    fn until(ui: &mut rune::Runtime<State>, ready: impl Fn(&rune::Runtime<State>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            if ready(ui) {
                return;
            }
            assert!(Instant::now() < deadline, "{}", ui.accessibility_json());
            std::thread::yield_now();
        }
    }

    fn preview_is(ui: &rune::Runtime<State>, expected: &str) -> bool {
        ui.elements().iter().any(|item| {
            !item.exiting
                && item.key.as_deref() == Some("voice-profile-preview")
                && item.text.as_deref() == Some(expected)
        })
    }

    fn finish_read(worker: &tokio::runtime::Runtime) {
        // Drive the actual typed acquisition to completion without pumping
        // Rune. Its result is now queued, not yet installed by the editor.
        worker.block_on(async {
            let deadline = Instant::now() + Duration::from_secs(5);
            while worker.metrics().num_alive_tasks() != 0 {
                assert!(Instant::now() < deadline);
                tokio::task::yield_now().await;
            }
        });
    }

    #[test]
    fn three_pending_speech_changes_read_once_and_preview_the_latest_selected_profile() {
        let size = (720., 1100.);
        let mut ui = crate::test_app("voice-profiles", size)
            .headless_runtime(size, rune::Env::new(true, 1.));
        until(&mut ui, |ui| {
            profiles_ready(&ui.state)
                && preview_is(ui, "Hello meow")
                && ui.state.chat.automatic_speech().is_some()
        });
        ui.click("voice-back");
        until(&mut ui, |ui| {
            ui.find("voice-profile-current-cafe").is_some()
                && !ui.state.voice.speech_loading
                && ui.state.chat.automatic_speech().is_some()
        });
        let h = ui.state.runtime_handle().unwrap();
        let enabled = !ui.state.chat.automatic_speech().unwrap();
        // Dispatch two independent invalidations to Voice on a paused executor.
        // Each admitted task reads one projected speech section.
        let worker = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let generation = ui.state.voice.speech_generation;
        let normal = std::mem::replace(&mut ui.state.executor, worker.handle().clone());
        speech_changed(&mut ui.state);
        speech_changed(&mut ui.state);
        ui.state.executor = normal;
        assert_eq!(worker.metrics().num_alive_tasks(), 1);
        assert!(ui.state.voice.speech_loading);

        // Deliver the third via an actual commit while the read is pending.
        // Wait for the shell batch via its independent automatic-speech read.
        ui.state
            .executor
            .block_on(h.update::<SpeechSettings>(move |s| {
                s.enabled = enabled;
                s.voice_profiles[0]["ust"]["tildeReplacement"] = "nyan".into();
            }))
            .unwrap();
        until(&mut ui, |ui| {
            ui.state.chat.automatic_speech() == Some(enabled)
        });
        assert_eq!(worker.metrics().num_alive_tasks(), 1);
        assert_eq!(ui.state.voice.speech_generation, generation + 1);
        finish_read(&worker);
        let normal = std::mem::replace(&mut ui.state.executor, worker.handle().clone());
        ui.frame(0.);
        ui.state.executor = normal;
        assert_eq!(worker.metrics().num_alive_tasks(), 0);
        assert_eq!(ui.state.voice.speech_generation, generation + 1);
        assert!(!ui.state.voice.speech_loading);
        assert!(ui.find("voice-profile-current-cafe").is_some());
        ui.click("voice-profile-edit-cafe");
        until(&mut ui, |ui| preview_is(ui, "Hello nyan"));

        // A committed change *after* acquisition cannot join that snapshot.
        // The outstanding draft stays put; reopening must use the newer row.
        ui.click("voice-profile-ust");
        until(&mut ui, |ui| preview_is(ui, "Hello~ *smiles*"));
        let normal = std::mem::replace(&mut ui.state.executor, worker.handle().clone());
        speech_changed(&mut ui.state);
        ui.state.executor = normal;
        finish_read(&worker);
        ui.state
            .executor
            .block_on(h.update::<SpeechSettings>(|s| {
                s.voice_profiles[0]["ust"]["tildeReplacement"] = "purr".into();
            }))
            .unwrap();
        speech_changed(&mut ui.state);
        until(&mut ui, |ui| {
            let v = &ui.state.voice;
            !v.speech_loading
                && v.profiles
                    .get("cafe")
                    .is_some_and(|p| p.ust.tilde_replacement.as_deref() == Some("purr"))
        });
        assert!(preview_is(&ui, "Hello~ *smiles*"));
        ui.click("voice-back");
        until(&mut ui, |ui| {
            ui.find("voice-profile-current-cafe").is_some()
        });
        ui.click("voice-profile-edit-cafe");
        until(&mut ui, |ui| preview_is(ui, "Hello purr"));
    }
}
