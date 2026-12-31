// SPDX-License-Identifier: MIT
//! Stage subtitles are a projection of the selected assistant, not a second turn buffer.

use std::{borrow::Cow, ops::Range};

use anima_core::settings::{CaptionLayoutMode, CaptionsSettings};
use anima_runtime::{
    chat::{TurnOutcome, TurnSnapshot},
    voice::{CAPTION_CHUNK_CHARS, CaptionMode, caption_chunks, caption_sentences, caption_text},
};
use rune::{Align, Cx, El, TextStyle, col, el, text};

use crate::{State, theme::Theme};

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Streaming,
    Initial,
    Playing,
    Stopped,
}

/// Ranges refer to this exact revision of Chat's snapshot, or its marker-free
/// projection if speech actually had to remove something. Never append deltas.
#[derive(Default)]
pub(crate) struct Captions {
    session: String,
    actor: String,
    message: String,
    revision: u64,
    filtered: Option<String>,
    sentences: Vec<Range<usize>>,
    position: (usize, usize),
    phrase: Range<usize>,
    phase: Phase,
}

// Both speech iterators yield slices of the input. Keep their byte boundaries
// rather than re-searching (possibly repeated) phrases or copying every line.
fn span(source: &str, part: &str) -> Range<usize> {
    let start = part.as_ptr().addr() - source.as_ptr().addr();
    start..start + part.len()
}

impl Captions {
    fn matches(&self, turn: &TurnSnapshot) -> bool {
        self.revision == turn.revision
            && self.message == turn.message_id
            && self.session == turn.session_id
            && self.actor == turn.character_id
    }

    fn prepare(&mut self, raw: &str, complete: bool) {
        let clean = caption_text(raw);
        // A borrowed projection may be just the prefix preceding an open
        // marker. Only index the clean slice, relative to its backing string.
        let source = match &clean {
            Cow::Borrowed(_) => raw,
            Cow::Owned(value) => value.as_str(),
        };
        self.sentences.clear();
        self.position = (0, 0);
        self.phrase = 0..0;
        if complete {
            self.phase = Phase::Initial;
            self.sentences
                .extend(caption_sentences(&clean).map(|s| span(source, s)));
        } else {
            self.phase = Phase::Streaming;
            let line = clean.trim();
            if !line.is_empty() {
                self.sentences.push(span(source, line));
                // Until the snapshot is sealed, show the newest words without
                // predicting where the speaker will pause.
                if let Some(tail) = caption_chunks(line, CAPTION_CHUNK_CHARS).last() {
                    self.phrase = span(source, tail);
                }
            }
        }
        self.filtered = match clean {
            Cow::Borrowed(_) => None,
            Cow::Owned(value) => Some(value),
        };
        if complete {
            self.select(raw, 0, 0);
        }
    }

    fn select(&mut self, raw: &str, sentence: usize, chunk: usize) {
        let Some(range) = self.sentences.get(sentence) else {
            return;
        };
        let source = self.filtered.as_deref().unwrap_or(raw);
        // Resume from the last cut for long unbroken sentences. A coalesced
        // meter update can legitimately skip several chunks or sentences.
        let (start, skip) = if sentence == self.position.0 && chunk > self.position.1 {
            (self.phrase.end, chunk - self.position.1 - 1)
        } else {
            (range.start, chunk)
        };
        if let Some(part) = caption_chunks(&source[start..range.end], CAPTION_CHUNK_CHARS).nth(skip)
        {
            self.phrase = span(source, part);
            self.position = (sentence, chunk);
        }
    }

    pub(crate) fn stop(&mut self) {
        // Keep the last readable line, but no lingering speech accent. An
        // unplayed terminal reply still opens on its first sentence.
        if self.phase == Phase::Playing {
            self.phase = Phase::Stopped;
        }
    }
}

fn selected(s: &State, turn: &TurnSnapshot) -> bool {
    !s.card_id.is_empty()
        && !s.session_id.is_empty()
        && !s.card_name.trim().is_empty()
        && s.card_id == s.chat_card_id
        && turn.character_id == s.card_id
        && turn.session_id == s.session_id
        && matches!(turn.outcome, None | Some(TurnOutcome::Complete))
}

