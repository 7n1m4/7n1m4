// SPDX-License-Identifier: MIT

//! Per-provider device preferences. These drafts never select or open an audio device.

use std::collections::HashSet;

use anima_runtime::settings::{HearingDevicePreset, HearingDevicePresets};
use rune::{El, TextEdit, col, row};

use super::{HearingSettings, State, theme};
use crate::theme::Selected;

#[derive(Clone, Copy)]
enum Kind {
    Speech,
    Transcription,
}

impl Kind {
    const fn bit(self) -> u8 {
        1 << (5 + self as u8)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Speech => "Speech",
            Self::Transcription => "Transcription",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Speech => "voice-speech-preset",
            Self::Transcription => "voice-transcription-preset",
        }
    }
}

pub(super) const BOTH: u8 = Kind::Speech.bit() | Kind::Transcription.bit();

struct Row {
    token: u64,
    provider: TextEdit,
    device: TextEdit,
    rate: TextEdit,
    // A present empty device ID is distinct from a missing field in older profiles.
    empty_device: bool,
}

impl Row {
    fn new(token: u64, preset: &HearingDevicePreset) -> Self {
        Self {
            token,
            provider: TextEdit::new(&preset.provider),
            device: TextEdit::new(preset.device_id.as_deref().unwrap_or_default()),
            rate: TextEdit::new(
                preset
                    .sample_rate
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            ),
            empty_device: preset.device_id.as_deref() == Some(""),
        }
    }

    fn parse<'a>(
        &'a self,
        kind: Kind,
        ids: &mut HashSet<&'a str>,
    ) -> Result<HearingDevicePreset, &'static str> {
        let provider = self.provider.text.trim();
        if provider.is_empty() {
            return Err(match kind {
                Kind::Speech => "Speech provider settings provider IDs cannot be empty.",
                Kind::Transcription => {
                    "Transcription provider settings provider IDs cannot be empty."
                }
            });
        }
        if self
            .provider
            .text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
            || !HearingDevicePreset::valid_provider(provider)
        {
            return Err("Use a single provider ID without control characters or private keys.");
        }
        if !ids.insert(provider) {
            return Err(match kind {
                Kind::Speech => "Speech provider settings provider IDs must be unique.",
                Kind::Transcription => {
                    "Transcription provider settings provider IDs must be unique."
                }
            });
        }
        let device_id =
            (!self.device.text.is_empty() || self.empty_device).then(|| self.device.text.clone());
        let rate = self.rate.text.trim();
        let sample_rate = if rate.is_empty() {
            None
        } else {
            let Some(value) = rate
                .parse()
                .ok()
                .filter(HearingDevicePreset::valid_sample_rate)
            else {
                return Err(match kind {
                    Kind::Speech => "Speech provider settings sample rate must be a number.",
                    Kind::Transcription => {
                        "Transcription provider settings sample rate must be a number."
                    }
                });
            };
            Some(value)
        };
        if device_id.is_none() && sample_rate.is_none() {
            return Err("Enter a device ID or a positive sample rate, or remove the preset.");
        }
        Ok(HearingDevicePreset {
            provider: provider.to_owned(),
            device_id,
            sample_rate,
        })
    }
}

#[derive(Default)]
struct Group {
    // Never refresh this comparison base under an unsaved draft.
    original: Vec<HearingDevicePreset>,
    rows: Vec<Row>,
    selected: usize,
    expanded: bool,
    validation: Option<(u64, &'static str)>,
    serial: u64,
}

impl Group {
    fn install(&mut self, saved: Vec<HearingDevicePreset>) {
        self.validation = None;
        let selected = self.rows.get(self.selected).map(|r| r.provider.text.trim());
        self.selected = saved
            .iter()
            .position(|p| Some(p.provider.as_str()) == selected)
            .unwrap_or(0);
        self.rows.clear();
        self.original = saved;
        if self.expanded {
            self.open_rows();
        }
    }

    // No text buffers or undo state for groups the user never opens.
    fn open_rows(&mut self) {
        for preset in &self.original {
            self.serial = self.serial.wrapping_add(1);
            self.rows.push(Row::new(self.serial, preset));
        }
    }

    fn changes(&mut self, kind: Kind) -> Result<Vec<HearingDevicePreset>, &'static str> {
        let mut ids = HashSet::with_capacity(self.rows.len());
        let mut result = Vec::with_capacity(self.rows.len());
        for (index, row) in self.rows.iter().enumerate() {
            match row.parse(kind, &mut ids) {
                Ok(preset) => result.push(preset),
                Err(error) => {
                    self.expanded = true;
                    self.selected = index;
                    self.validation = Some((row.token, error));
                    // A second Save should reveal the same error again, without
                    // replacing the field or losing the user’s selection.
                    self.serial = self.serial.wrapping_add(1);
                    return Err(error);
                }
            }
        }
        Ok(result)
    }

