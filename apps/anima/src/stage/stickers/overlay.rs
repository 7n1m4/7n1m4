// SPDX-License-Identifier: MIT
//! Stage-local instances. The library owns the validated pixels, not the placements.

use std::time::{Duration, SystemTime};

use rune::{
    BackGestureEvent, Cursor, Cx, Drag, El, Key, Phase, ScrollSpec, SurfaceFit, Tx, col, el, row,
    text,
};

use super::Stickers;
use crate::{State, stage, theme::Selected};

const CAPACITY: usize = 32;
const FADE: Duration = Duration::from_secs(5);
const MIN_SCALE: f32 = 0.25;
const MAX_SCALE: f32 = 4.0;

#[derive(Clone, Copy)]
pub(super) enum Position {
    Scatter([f32; 2]),
    Points([f32; 2]),
}

impl From<[f32; 2]> for Position {
    fn from(xy: [f32; 2]) -> Self {
        Self::Points(xy)
    }
}

#[derive(Clone, Copy)]
enum Expiry {
    FromCreation(Duration),
    Restarted(SystemTime, Duration),
}

struct Placement {
    instance: u64,
    sticker: String,
    position: Position,
    degrees: f32,
    scale: f32,
    created: Option<SystemTime>,
    expiry: Option<Expiry>,
}

impl Placement {
    fn deadline(&self) -> Option<SystemTime> {
        match self.expiry? {
            Expiry::FromCreation(duration) => Some(self.created? + duration),
            Expiry::Restarted(start, duration) => Some(start + duration),
        }
    }

    fn duration(&self) -> Option<Duration> {
        self.expiry.map(|expiry| match expiry {
            Expiry::FromCreation(d) | Expiry::Restarted(_, d) => d,
        })
    }

    fn frame(&self, area: [f32; 2], drag: Option<Dragging>) -> Frame {
        // 96 pt artwork inside a 144 pt frame fits even at 45°. Keep the hit area
        // upright so turning the artwork never moves the pointer or its Remove button.
        let side = (144.0 * self.scale).max(96.0).min(area[0]).min(area[1]);
        let image = (96.0 * self.scale).min(side * (96.0 / 144.0));
        let limit = area.map(|length| length - side);
        let scatter = |axis: usize, fraction: f32| {
            let from = (area[axis] * 0.1).min(limit[axis]);
            let to = (area[axis] * 0.9).min(limit[axis]);
            from + (to - from) * fraction
        };
        let xy = match drag.filter(|d| d.instance == self.instance) {
            Some(d) => d.xy,
            None => match self.position {
                Position::Scatter([u, v]) => [scatter(0, u), scatter(1, v)],
                Position::Points(xy) => xy,
            },
        };
        Frame {
            xy: bounded(xy, limit),
            side,
            image,
            limit,
        }
    }
}

fn bounded([x, y]: [f32; 2], limit: [f32; 2]) -> [f32; 2] {
    [x.clamp(0.0, limit[0]), y.clamp(0.0, limit[1])]
}

#[derive(Clone, Copy)]
struct Frame {
    xy: [f32; 2],
    side: f32,
    image: f32,
    limit: [f32; 2],
}

#[derive(Clone, Copy)]
struct Dragging {
    instance: u64,
    xy: [f32; 2],
}

#[derive(Default)]
pub(super) struct Layer {
    items: Vec<Placement>,
    last_instance: u64,
    next_expiry: Option<SystemTime>,
    drag: Option<Dragging>,
    hovered: Option<u64>,
    editing: Option<u64>,
}

impl Layer {
    pub(super) fn place(&mut self, id: &str, duration: Option<Duration>) -> bool {
        let [x, y, tilt, sign, ..] = *uuid::Uuid::new_v4().as_bytes();
        let unit = |n: u8| f32::from(n) / 255.0;
        let angle = (3.0 + 5.0 * unit(tilt)) * if sign & 1 == 0 { 1.0 } else { -1.0 };
        self.place_at(
            id,
            duration,
            Position::Scatter([unit(x), unit(y)]),
            angle,
            1.0,
        )
    }