/// Chat owns ordering and rejects superseded revisions before this handoff.
pub(crate) fn refresh(s: &mut State) {
    let Some(turn) = s.chat.caption_turn().filter(|turn| selected(s, turn)) else {
        s.stage.captions = Captions::default();
        return;
    };
    let cache = &mut s.stage.captions;
    if cache.matches(turn) {
        return;
    }
    cache.session.clone_from(&turn.session_id);
    cache.actor.clone_from(&turn.character_id);
    cache.message.clone_from(&turn.message_id);
    cache.revision = turn.revision;
    cache.prepare(&turn.text, turn.outcome.is_some());
}

fn playable(s: &State, turn: &TurnSnapshot, message: &str) -> bool {
    // A ticket admitted on stage can continue through a temporary chat fold.
    // Pause, hide and selection changes revoke it; layout changes do not.
    super::accepts_reply(s)
        && turn.message_id == message
        && turn.outcome == Some(TurnOutcome::Complete)
        && selected(s, turn)
        && s.stage.captions.matches(turn)
        && !s.stage.captions.sentences.is_empty()
}

pub(crate) fn start(s: &mut State, message: &str) {
    if let Some(turn) = s
        .chat
        .caption_turn()
        .filter(|turn| playable(s, turn, message))
    {
        let cache = &mut s.stage.captions;
        cache.phase = Phase::Playing;
        if cache.position != (0, 0) {
            cache.select(&turn.text, 0, 0);
        }
    }
}

/// Only the shell's current speech ticket may report consumed samples. A
/// repeated meter update must not resplit text or rewind a later phrase.
pub(crate) fn progress(s: &mut State, message: &str, sentence: usize, chunk: usize) {
    if s.stage.captions.phase == Phase::Playing
        && (sentence, chunk) > s.stage.captions.position
        && let Some(turn) = s
            .chat
            .caption_turn()
            .filter(|turn| playable(s, turn, message))
    {
        s.stage.captions.select(&turn.text, sentence, chunk);
    }
}

pub(crate) fn showing(s: &State) -> bool {
    let stage = &s.stage;
    !stage.paused
        && (!stage.hidden || !stage.caption_settings.follow_stage_visibility)
        && super::caption_settings::visible(s)
        && stage.actor == s.card_id
        && !stage.captions.sentences.is_empty()
        && s.chat
            .caption_turn()
            .is_some_and(|turn| selected(s, turn) && stage.captions.matches(turn))
}

/// Do not change ordinary speech chunking for an unmounted or disabled pane.
pub(crate) fn mode(s: &State) -> CaptionMode {
    if !s.stage_visible() || !showing(s) {
        CaptionMode::Off
    } else if has_plank(&s.stage.caption_settings) {
        CaptionMode::Plank
    } else {
        CaptionMode::Sentences
    }
}

fn has_plank(style: &CaptionsSettings) -> bool {
    style.docking == "head" || style.head_tethered_caption_enabled
}

const GUTTER: f32 = 8.;
const MARGIN: f32 = 12.;
// Rune paints the border inside the panel; only padding adds to text size.
const PANEL_PX: f32 = 12.;
const PANEL_PY: f32 = 8.;
const PANEL_INSET: f32 = 2. * PANEL_PY;

struct Ink<'a> {
    theme: &'a Theme,
    style: &'a CaptionsSettings,
    cache: &'a Captions,
    source: &'a str,
    body: TextStyle,
    name: TextStyle,
}

impl<'a> Ink<'a> {
    fn new(
        theme: &'a Theme,
        style: &'a CaptionsSettings,
        cache: &'a Captions,
        raw: &'a str,
    ) -> Self {
        let scale = style.font_size.clamp(50., 200.) as f32 / 100.;
        let size = 16. * scale;
        let label = theme.kit.ty.small.size * scale;
        Self {
            theme,
            style,
            cache,
            source: cache.filtered.as_deref().unwrap_or(raw),
            body: TextStyle {
                size,
                line_height: size * 1.35,
                weight: 500.,
                ..theme.kit.ty.body
            },
            name: TextStyle {
                size: label,
                line_height: label * 1.35,
                weight: 600.,
                ..theme.kit.ty.small
            },
        }
    }