    fn current(&mut self, token: u64) -> Option<&mut Row> {
        self.rows
            .get_mut(self.selected)
            .filter(|r| self.expanded && r.token == token)
    }
}

#[derive(Default)]
pub(super) struct Draft {
    groups: [Group; 2],
    pub(super) failed: u8,
}

impl Draft {
    pub(super) fn clear_validation(&mut self) {
        for group in &mut self.groups {
            group.validation = None;
        }
    }

    pub(super) fn install(&mut self, saved: &HearingSettings, dirty: u8) {
        if dirty & BOTH == BOTH {
            return;
        }
        let rows = HearingDevicePresets::read(saved);
        for (kind, values) in [
            (Kind::Speech, rows.speech),
            (Kind::Transcription, rows.transcription),
        ] {
            if dirty & kind.bit() == 0 {
                self.groups[kind as usize].install(values);
            }
        }
    }

    pub(super) fn changes(
        &mut self,
        dirty: u8,
    ) -> Result<Option<(HearingDevicePresets, HearingDevicePresets)>, &'static str> {
        if dirty & BOTH == 0 {
            return Ok(None);
        }
        let mut original = HearingDevicePresets::default();
        let mut edited = HearingDevicePresets::default();
        for (kind, before, after) in [
            (Kind::Speech, &mut original.speech, &mut edited.speech),
            (
                Kind::Transcription,
                &mut original.transcription,
                &mut edited.transcription,
            ),
        ] {
            if dirty & kind.bit() != 0 {
                let group = &mut self.groups[kind as usize];
                *after = group.changes(kind)?;
                *before = group.original.clone();
            }
        }
        Ok(Some((original, edited)))
    }

    // Rebase subsequent edits only onto our submission, never onto unrelated
    // rows merged by the writer while our draft was open.
    pub(super) fn rebase(&mut self, dirty: u8, submitted: HearingDevicePresets) {
        for (kind, rows) in [
            (Kind::Speech, submitted.speech),
            (Kind::Transcription, submitted.transcription),
        ] {
            if dirty & kind.bit() != 0 {
                self.groups[kind as usize].original = rows;
            }
        }
    }

    pub(super) fn reject(&mut self, dirty: u8) {
        self.failed = dirty & BOTH;
        for kind in [Kind::Speech, Kind::Transcription] {
            if self.failed & kind.bit() != 0 {
                self.groups[kind as usize].expanded = true;
            }
        }
    }
}

fn discard(s: &mut State, mask: u8) {
    let v = &mut s.voice;
    let Some(saved) = &v.hearing else { return };
    v.presets.install(saved, BOTH & !mask);
    v.presets.failed &= !mask;
    v.dirty[1] &= !mask;
    v.edits[1] = v.edits[1].wrapping_add(1);
    v.error = None;
    super::reload(s);
}

/// An unreadable replacement row disables Save but must not trap Quit.
pub(super) fn discard_failed(s: &mut State) {
    let mask = s.voice.presets.failed;
    discard(s, mask);
}