    pub(super) fn place_at(
        &mut self,
        id: &str,
        duration: Option<Duration>,
        position: impl Into<Position>,
        degrees: f32,
        scale: f32,
    ) -> bool {
        if id.is_empty() || self.items.len() >= CAPACITY {
            return false;
        }
        self.last_instance += 1;
        self.items.push(Placement {
            instance: self.last_instance,
            sticker: id.to_owned(),
            position: position.into(),
            degrees,
            scale: scale.clamp(MIN_SCALE, MAX_SCALE),
            created: None,
            expiry: duration.map(Expiry::FromCreation),
        });
        true
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.items.iter().any(|p| p.sticker == id)
    }

    pub(super) fn retain(&mut self, valid: impl Fn(&str) -> bool) {
        self.keep(|p| valid(&p.sticker));
    }

    pub(super) fn clear(&mut self) {
        // Never reuse an instance number, even after clearing the entire stage.
        self.items.clear();
        self.next_expiry = None;
        self.cancel();
    }

    fn cancel(&mut self) {
        self.hovered = None;
        self.editing = None;
        self.drag = None;
    }

    fn keep(&mut self, mut valid: impl FnMut(&mut Placement) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain_mut(|p| {
            if valid(p) {
                return true;
            }
            if self.hovered == Some(p.instance) {
                self.hovered = None;
            }
            if self.editing == Some(p.instance) {
                self.editing = None;
            }
            if self.drag.is_some_and(|d| d.instance == p.instance) {
                self.drag = None;
            }
            false
        });
        self.reschedule();
        before != self.items.len()
    }

    fn reschedule(&mut self) {
        self.next_expiry = self.items.iter().filter_map(Placement::deadline).min();
    }
}

impl Stickers {
    pub(crate) fn cancel_gesture(&mut self) {
        self.layer.cancel();
    }

    /// The shelf validates a spawn asynchronously. Stamp it on the first Rune
    /// poll after admission, on the same clock as the view-owned deadline wake.
    pub(crate) fn expire(&mut self, tx: &Tx) -> bool {
        let starting = self.layer.items.last().is_some_and(|p| p.created.is_none());
        if !starting
            && self
                .layer
                .next_expiry
                .is_none_or(|due| due > tx.wall_time())
        {
            return false;
        }
        let now = tx.wall_time();
        let removed = self.layer.keep(|p| {
            p.created.get_or_insert(now);
            p.deadline().is_none_or(|due| due > now)
        });
        if removed {
            self.prune_images();
        }
        starting || removed
    }
}

#[derive(Clone, Copy)]
struct Target {
    instance: u64,
    actor: u64,
}

#[derive(Clone, Copy)]
enum Edit {
    Size(f32),
    Turn(f32),
    Timer(Option<Duration>),
    Remove,
    Close,
}

impl Target {
    fn current(self, s: &mut State) -> Option<(&mut Stickers, usize)> {
        if !s.interactive() || !stage::accepts_reply(s) || s.stage.actor_epoch != self.actor {
            return None;
        }
        let shelf = &mut s.stage.stickers;
        let index = shelf
            .layer
            .items
            .iter()
            .position(|p| p.instance == self.instance)?;
        shelf.image(&shelf.layer.items[index].sticker)?;
        Some((shelf, index))
    }