    fn panel(&self) -> El {
        let opacity = self.style.opacity.clamp(0., 100.) as f32 / 100.;
        col()
            .min_w(0.)
            .px(PANEL_PX)
            .py(PANEL_PY)
            .radius(12.)
            .fill(self.theme.surface.alpha(0.85 * opacity))
            .border(1., self.theme.text.alpha(0.12 * opacity))
    }

    fn line(&self, value: &str, font: TextStyle, accent: bool, limit: usize) -> El {
        // Keep an opaque contrasting glyph outline even on a fully transparent bar.
        text(value)
            .w_full()
            .min_w(0.)
            .wrap_anywhere()
            .max_lines(limit)
            .align(Align::Center)
            .font(font)
            .color(if accent {
                self.theme.accent
            } else {
                self.theme.text
            })
            .text_stroke((font.size * 0.065).max(1.), self.theme.surface)
    }

    fn active(&self) -> bool {
        matches!(self.cache.phase, Phase::Initial | Phase::Playing)
    }

    fn bar(&self, speaker: &str, height: f32) -> Option<El> {
        let mut bar = self.panel().w_full().max_w(640.);
        let mut space = height - PANEL_INSET;
        let line = self.body.line_height.ceil();
        if space < line {
            return None;
        }
        let label = self.name.line_height.ceil();
        if space >= label + line && !speaker.trim().is_empty() {
            bar = bar.child(
                self.line(speaker.trim(), self.name, false, 1)
                    .key("stage-caption-speaker"),
            );
            space -= label;
        }
        // Keep a small window around the current sentence when the entire
        // dialog cannot fit. Never let the highlighted line scroll out of view.
        let budget = ((space / line) as usize).min(8);
        let current = self.cache.position.0;
        let count = match self.style.layout_mode {
            CaptionLayoutMode::Single => 1,
            CaptionLayoutMode::Multi => self.cache.sentences.len().min(budget),
        };
        let first = current
            .saturating_sub((count - 1) / 2)
            .min(self.cache.sentences.len() - count);
        let context = (budget / count).min(2);
        for i in first..first + count {
            let active = self.active() && i == current;
            let lines = if i == current {
                budget - (count - 1) * context
            } else {
                context
            };
            let font = if active {
                TextStyle {
                    weight: 700.,
                    ..self.body
                }
            } else {
                self.body
            };
            let value = &self.source[self.cache.sentences[i].clone()];
            let mut line = self.line(value, font, active, lines);
            if self.cache.phase == Phase::Streaming {
                line = line.elide_head();
            }
            bar = bar.child(if active {
                line.key("stage-caption-active")
            } else {
                line.key(format!("stage-caption-{i}"))
            });
        }
        Some(bar)
    }

    fn plank_font(&self) -> TextStyle {
        TextStyle {
            weight: 600.,
            ..self.body
        }
    }

    fn plank_lines(&self, height: f32) -> usize {
        (((height - PANEL_INSET) / self.body.line_height.ceil()) as usize).min(8)
    }

    fn plank(&self, height: f32) -> Option<El> {
        let lines = self.plank_lines(height);
        if lines == 0 || self.cache.phrase.is_empty() {
            return None;
        }
        Some(
            self.panel().key("stage-caption-plank").max_w(300.).child(
                self.line(
                    &self.source[self.cache.phrase.clone()],
                    self.plank_font(),
                    self.active(),
                    lines,
                )
                .key("stage-caption-phrase"),
            ),
        )
    }
}