fn group_view(s: &State, kind: Kind) -> El {
    let t = &s.theme;
    let index = kind as usize;
    let group = &s.voice.presets.groups[index];
    let key = kind.key();
    let name = kind.name();
    let dirty = s.voice.dirty[1] & kind.bit() != 0;
    let count = if dirty {
        group.rows.len()
    } else {
        group.original.len()
    };
    let mut body = col().w_full().min_w(0.).gap(8.).child(
        theme::button(
            t,
            &format!("{key}s"),
            &format!("{name} presets · {count}"),
            move |s| {
                let group = &mut s.voice.presets.groups[index];
                group.expanded = !group.expanded;
                if group.expanded && group.rows.is_empty() && !dirty {
                    group.open_rows();
                }
            },
        )
        .selected(group.expanded),
    );
    if dirty {
        body = body.child(theme::hint(t, &format!("Unsaved {name} preset changes")));
    }
    if !group.expanded {
        return body;
    }
    let mut actions = row().w_full().min_w(0.).flex_wrap().gap(8.);
    if let Some(current) = group.rows.get(group.selected) {
        let token = current.token;
        let mut editor = col()
            .key(format!("{key}-editor-{token}"))
            .w_full()
            .min_w(0.)
            .gap(8.);
        if group.rows.len() > 1 {
            editor = editor
                .child(theme::hint(
                    t,
                    &format!(
                        "Editing {name} preset {} of {}",
                        group.selected + 1,
                        group.rows.len()
                    ),
                ))
                .child(
                    row()
                        .w_full()
                        .min_w(0.)
                        .flex_wrap()
                        .gap(8.)
                        .child(
                            theme::button(t, &format!("{key}-previous"), "Previous", move |s| {
                                s.voice.presets.groups[index].selected -= 1;
                            })
                            .disabled(group.selected == 0),
                        )
                        .child(
                            theme::button(t, &format!("{key}-next"), "Next", move |s| {
                                s.voice.presets.groups[index].selected += 1;
                            })
                            .disabled(group.selected + 1 == group.rows.len()),
                        ),
                );
        }
        if let Some((target, message)) = group.validation
            && target == token
            && s.voice.error.is_none()
        {
            editor = editor.child(
                col()
                    .key(format!("{key}-reveal-{}", group.serial))
                    .w_full()
                    .child(
                        rune::text(message)
                            .key("voice-preset-validation")
                            .role("alert")
                            .color(t.danger)
                            .wrap()
                            .on_mount(move |_: &mut State, tx| {
                                tx.scroll_into_view(format!("{key}-editor-{token}"))
                            }),
                    ),
            );
        }
        let field =
            |suffix: &str, label: &str, value: &TextEdit, get: fn(&mut Row) -> &mut TextEdit| {
                theme::id_field_changed_opt(
                    t,
                    &format!("{key}-{suffix}"),
                    label,
                    value,
                    move |s| s.voice.presets.groups[index].current(token).map(get),
                    move |s, _| {
                        if s.voice.presets.groups[index].current(token).is_some() {
                            s.voice.mark(1, kind.bit());
                        }
                    },
                )
            };
        editor = editor
            .child(field(
                "provider",
                &format!("{name} provider ID"),
                &current.provider,
                |r| &mut r.provider,
            ))
            .child(field(
                "device",
                &format!("{name} device ID"),
                &current.device,
                |r| &mut r.device,
            ))
            .child(field(
                "rate",
                &format!("{name} sample rate (Hz)"),
                &current.rate,
                |r| &mut r.rate,
            ));
        body = body.child(editor);
        // Rune resolves a held press by path at release. A renamed or replaced
        // draft must never inherit the former preset's Remove authorization.
        actions = actions.child(
            col()
                .key(format!("{key}-remove-{token}-{}", s.voice.edits[1]))
                .child(
                    theme::button(t, &format!("{key}-remove"), "Remove preset", move |s| {
                        let group = &mut s.voice.presets.groups[index];
                        if group.current(token).is_some() {
                            group.rows.remove(group.selected);
                            group.selected = group.selected.min(group.rows.len().saturating_sub(1));
                            s.voice.mark(1, kind.bit());
                        }
                    })
                    .label(format!("Remove {name} preset")),
                ),
        );
    }
    actions = actions.child(
        theme::tx_button(t, &format!("{key}-add"), "Add preset", move |s, tx| {
            let group = &mut s.voice.presets.groups[index];
            group.serial = group.serial.wrapping_add(1);
            group.selected = group.rows.len();
            group
                .rows
                .push(Row::new(group.serial, &HearingDevicePreset::default()));
            s.voice.mark(1, kind.bit());
            let provider = format!("{key}-provider");
            tx.scroll_into_view(&provider);
            tx.focus(&provider, true);
        })
        .label(format!("Add {name} preset")),
    );
    if dirty {
        actions = actions.child(
            col()
                .key(format!("{key}-discard-{}", s.voice.edits[1]))
                .child(
                    theme::button(
                        t,
                        &format!("{key}-discard"),
                        "Discard preset edits",
                        move |s| discard(s, kind.bit()),
                    )
                    .label(format!("Discard {name} preset edits")),
                ),
        );
    }
    body.child(actions)
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().min_w(0.).gap(8.)
        .child(theme::hint(t, "Device presets are saved preferences only. They don’t switch accounts or system devices, or change 16 kHz microphone capture."));
    if s.voice.presets.failed != 0
        && !s.voice.saving[1]
        && s.voice.error.is_none()
        && s.voice
            .presets
            .groups
            .iter()
            .all(|group| group.validation.is_none())
    {
        body = body.child(rune::text("Could not save listening settings. A preset or account may have changed. Your edits are still here. Check the IDs, retry or discard preset edits.")
            .key("voice-preset-save-error").role("alert").color(t.danger).wrap()
            .on_mount(|_: &mut State, tx| tx.scroll_into_view("voice-preset-save-error")));
    }
    body.child(group_view(s, Kind::Speech))
        .child(group_view(s, Kind::Transcription))
}