    fn edit(self, s: &mut State, tx: &mut Tx, action: Edit) -> bool {
        let Some((shelf, index)) = self.current(s) else {
            return false;
        };
        let layer = &mut shelf.layer;
        let p = &mut layer.items[index];
        match action {
            Edit::Size(factor) => p.scale = (p.scale * factor).clamp(MIN_SCALE, MAX_SCALE),
            Edit::Turn(degrees) => p.degrees = (p.degrees + degrees) % 360.0,
            Edit::Timer(duration) => {
                // A single choice replaces or clears the old deadline, never both.
                p.expiry = duration.map(|d| Expiry::Restarted(tx.wall_time(), d));
                layer.reschedule();
            }
            Edit::Remove => {
                layer.keep(|p| p.instance != self.instance);
                shelf.prune_images();
            }
            Edit::Close => {
                layer.editing = None;
                tx.focus(format!("sticker-placement-{}", self.instance), true);
            }
        }
        tx.instant();
        true
    }

    fn drag(self, s: &mut State, d: &mut Drag, frame: Frame) {
        let Some((shelf, index)) = self.current(s) else {
            return;
        };
        let layer = &mut shelf.layer;
        if d.phase == Phase::Down {
            d.set_data_xy(frame.xy);
            layer.drag = Some(Dragging {
                instance: self.instance,
                xy: frame.xy,
            });
            return;
        }
        let Some(preview) = layer.drag.as_mut().filter(|g| g.instance == self.instance) else {
            return;
        };
        let [x, y] = d.data_xy();
        preview.xy = bounded([x + d.dx, y + d.dy], frame.limit);
        if d.phase == Phase::Up {
            if !d.cancelled() && (d.dx != 0.0 || d.dy != 0.0) {
                layer.items[index].position = Position::Points(preview.xy);
            }
            layer.drag = None;
        }
    }

    fn key(self, s: &mut State, key: &Key, tx: &mut Tx, frame: Frame) -> bool {
        let [dx, dy] = match key {
            Key::Up => [0.0, -8.0],
            Key::Down => [0.0, 8.0],
            Key::Left => [-8.0, 0.0],
            Key::Right => [8.0, 0.0],
            Key::Delete => return self.edit(s, tx, Edit::Remove),
            _ => return false,
        };
        let Some((shelf, index)) = self.current(s) else {
            return false;
        };
        let position = &mut shelf.layer.items[index].position;
        let [x, y] = match *position {
            Position::Points(xy) => bounded(xy, frame.limit),
            Position::Scatter(_) => frame.xy,
        };
        *position = Position::Points(bounded([x + dx, y + dy], frame.limit));
        tx.instant();
        true
    }
}