/// The static sample uses the same typography and layout choices as the stage.
/// The editor has no stage coordinates; show independent surfaces in a stack.
pub(crate) fn preview(t: &Theme, style: &CaptionsSettings) -> Option<El> {
    if !style.enabled || style.docking == "none" {
        return None;
    }
    let sample = "Listen to the rain. The garden is waking up.";
    let mut cache = Captions::default();
    cache.prepare(sample, true);
    let ink = Ink::new(t, style, &cache, sample);
    let mut stack = col().w_full().min_w(0.).items_center().gap(GUTTER).inert();
    if style.docking != "head" {
        stack = stack.child(ink.bar("Anima", 240.)?.key("caption-preview-bar"));
    }
    if has_plank(style) {
        stack = stack.child(ink.plank(240.)?.w_full());
    }
    Some(stack)
}

/// The actor's layout already includes placement. SurfaceFit::Fit centres
/// the square VRM page; only its visual scale remains to be applied.
fn head_anchor(s: &State, cx: &Cx<State>) -> Option<[f32; 2]> {
    if s.stage.resolving || !super::character_visible(s) {
        return None;
    }
    let [u, v] = s.stage.player.head_uv()?;
    let [x, y, w, h] = cx.layout("stage-model-frame")?;
    let side = w.min(h) * s.stage.placement.scale.clamp(0.1, 5.) as f32;
    Some([
        x + w * 0.5 + (u - 0.5) * side,
        y + h * 0.5 + (v - 0.5) * side,
    ])
}

pub(crate) fn overlay(s: &State, cx: &mut Cx<State>) -> Option<El> {
    if !showing(s) {
        return None;
    }
    let turn = s.chat.caption_turn()?;
    let style = &s.stage.caption_settings;
    let ink = Ink::new(&s.theme, style, &s.stage.captions, &turn.text);
    let [left, top, right, bottom] = super::overlay_insets(s, cx);
    let height = super::overlay_height(s, cx);
    let mut layer = el()
        .pin(Some(left), Some(top), Some(right), Some(bottom))
        .inert();
    let tether = has_plank(style);
    let at_top = style.docking == "top";
    let mut min_y = MARGIN;
    let mut end_y = height - MARGIN;
    if style.docking != "head" {
        let space = height - 2. * GUTTER;
        let reserve = MARGIN + PANEL_INSET + ink.body.line_height.ceil();
        let budget = if tether && space >= reserve + PANEL_INSET + ink.body.line_height.ceil() {
            space - reserve
        } else {
            space
        };
        let bar = ink
            .bar(&s.card_name, budget.min(240.))?
            .key("stage-captions");
        layer = layer.child(
            col()
                .items_center()
                .pin(
                    Some(GUTTER),
                    at_top.then_some(GUTTER),
                    Some(GUTTER),
                    (!at_top).then_some(GUTTER),
                )
                .child(bar),
        );
        if tether && let Some([_, bar_height]) = cx.layout_size("stage-captions") {
            if at_top {
                min_y = bar_height + 2. * GUTTER;
            } else {
                end_y = height - bar_height - 2. * GUTTER;
            }
        }
    }
    if tether
        && let Some([pane_x, pane_y, pane, _]) = cx.layout("stage-backdrop")
        && pane > left + right + 2. * MARGIN
        && let Some(plank) = ink.plank(end_y - min_y)
    {
        let available = pane - left - right;
        let max_width = (available - 2. * MARGIN).min(300.);
        let strength = style.head_tethered_caption_follow_strength.clamp(0., 100.) as f32 * 0.01;
        let head = (strength > 0.).then(|| head_anchor(s, cx)).flatten();
        // Shape the current phrase, not the previous frame's plank. A short
        // phrase needs room to move horizontally even alongside a phone dock.
        const HORIZONTAL_INSET: f32 = 2. * PANEL_PX;
        let font = ink.plank_font();
        let (text_width, text_height) = rune::text::measure_with(
            &ink.source[ink.cache.phrase.clone()],
            &[],
            font,
            Some((max_width - HORIZONTAL_INSET).max(1.)),
            rune::text::RichLayoutOptions::new().wrap_anywhere(),
        );
        let width = if head.is_some() && text_height <= font.line_height.ceil() {
            (text_width.ceil() + HORIZONTAL_INSET).min(max_width)
        } else {
            max_width
        };
        let line_budget = ink.plank_lines(end_y - min_y) as f32 * font.line_height.ceil();
        let h = PANEL_INSET + text_height.ceil().min(line_budget);
        let mut x = (available - width) * 0.5;
        let mut y = 0.;
        if let Some([head_x, head_y]) = head {
            x += (head_x - pane_x - left - available * 0.5) * strength;
            y = (head_y - pane_y - top - h - GUTTER) * strength;
        }
        let offset = style.head_tethered_caption_offset;
        let x = (x + offset.x as f32).clamp(MARGIN, (available - width - MARGIN).max(MARGIN));
        let y = (y + offset.y as f32).clamp(min_y, (end_y - h).max(min_y));
        layer = layer.child(plank.absolute(x, y).w(width).max_h(end_y - y));
    }
    Some(layer)
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use crate::{chat, stage, test_app};
    use rune::{Color, ElementInfo, Env, Pick, Runtime};
    use std::time::{Duration, Instant};

    mod head;

    fn app(scene: &str, size: (f32, f32)) -> Runtime<State> {
        let mut ui = test_app(scene, size).headless_runtime(size, Env::new(true, 1.));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if stage::caption_settings::visible(&ui.state)
                && ui.state.stage.scenes.is_some()
                && !ui.state.stage.resolving
                && ui.find("chat-loading").is_none()
            {
                return ui;
            }
            assert!(
                Instant::now() < deadline,
                "stage settings or chat not loaded"
            );
            std::thread::yield_now();
        }
    }

    fn studio() -> Runtime<State> {
        app("caption-stage", (450., 600.))
    }

    fn snapshot(
        s: &State,
        id: &str,
        revision: u64,
        text: &str,
        outcome: Option<TurnOutcome>,
    ) -> TurnSnapshot {
        TurnSnapshot {
            session_id: s.session_id.clone(),
            character_id: s.chat_card_id.clone(),
            message_id: id.into(),
            revision,
            text: text.into(),
            outcome,
        }
    }

    fn submit(ui: &mut Runtime<State>, turn: TurnSnapshot) {
        ui.update(|s, _| chat::seed_turn(s, turn));
        ui.frame(0.);
    }

    fn element(ui: &Runtime<State>, key: &str) -> ElementInfo {
        ui.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
    }

    fn lines(ui: &Runtime<State>) -> Vec<String> {
        ui.elements()
            .into_iter()
            .filter(|e| {
                !e.exiting
                    && e.key
                        .as_deref()
                        .and_then(|key| key.strip_prefix("stage-caption-"))
                        .is_some_and(|id| id == "active" || id.parse::<usize>().is_ok())
            })
            .filter_map(|e| e.text)
            .collect()
    }

    #[test]
    fn unreadable_caption_preferences_hide_the_reply_until_retry_recovers_its_style() {
        use anima_core::settings::SettingsSection;
        use anima_runtime::{ProfilePaths, Runtime as Profile};
        use anima_store::{Database, SettingsRepo};

        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let handle = profile.handle();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                handle.skip_onboarding().await.unwrap();
                crate::stage_fixtures::seed(&handle, "caption-stage").await;
            });
        let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
        let style = store
            .get::<CaptionsSettings>(CaptionsSettings::KEY)
            .unwrap()
            .unwrap();
        store
            .set(
                CaptionsSettings::KEY,
                &serde_json::json!({"enabled": "PRIVATE-bad-switch"}),
            )
            .unwrap();
        let size = (450., 600.);
        let mut ui = crate::test_app_with_runtime("caption-stage", size, profile)
            .headless_runtime(size, Env::new(true, 1.));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if ui.find("stage-caption-retry").is_some()
                && ui.find("stage-model-frame").is_some()
                && ui.find("stage-caption-toggle").is_some()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "caption failure was not presented"
            );
            std::thread::yield_now();
        }
        assert_eq!(ui.state.stage.caption_settings.docking, "none");
        assert!(!ui.state.stage.caption_settings.enabled);
        assert!(element(&ui, "stage-caption-toggle").disabled);
        assert!(ui.find("stage-captions").is_none());
        assert!(ui.find("stage-caption-plank").is_none());
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("PRIVATE-bad-switch")
        );

        store.set(CaptionsSettings::KEY, &style).unwrap();
        ui.click("stage-caption-retry");
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.find("stage-caption-active").is_none() {
            ui.frame(0.);
            assert!(Instant::now() < deadline, "retry did not restore the reply");
            std::thread::yield_now();
        }
        assert_eq!(lines(&ui), ["Hello, café.", "Good night!"]);
        assert!(element(&ui, "stage-captions").rect[1] < 24.);
        assert!(!element(&ui, "stage-caption-toggle").disabled);
        assert!(ui.find("stage-caption-error").is_none());
    }

    #[test]
    fn partial_prose_stays_unsplit_and_only_the_selected_terminal_revision_is_segmented() {
        let mut ui = studio();
        let partial = snapshot(
            &ui.state,
            "m1",
            5,
            "Hello. 世界！How?<|ACT:{\"note\":\"x > HIDDEN",
            None,
        );
        submit(&mut ui, partial.clone());
        assert_eq!(lines(&ui), ["Hello. 世界！How?"]);
        assert!(ui.find("stage-caption-active").is_none());
        for revision in [5, 3] {
            submit(
                &mut ui,
                TurnSnapshot {
                    revision,
                    text: "stale".into(),
                    ..partial.clone()
                },
            );
            assert_eq!(lines(&ui), ["Hello. 世界！How?"]);
        }
        submit(
            &mut ui,
            TurnSnapshot {
                session_id: "other".into(),
                text: "foreign".into(),
                revision: 6,
                ..partial.clone()
            },
        );
        assert_eq!(lines(&ui), ["Hello. 世界！How?"]);
        let answer = concat!(
            "Hello. 世界！How?<|ACT:{\"note\":\"x > HIDDEN\",\"motion\":\"wave\"}|>",
            "<|ACTOR:other|><|DELAY:2><|STICKER:badge|}<|llm_end> ",
            "```private?``` Wow!!! Tail"
        );
        submit(
            &mut ui,
            TurnSnapshot {
                text: answer.into(),
                revision: 6,
                outcome: Some(TurnOutcome::Complete),
                ..partial
            },
        );
        assert_eq!(lines(&ui), ["Hello.", "世界！", "How?", "Wow!!!", "Tail"]);
        assert_eq!(
            element(&ui, "stage-caption-active").text.as_deref(),
            Some("Hello.")
        );
        assert_eq!(ui.state.chat.caption_turn().unwrap().text, answer);
        assert!(ui.state.stage.cue.is_none());
        let next = snapshot(&ui.state, "m2", 1, "Second turn", None);
        submit(&mut ui, next);
        assert_eq!(lines(&ui), ["Second turn"]);
    }

    #[test]
    fn cancelled_failed_empty_and_foreign_replies_cannot_leave_a_nameplate_or_plank() {
        let mut ui = studio();
        ui.update(|s, _| s.stage.caption_settings.head_tethered_caption_enabled = true);
        for outcome in [
            TurnOutcome::Cancelled,
            TurnOutcome::Failed,
            TurnOutcome::MissingProvider,
        ] {
            let turn = snapshot(
                &ui.state,
                &format!("{outcome:?}"),
                1,
                "Partial thought",
                None,
            );
            submit(&mut ui, turn.clone());
            assert_eq!(lines(&ui), ["Partial thought"]);
            assert_eq!(
                element(&ui, "stage-caption-phrase").text.as_deref(),
                Some("Partial thought")
            );
            submit(
                &mut ui,
                TurnSnapshot {
                    outcome: Some(outcome),
                    revision: 2,
                    ..turn.clone()
                },
            );
            submit(&mut ui, turn);
            assert!(ui.find("stage-captions").is_none());
            assert!(ui.find("stage-caption-plank").is_none());
        }
        for (id, raw) in [
            ("empty", ""),
            ("space", " \n\t"),
            ("hidden", "<|ACT:happy|>```code```"),
            ("open", "<|ACTOR:unfinished"),
        ] {
            let turn = snapshot(&ui.state, id, 1, raw, Some(TurnOutcome::Complete));
            submit(&mut ui, turn);
            assert!(ui.find("stage-caption-speaker").is_none());
            assert!(ui.find("stage-caption-plank").is_none());
        }
        for actor in ["different", ""] {
            let mut foreign = snapshot(
                &ui.state,
                &format!("from-{actor}"),
                1,
                "Not mine.",
                Some(TurnOutcome::Complete),
            );
            foreign.character_id = actor.into();
            submit(&mut ui, foreign);
            assert!(ui.find("stage-captions").is_none());
            assert!(ui.find("stage-caption-plank").is_none());
        }
    }

    #[test]
    fn only_current_played_sentences_change_the_accent_and_stop_rejects_late_progress() {
        let mut ui = studio();
        let red = Color::srgb(0xff0000);
        ui.update(|s, _| {
            s.theme_settings.hue_dynamic = false;
            s.theme.accent = red;
        });
        let turn = snapshot(
            &ui.state,
            "m",
            1,
            "Hello world. Good night. Third?",
            Some(TurnOutcome::Complete),
        );
        submit(&mut ui, turn);
        assert_eq!(lines(&ui), ["Hello world.", "Good night.", "Third?"]);
        let active = |ui: &Runtime<State>| element(ui, "stage-caption-active").text.unwrap();
        assert_eq!(active(&ui), "Hello world.");
        ui.update(|s, _| progress(s, "m", 1, 0));
        ui.frame(0.);
        assert_eq!(active(&ui), "Hello world.");
        ui.update(|s, _| {
            start(s, "m");
            progress(s, "m", 0, 0);
            progress(s, "other", 2, 0);
            progress(s, "m", 3, 0);
            progress(s, "m", 1, 1);
        });
        ui.frame(10.);
        assert_eq!(active(&ui), "Hello world.");
        ui.update(|s, _| {
            progress(s, "m", 1, 0);
            progress(s, "m", 0, 0);
            refresh(s);
        });
        ui.frame(0.);
        assert_eq!(lines(&ui), ["Hello world.", "Good night.", "Third?"]);
        let now = element(&ui, "stage-caption-active");
        let old = element(&ui, "stage-caption-0");
        assert_eq!(
            element(&ui, "stage-caption-speaker").text.as_deref(),
            Some("Neko")
        );
        assert_eq!(now.text.as_deref(), Some("Good night."));
        assert_eq!(now.text_style.unwrap().weight, 700.);
        assert_eq!(now.text_color, Some(red));
        assert_eq!(old.text.as_deref(), Some("Hello world."));
        assert_eq!(old.text_style.unwrap().weight, 500.);
        assert_eq!(old.text_color, Some(ui.state.theme.text));
        ui.update(|s, _| {
            s.stage.caption_settings.layout_mode = CaptionLayoutMode::Single;
            s.stage.captions.stop();
            progress(s, "m", 2, 0);
        });
        ui.frame(0.);
        assert_eq!(lines(&ui), ["Good night."]);
        assert!(ui.find("stage-caption-active").is_none());
    }

    #[test]
    fn flat_plank_clamps_and_only_pages_on_played_chunks_while_mounted() {
        let mut ui = app("stage", (800., 600.));
        ui.update(|s, _| {
            let settings = &mut s.stage.caption_settings;
            settings.docking = "head".into();
            settings.head_tethered_caption_offset.x = 30.;
            settings.head_tethered_caption_offset.y = 25.;
            settings.head_tethered_caption_follow_strength = 0.;
        });
        let anchor = snapshot(
            &ui.state,
            "anchor",
            1,
            "Top centre.",
            Some(TurnOutcome::Complete),
        );
        submit(&mut ui, anchor);
        // 800 minus the 72-point strip, a 300-point plank and +30 offset.
        let flat = element(&ui, "stage-caption-plank");
        assert_eq!(&flat.rect[..2], &[244., 25.]);
        assert_eq!(flat.scale, 1.);
        ui.update(|s, _| {
            let settings = &mut s.stage.caption_settings;
            settings.head_tethered_caption_offset.x = -400.;
            settings.head_tethered_caption_offset.y = 35.;
            settings.head_tethered_caption_follow_strength = 100.;
        });
        let first = "界".repeat(80);
        let turn = snapshot(
            &ui.state,
            "long",
            1,
            &format!("{first}雨音。Goodbye!"),
            Some(TurnOutcome::Complete),
        );
        submit(&mut ui, turn);
        let plank = element(&ui, "stage-caption-plank");
        assert_eq!(&plank.rect[..2], &[12., 35.]);
        assert_eq!(element(&ui, "stage-caption-phrase").text, Some(first));
        ui.update(|s, _| {
            start(s, "long");
            progress(s, "long", 0, 1);
            progress(s, "long", 0, 0);
        });
        ui.frame(0.);
        assert_eq!(
            element(&ui, "stage-caption-phrase").text.as_deref(),
            Some("雨音。")
        );
        ui.update(|s, _| stage::pause(s, true));
        ui.frame(0.);
        assert!(ui.find("stage-caption-plank").is_none());
        ui.update(|s, _| {
            stage::pause(s, false);
            progress(s, "long", 1, 0);
        });
        ui.frame(0.);
        assert_eq!(
            element(&ui, "stage-caption-phrase").text.as_deref(),
            Some("雨音。")
        );
        for (enabled, docking) in [(false, "bottom"), (true, "none")] {
            ui.update(|s, _| {
                s.stage.caption_settings.enabled = enabled;
                s.stage.caption_settings.docking = docking.into();
                s.stage.caption_settings.head_tethered_caption_enabled = true;
            });
            ui.frame(0.);
            assert!(ui.find("stage-captions").is_none());
            assert!(ui.find("stage-caption-plank").is_none());
        }
    }

    #[test]
    fn narrow_unicode_wraps_above_mobile_chat_and_a_tap_through_it_blurs_the_composer() {
        // Use a real portrait, not an empty-stage recovery button behind the words.
        let mut ui = app("caption-stage", (320., 740.));
        ui.update(|s, _| {
            crate::adaptive::seed(s, "phone");
            s.stage.caption_settings = CaptionsSettings::default();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if ui.find("composer").is_some() && ui.find("chat-loading").is_none() {
                break;
            }
            assert!(Instant::now() < deadline, "composer not ready");
            std::thread::yield_now();
        }
        let raw = "夜空とcafe\u{301}の灯".repeat(40);
        let turn = snapshot(&ui.state, "long", 1, &raw, Some(TurnOutcome::Complete));
        submit(&mut ui, turn);
        ui.click("composer");
        ui.set_keyboard_inset(260.);
        ui.frame(0.);
        assert!(element(&ui, "composer").focused);
        let bar = element(&ui, "stage-captions");
        let line = element(&ui, "stage-caption-active");
        assert_eq!(line.text.as_deref(), Some(raw.as_str()));
        let style = line.text_style.unwrap();
        assert_eq!(style.size, 16.);
        assert!(line.wrap && line.visible[3] > style.line_height * 1.5);
        assert!(line.visible[0] >= 0. && line.visible[0] + line.visible[2] <= 320.);
        assert!((bar.fill.a - 0.17).abs() < 0.001);
        let chat_y = element(&ui, "mobile-conversation").rect[1];
        let bottom = bar.rect[1] + bar.rect[3];
        assert!(bottom <= chat_y && bottom >= chat_y - 16.);
        let (x, y) = ui.find("stage-caption-active").unwrap();
        let hit = ui
            .element_at_with(x, y, Pick::new().interactive(true))
            .unwrap();
        assert_eq!(hit.key(), Some("mobile-stage"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.);
        assert!(!element(&ui, "composer").focused);
    }
}