fn tools(s: &State, p: &Placement, target: Target, frame: Frame, [w, h]: [f32; 2]) -> El {
    let t = &s.theme;
    let mut buttons = row().w_full().flex_wrap().gap(4.0);
    let actions = [
        ("smaller", "Smaller", "−", Edit::Size(0.8)),
        ("larger", "Larger", "+", Edit::Size(1.25)),
        ("left", "Rotate left", "−15°", Edit::Turn(-15.0)),
        ("right", "Rotate right", "+15°", Edit::Turn(15.0)),
        ("remove", "Remove sticker", "×", Edit::Remove),
        (
            "10",
            "Remove in 10 seconds",
            "10s",
            Edit::Timer(Some(Duration::from_secs(10))),
        ),
        (
            "60",
            "Remove in 1 minute",
            "1m",
            Edit::Timer(Some(Duration::from_secs(60))),
        ),
        (
            "300",
            "Remove in 5 minutes",
            "5m",
            Edit::Timer(Some(Duration::from_secs(300))),
        ),
        ("stay", "Keep until removed", "Keep", Edit::Timer(None)),
        ("done", "Done", "Done", Edit::Close),
    ];
    let columns = ((w - 8.0) / 52.0).floor().clamp(1.0, 5.0);
    let width = (columns * 52.0 + 8.0).min(w);
    let height = ((actions.len() as f32 / columns).ceil() * 52.0 + 8.0).min(h);
    for (key, label, symbol, edit) in actions {
        let mut button = stage::circle(
            t,
            &format!("sticker-edit-{key}-{}", target.instance),
            label,
            text(symbol).font(t.kit.ty.small_medium).color(t.text),
            move |s, tx| {
                target.edit(s, tx, edit);
            },
        );
        if let Edit::Timer(duration) = edit {
            let selected = p.duration() == duration;
            button = button.selected(selected);
            if selected {
                button = button.border(2.0, t.accent);
            }
        }
        if let Edit::Size(factor) = edit {
            button = button.disabled(if factor < 1.0 {
                p.scale <= MIN_SCALE
            } else {
                p.scale >= MAX_SCALE
            });
        }
        buttons = buttons.child(button);
    }
    let x = (frame.xy[0] + (frame.side - width) * 0.5).clamp(0.0, w - width);
    let y = if frame.xy[1] + frame.side * 0.5 < h * 0.5 {
        h - height
    } else {
        0.0
    };
    col()
        .key("sticker-tools")
        .role("toolbar")
        .label("Edit sticker")
        .focus_return(stage::menu_key(s))
        .absolute(x, y)
        .size(width, height)
        .radius(24.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .padding(4.0)
        .scroll(ScrollSpec::default())
        .on_escape(move |s: &mut State, tx| {
            target.edit(s, tx, Edit::Close);
        })
        .on_back_gesture(move |s: &mut State, event, tx| {
            if matches!(event, BackGestureEvent::Committed) {
                target.edit(s, tx, Edit::Close);
            }
            true
        })
        .child(buttons)
}

pub(super) fn overlay(s: &State, cx: &mut Cx<State>) -> Option<El> {
    let shelf = &s.stage.stickers;
    let layer = &shelf.layer;
    if layer.is_empty() {
        return None;
    }
    let [width, height] = cx.layout_size("stage-backdrop")?;
    let [left, top, right, bottom] = stage::overlay_insets(s, cx);
    let area = [width - left - right, height - top - bottom];
    if area[0] <= 0.0 || area[1] <= 0.0 {
        return None;
    }
    // This container has no hit target. Conversation, picker and stage actions
    // outside each individual sticker must continue to receive input.
    let mut root = el()
        .key("sticker-layer")
        .absolute(left, top)
        .size(area[0], area[1])
        .clip_rounded(0.0);
    let mut editor = None;
    let now = cx.wall_time();
    for p in &layer.items {
        let Some(image) = shelf.image(&p.sticker) else {
            continue;
        };
        let Some(name) = shelf.name(&p.sticker) else {
            continue;
        };
        let fading = if let Some(due) = p.deadline() {
            if due <= now {
                continue;
            }
            let fading = due - FADE <= now;
            // Rune merges view wakes and discards them on edit, clear or pause.
            cx.wake_at_wall_time(if fading { due } else { due - FADE });
            fading
        } else {
            false
        };
        let instance = p.instance;
        let target = Target {
            instance,
            actor: s.stage.actor_epoch,
        };
        let frame = p.frame(area, layer.drag);
        let hovered = layer.hovered == Some(instance);
        let editing = layer.editing == Some(instance);
        let dragging = layer.drag.is_some_and(|d| d.instance == instance);
        let angle = p.degrees
            + if hovered && !cx.is_reduced_motion() {
                4.0
            } else {
                0.0
            };
        let life = if fading {
            "Expiring soon"
        } else if p.expiry.is_some() {
            "Timed"
        } else {
            "Until removed"
        };
        let mut view = el()
            .key(format!("sticker-placement-{instance}"))
            .role("button")
            .label(format!("Edit {name} sticker"))
            .description(format!(
                "{life}. Size {:.0}%, rotation {:.1}°. Drag or use arrow keys to move.",
                p.scale * 100.0,
                p.degrees
            ))
            .expanded(editing)
            .absolute(frame.xy[0], frame.xy[1])
            .size(frame.side, frame.side)
            .center()
            .focusable(true)
            .focus_on_press()
            .focus_return(stage::menu_key(s))
            .press_on_return()
            .focus_ring(2.0, 2.0, s.theme.accent)
            .cursor(if dragging {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some((shelf, _)) = target.current(s) {
                    let open = shelf.layer.editing != Some(instance);
                    shelf.layer.editing = open.then_some(instance);
                    if open && tx.by_keys() {
                        tx.focus(format!("sticker-edit-smaller-{instance}"), true);
                    }
                }
            })
            .touch_drags_at_once()
            .on_drag(move |s: &mut State, d, tx| {
                target.drag(s, d, frame);
                tx.instant();
            })
            .on_key(move |s: &mut State, event, tx| target.key(s, &event.key, tx, frame))
            .on_magnify(move |s: &mut State, event, tx| {
                target.edit(s, tx, Edit::Size(1.0 + event.delta))
            })
            .on_rotate(move |s: &mut State, event, tx| {
                target.edit(s, tx, Edit::Turn(-event.degrees))
            })
            .on_hover_change(move |s: &mut State, inside, _| {
                if let Some((shelf, _)) = target.current(s) {
                    if inside {
                        shelf.layer.hovered = Some(instance);
                    } else if shelf.layer.hovered == Some(instance) {
                        shelf.layer.hovered = None;
                    }
                }
            })
            .child(
                el().key(format!("sticker-image-{instance}"))
                    .role("img")
                    .label(name)
                    .size(frame.image, frame.image)
                    .pixels_fit(image, SurfaceFit::Fit)
                    .rotate(angle.to_radians())
                    .opacity(if fading { 0.4 } else { 1.0 })
                    .inert(),
            );
        if matches!(p.position, Position::Scatter(_)) {
            // A newly admitted placement needs the stage's first real layout.
            // Afterwards a resize only constrains it; it must not scatter again.
            view = view.on_mount(move |s: &mut State, _| {
                if let Some((shelf, index)) = target.current(s) {
                    shelf.layer.items[index].position = Position::Points(frame.xy);
                }
            });
        }
        if editing && !s.more && !s.stage.panel {
            editor = Some((target, tools(s, p, target, frame, area)));
            view = view.radius(16.0).border(2.0, s.theme.accent);
        } else if hovered && !dragging && frame.side >= 96.0 {
            view = view.child(
                stage::circle(
                    &s.theme,
                    &format!("sticker-remove-{instance}"),
                    "Remove sticker",
                    text("×")
                        .font(s.theme.kit.ty.ui_medium)
                        .color(s.theme.danger),
                    move |s, tx| {
                        target.edit(s, tx, Edit::Remove);
                    },
                )
                .pin(None, Some(0.0), Some(0.0), None),
            );
        }
        root = root.child(view);
    }
    if let Some((target, editor)) = editor {
        root = root
            .on_key(move |s: &mut State, event, tx| {
                event.key == Key::BrowserBack && target.edit(s, tx, Edit::Close)
            })
            .child(editor);
    }
    Some(root)
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use crate::State;
    use rune::{Env, Runtime};
    use std::time::{Duration, Instant, UNIX_EPOCH};

    // Explicit spawn coordinates and short durations aren't choices on the shelf.
    // Use the same admitted artwork and the same stage as the interactive tests.
    fn stage() -> Runtime<State> {
        let size = (1072.0, 800.0);
        let mut ui = crate::test_app("sticker-stage", size).headless_runtime(size, Env::default());
        ui.set_wall_time(UNIX_EPOCH + Duration::from_secs(1_800_000_000));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.0);
            if ui.find("sticker-image-1").is_some() && ui.find("stage-model-frame").is_some() {
                return ui;
            }
            assert!(Instant::now() < deadline, "Cat did not reach the stage");
            std::thread::yield_now();
        }
    }

    #[test]
    fn explicit_placement_keeps_its_creation_time_across_geometry_and_deadline_edits() {
        let mut ui = stage();
        let created = ui.wall_time();
        ui.update(|s, _| {
            s.stage.stickers.layer.place_at(
                "cat",
                Some(Duration::from_secs(30)),
                [42., 84.],
                -12.,
                2.,
            );
        });
        ui.frame(0.0);
        assert_eq!(ui.find("sticker-placement-2"), Some((186., 228.)));
        let second = &ui.state.stage.stickers.layer.items[1];
        assert_eq!(second.deadline(), Some(created + Duration::from_secs(30)));
        ui.click("sticker-placement-2");
        ui.click("sticker-edit-right-2");
        ui.click("sticker-edit-larger-2");
        let second = &ui.state.stage.stickers.layer.items[1];
        assert_eq!((second.degrees, second.scale), (3., 2.5));
        assert_eq!(second.deadline(), Some(created + Duration::from_secs(30)));
        ui.click("sticker-edit-10-2");
        let second = &ui.state.stage.stickers.layer.items[1];
        assert_eq!(second.created, Some(created));
        assert_eq!(
            second.deadline(),
            Some(ui.wall_time() + Duration::from_secs(10))
        );
        let (x, y) = ui.find("sticker-image-2").unwrap();
        assert!((x - 222.).abs() < 0.5 && (y - 264.).abs() < 0.5);
        ui.frame(5.0);
        ui.update(|s, _| {
            let layer = &mut s.stage.stickers.layer;
            layer.place_at("cat", Some(Duration::from_secs(10)), [200., 200.], 0., 1.);
            layer.place_at("cat", Some(Duration::from_secs(1)), [10., 10.], 0., 1.);
        });
        ui.frame(0.0);
        assert!(ui.find("sticker-image-4").is_some());
        ui.frame(2.0);
        assert!(ui.find("sticker-image-4").is_none());
        assert!(ui.find("sticker-image-2").is_some());
        ui.frame(4.0);
        assert!(ui.find("sticker-image-2").is_none());
        assert!(ui.find("sticker-image-3").is_some());
        ui.frame(4.0);
        assert!(ui.find("sticker-image-3").is_none());
        assert!(ui.find("sticker-image-1").is_some());
        assert_eq!(ui.state.stage.stickers.layer.items.len(), 1);
    }

    #[test]
    fn extreme_scales_keep_a_reachable_target_and_cannot_hijack_an_empty_identifier() {
        let mut ui = stage();
        ui.update(|s, _| {
            let layer = &mut s.stage.stickers.layer;
            assert!(!layer.place_at("", None, [0., 0.], 0., 1.));
            for scale in [0., -0.5, 0.25, 1., 1e6] {
                layer.place_at("cat", None, [-12.5, 0.], -270.25, scale);
            }
        });
        ui.frame(0.0);
        for (instance, side, picture) in [
            (2, 96., 24.),
            (3, 96., 24.),
            (4, 96., 24.),
            (5, 144., 96.),
            (6, 576., 384.),
        ] {
            let key = format!("sticker-placement-{instance}");
            assert_eq!(ui.find(&key), Some((side * 0.5, side * 0.5)));
            let pixels = ui.capture_subtree_pixels(&key).unwrap();
            pixels
                .with_rgba(|w, h, bytes| {
                    let center = (w / 2) as usize;
                    let alpha = |x: usize| bytes[((h / 2) as usize * w as usize + x) * 4 + 3];
                    assert_eq!(alpha(center), 255, "missing Cat at scale {picture}");
                    assert_eq!(
                        alpha(center + picture as usize / 2 + 1),
                        0,
                        "paint overflow"
                    );
                })
                .unwrap();
        }
        ui.set_viewport((180., 145.), 1.);
        ui.settle_all();
        ui.frame(0.0);
        let nodes = ui.elements();
        let rect = |key: &str| {
            nodes
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let [left, top, w, h] = rect("sticker-layer");
        let [x, y, width, height] = rect("sticker-placement-6");
        assert!(width >= 48.0 && height >= 48.0);
        assert!(x >= left && y >= top && x + width <= left + w && y + height <= top + h);
    }
}
