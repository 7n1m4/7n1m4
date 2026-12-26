// SPDX-License-Identifier: MIT
//! A transient Wayland metadata preview. Saving setup never saves access.

use super::*;
use anima_runtime::awareness::{
    Exclusions, InvalidExclusions, ScreenError, ScreenSession, ScreenSnapshot, ScreenSource,
    SourceKind,
};
use tokio::task::JoinHandle;

const SCOPE: &str = "Allow listing lets Wayland share display details and metadata for all windows, including titles, while listing, choosing, waiting and previewing. Anima filters titles locally and never shows or saves them.";
const PRIVACY: &str = "Close banking, password and private windows first. Filters can miss sensitive content; the compositor may not mark private windows.";
const ELIGIBILITY: &str = "Only eligible sources appear. Anima labels recognized apps only and skips unsupported, uncertain or suspected private windows. Individual window choices require a unique app label.";
const MONITORING: &str = "Your choice limits what’s shown, not what’s shared. See the app of the compositor’s active window, not keyboard focus. Stops 5 minutes after Start, even while waiting.";

#[derive(Default)]
enum Panel {
    #[default]
    Off,
    Review(Option<InvalidExclusions>),
    Paused,
    Status(ScreenSnapshot),
}

struct Live {
    session: ScreenSession,
    observer: JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.observer.abort();
        // Dropping the non-cloneable session also revokes its compositor subscription.
    }
}

#[derive(Default)]
pub(super) struct Preview {
    serial: u64,
    panel: Panel,
    selected: Option<usize>,
    live: Option<Live>,
    exclusions: TextEdit,
}

impl Preview {
    pub(super) fn invalidate(&mut self, leaving: bool) {
        self.reset(Panel::Off);
        if leaving {
            self.exclusions = TextEdit::default();
        }
    }

    fn reset(&mut self, panel: Panel) {
        self.live = None;
        self.panel = panel;
        self.selected = None;
        self.serial = self.serial.wrapping_add(1);
    }

    fn receive(&mut self, next: ScreenSnapshot) {
        use ScreenSnapshot::{Active, Listing, Sources, Waiting};
        if let Panel::Status(current) = &self.panel {
            if current == &next {
                return;
            }
            // Completing discovery must not dislodge a held Stop. Likewise,
            // activity changes within one grant preserve both Pause and Stop.
            if matches!(
                (current, &next),
                (Listing, Sources(_)) | (Active(_) | Waiting, Active(_) | Waiting)
            ) {
                self.panel = Panel::Status(next);
                return;
            }
        }
        if next.is_terminal() {
            self.live = None;
        }
        self.panel = Panel::Status(next);
        self.selected = None;
        self.serial = self.serial.wrapping_add(1);
    }

    fn refresh(&mut self) {
        if let Some(live) = &self.live {
            self.receive(live.session.snapshot());
        }
    }

    fn start(&mut self) {
        // One immutable list per lease. Never recover a choice by label or carry
        // its index to another listing, even if that list looks identical.
        let next = match (&self.live, self.selected) {
            (Some(live), Some(index)) => {
                let result = live
                    .session
                    .choice(index)
                    .ok_or(ScreenError::Stale)
                    .and_then(|choice| live.session.authorize(choice));
                let latest = live.session.snapshot();
                match result {
                    Err(error) if !latest.is_terminal() => ScreenSnapshot::Failed(error),
                    _ => latest,
                }
            }
            _ => ScreenSnapshot::Failed(ScreenError::Stale),
        };
        self.receive(next);
    }
}

fn request(s: &State, exclusions: Exclusions) -> Result<ScreenSession, ScreenError> {
    #[cfg(feature = "ui-test")]
    if s.is_fixture() {
        return Err(ScreenError::Unavailable);
    }
    s.runtime_handle()
        .ok_or(ScreenError::Closed)?
        .list_screen_sources(exclusions)
}

fn list(s: &mut State) {
    let exclusions = match Exclusions::parse(&s.setup.awareness.exclusions.text) {
        Ok(exclusions) => exclusions,
        Err(error) => {
            s.setup.awareness.reset(Panel::Review(Some(error)));
            return;
        }
    };
    let session = match request(s, exclusions) {
        Ok(session) => session,
        Err(error) => {
            s.setup.awareness.receive(ScreenSnapshot::Failed(error));
            return;
        }
    };
    let mut changes = session.subscribe();
    let initial = session.snapshot();
    let terminal = initial.is_terminal();
    s.setup.awareness.receive(initial);
    if terminal {
        return;
    }

    // Queue at most one invalidation. Read the *current* projection on the Rune
    // thread, not a potentially sensitive earlier result copied into the queue.
    let generation = s.setup.preview_generation;
    let app = s.app.clone();
    let observer = s.executor.spawn(async move {
        let task = tokio::task::id();
        while changes.changed().await.is_ok() {
            let (ack, applied) = tokio::sync::oneshot::channel();
            app.update_if(move |s, _| {
                if !awareness_active(s) || s.setup.preview_generation != generation {
                    return false;
                }
                let preview = &mut s.setup.awareness;
                if preview
                    .live
                    .as_ref()
                    .is_none_or(|live| live.observer.id() != task)
                {
                    return false;
                }
                // Even if the snapshot returned to its previous value, a redraw
                // in between could have shown an intermediate observation.
                preview.refresh();
                let _ = ack.send(());
                true
            });
            if applied.await.is_err() {
                break;
            }
        }
    });
    s.setup.awareness.live = Some(Live { session, observer });
}

#[derive(Clone, Copy)]
struct Attempt {
    generation: u64,
    serial: u64,
}

#[derive(Clone, Copy)]
enum Intent {
    Review,
    List,
    Select(usize),
    Start,
    Pause,
    Stop,
}

impl Attempt {
    fn current(s: &State) -> Self {
        Self {
            generation: s.setup.preview_generation,
            serial: s.setup.awareness.serial,
        }
    }

    fn press(self, intent: Intent) -> impl Fn(&mut State) {
        move |s| {
            if !awareness_active(s) || self.generation != s.setup.preview_generation {
                return;
            }
            let preview = &mut s.setup.awareness;
            if self.serial != preview.serial {
                return;
            }
            // Re-read the current lease before every action. Same-lease status
            // transitions keep the serial; replacement or terminal transitions
            // invalidate it and must not be relabeled by the old press.
            preview.refresh();
            if self.serial != preview.serial {
                return;
            }
            match intent {
                Intent::Review => preview.reset(Panel::Review(None)),
                Intent::List => list(s),
                Intent::Select(index) if preview.selected != Some(index) => {
                    preview.selected = Some(index);
                    preview.serial = preview.serial.wrapping_add(1);
                }
                Intent::Select(_) => {}
                Intent::Start => preview.start(),
                Intent::Pause => preview.reset(Panel::Paused),
                Intent::Stop => preview.reset(Panel::Off),
            }
        }
    }
}

fn actions() -> El {
    row().w_full().min_w(0.0).flex_wrap().gap(8.0)
}

fn source_kind(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Display => "Display",
        SourceKind::Window => "Application window",
    }
}

fn picker(s: &State, mut panel: El, sources: &[ScreenSource], attempt: Attempt) -> El {
    let t = &s.theme;
    let selected = s.setup.awareness.selected;
    if let Some(index) = selected {
        let source = &sources[index];
        let name = format!("{}: {}", source_kind(source.kind), source.label);
        panel = panel
            .child(
                theme::hint(t, &format!("Selected · {name}"))
                    .key("setup-awareness-selected")
                    .role("status")
                    .wrap_anywhere(),
            )
            .child(theme::hint(t, MONITORING));
        panel = panel.child(
            actions().child(
                theme::primary(
                    t,
                    "setup-awareness-start",
                    "Start",
                    attempt.press(Intent::Start),
                )
                .description(format!("{name}. {MONITORING}"))
                .on_mount(|_: &mut State, tx| {
                    tx.scroll_center_in_instant("setup-scroll", "setup-awareness-start")
                }),
            ),
        );
    }
    let mut choices = col()
        .key("setup-awareness-choices")
        .role("radiogroup")
        .label("Choose a source")
        .w_full()
        .min_w(0.0)
        .gap(8.0);
    for (index, source) in sources.iter().enumerate() {
        let key = format!("setup-awareness-source-{index}");
        let kind = source_kind(source.kind);
        let select = attempt.press(Intent::Select(index));
        let checked = selected == Some(index);
        let button = if checked {
            theme::primary(t, &key, kind, select)
        } else {
            theme::button(t, &key, kind, select)
        };
        choices = choices.child(
            actions()
                .center_y()
                .child(
                    button
                        .role("radio")
                        .checked(checked)
                        .label(format!("{kind}: {}", source.label)),
                )
                .child(
                    theme::hint(t, &source.label)
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                ),
        );
    }
    panel
        .child(theme::hint(t, "Choose one source and start within 60 seconds of listing. Selecting alone does not start monitoring."))
        .child(theme::hint(t, ELIGIBILITY).key("setup-awareness-eligibility"))
        .child(choices)
}

fn failure(error: ScreenError) -> (&'static str, &'static str) {
    match error {
        ScreenError::Denied => (
            "setup-awareness-denied",
            "Permission needed. The compositor denied access. Check desktop permissions before trying again.",
        ),
        ScreenError::Unsupported => (
            "setup-awareness-unsupported",
            "Screen awareness isn’t supported on this platform or compositor. Use a compatible Wayland desktop.",
        ),
        ScreenError::Unavailable => (
            "setup-awareness-unavailable",
            "Screen awareness unavailable. Check your Wayland connection and try again.",
        ),
        ScreenError::Lost => (
            "setup-awareness-revoked",
            "Access ended. The source changed or permission was revoked. List sources again.",
        ),
        ScreenError::Stale => (
            "setup-awareness-stale",
            "This choice is no longer valid. List sources again and choose a new source.",
        ),
        ScreenError::Timeout => (
            "setup-awareness-timeout",
            "Access timed out. Review permission to list sources again.",
        ),
        ScreenError::Busy => (
            "setup-awareness-busy",
            "Another source picker or preview is open. Stop it before trying again.",
        ),
        ScreenError::Closed => (
            "setup-awareness-closed",
            "The profile is closing. Reopen it before trying again.",
        ),
    }
}

pub(super) fn view(s: &State) -> El {
    use ScreenSnapshot::{Active, Empty, Failed, Listing, Sources, Stopped, Waiting};
    let t = &s.theme;
    let preview = &s.setup.awareness;
    let attempt = Attempt::current(s);
    let status =
        |key: &str, text: &str| theme::hint(t, text).key(key).role("status").wrap_anywhere();
    let stop = || {
        theme::button(
            t,
            "setup-awareness-stop",
            "Stop",
            attempt.press(Intent::Stop),
        )
    };
    let listing_actions = || {
        actions()
            .key("setup-awareness-listing-actions")
            .child(stop())
    };
    let review = || {
        theme::button(
            t,
            "setup-awareness-review",
            "Review access",
            attempt.press(Intent::Review),
        )
    };
    // Rune looks up the handler at the held path on release. Give each new
    // consent, choice or grant a distinct path, outside the stable editor.
    let mut panel = col()
        .key(format!(
            "setup-awareness-attempt-{}-{}",
            attempt.generation, attempt.serial
        ))
        .w_full()
        .min_w(0.0)
        .gap(8.0);
    // A redraw after sleep can precede the worker's queued notification. Read the
    // lease again before showing any metadata; source lists are shared, not copied.
    let live = preview
        .live
        .as_ref()
        .map(|live| Panel::Status(live.session.snapshot()));
    let current = live.as_ref().unwrap_or(&preview.panel);
    panel = match current {
        Panel::Off | Panel::Status(Stopped) => panel
            .child(status("setup-awareness-off", "Screen preview off. Review access to try it on a supported Wayland desktop."))
            .child(review()),
        Panel::Review(invalid) => {
            panel = panel
                .child(theme::hint(t, SCOPE).key("setup-awareness-disclosure"))
                .child(theme::hint(t, ELIGIBILITY).key("setup-awareness-eligibility"))
                .child(theme::hint(t, "Listing takes up to 10 seconds. Choose and start within 60 seconds or access ends. Start is separate and lasts up to 5 minutes."));
            if let Some(error) = invalid {
                panel = panel.child(theme::hint(t, &error.to_string())
                    .key("setup-awareness-invalid").role("alert"));
            }
            panel.child(actions()
                .child(theme::primary(t, "setup-awareness-list", "Allow listing", attempt.press(Intent::List)).description(SCOPE))
                .child(theme::button(t, "setup-awareness-cancel", "Cancel", attempt.press(Intent::Stop))))
        }
        Panel::Paused => panel
            .child(status("setup-awareness-paused", "Paused · Access ended. To resume, list sources again, choose one and start."))
            .child(actions()
                .child(theme::button(t, "setup-awareness-resume", "Resume…", attempt.press(Intent::Review)))
                .child(stop())),
        Panel::Status(Listing) => panel
            .child(listing_actions())
            .child(status("setup-awareness-listing", "Listing eligible sources… Monitoring hasn’t started.")),
        Panel::Status(Sources(sources)) => {
            let refresh = theme::button(t, "setup-awareness-refresh", "Refresh", attempt.press(Intent::Review))
                .description("End access and review permission to list again.");
            picker(s, panel.child(listing_actions().child(refresh)), sources, attempt)
        }
        Panel::Status(Waiting | Active(_)) => {
            let result = if let Panel::Status(Active(app)) = current {
                status("setup-awareness-active", &format!("Active · {app}"))
            } else {
                status("setup-awareness-waiting", "Waiting for an eligible active window on your chosen source.")
            };
            panel
                .child(actions()
                    .child(theme::primary(t, "setup-awareness-pause", "Pause", attempt.press(Intent::Pause))
                        .description("Disconnect now. Resuming requires a fresh choice."))
                    .child(stop())
                    .on_mount(|_: &mut State, tx| {
                        tx.focus("setup-awareness-pause", true);
                        tx.scroll_center_in_instant("setup-scroll", "setup-awareness-pause");
                    }))
                .child(result)
                .child(theme::hint(t, MONITORING))
        }
        Panel::Status(Empty) => panel
            .child(status("setup-awareness-empty", "No eligible sources. Windows may still be open. Check your exclusions or open a supported app."))
            .child(theme::hint(t, ELIGIBILITY).key("setup-awareness-eligibility"))
            .child(review()),
        Panel::Status(Failed(error)) => {
            let (key, message) = failure(*error);
            panel.child(theme::hint(t, message).key(key).role("alert")).child(review())
        }
    };
    col()
        .key("setup-awareness")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(theme::hint(t, "Only on this setup step. Pause before hiding it; some desktops don’t report when it’s hidden. Processed on this device. No screenshots, AI or network.").key("setup-awareness-local"))
        .child(theme::hint(t, PRIVACY).key("setup-awareness-privacy"))
        .child(panel)
        .child(theme::area_changed(
            t,
            "setup-awareness-exclusions",
            "Privacy exclusions (optional)",
            &preview.exclusions,
            |s| &mut s.setup.awareness.exclusions,
            2,
            |s, _| {
                if awareness_active(s) {
                    let preview = &mut s.setup.awareness;
                    let next = match preview.panel {
                        Panel::Review(_) => Panel::Review(None),
                        Panel::Paused => Panel::Paused,
                        _ => Panel::Off,
                    };
                    preview.reset(next);
                }
            },
        ))
        .child(theme::hint(t, "One app or title keyword per line, ignoring case. Edits end access. Exclusions stay in this step only and aren’t saved."))
}

#[cfg(feature = "ui-test")]
fn fixture(name: &str) -> &str {
    name.strip_suffix("-phone").unwrap_or(name)
}

#[cfg(feature = "ui-test")]
impl Preview {
    pub(super) fn capture_ready(&self, name: &str) -> bool {
        match (fixture(name), &self.panel) {
            ("onboarding-screen-consent", Panel::Review(None))
            | ("onboarding-screen-paused", Panel::Paused) => true,
            ("onboarding-screen-sources", Panel::Status(ScreenSnapshot::Sources(_))) => {
                self.selected.is_none()
            }
            ("onboarding-screen-active", Panel::Status(ScreenSnapshot::Active(app))) => {
                app == "Firefox"
            }
            _ => false,
        }
    }
}

#[cfg(feature = "ui-test")]
pub(super) fn preview(s: &mut State, scene: &str) {
    // Only render projections. Fixtures cannot mint a ScreenSession or ScreenChoice.
    let preview = &mut s.setup.awareness;
    preview.invalidate(true);
    match fixture(scene) {
        "onboarding-screen-consent" => preview.panel = Panel::Review(None),
        "onboarding-screen-paused" => preview.panel = Panel::Paused,
        "onboarding-screen-active" => {
            preview.receive(ScreenSnapshot::Active("Firefox".into()));
        }
        "onboarding-screen-sources" => {
            preview.receive(ScreenSnapshot::Sources(
                [
                    ScreenSource {
                        kind: SourceKind::Display,
                        label: "DP-1".into(),
                    },
                    ScreenSource {
                        kind: SourceKind::Window,
                        label: "Firefox".into(),
                    },
                ]
                .into(),
            ));
        }
        _ => unreachable!("unknown screen preview"),
    }
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Runtime as Ui, rune_json::Value as Node};
    use std::time::{Duration, Instant};

    const FRAME: f64 = 1.0 / 60.0;
    const PHONE: (f32, f32) = (390., 780.);

    fn screen(scene: &str, key: &str) -> Ui<State> {
        let mut ui = crate::test_app(scene, PHONE)
            .headless_runtime_with_on_ready(PHONE, Env::new(true, 1.0));
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(FRAME);
            if ui.find(key).is_some() {
                return ui;
            }
            assert!(Instant::now() < until, "missing {key} in {scene}");
            std::thread::yield_now();
        }
    }

    fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
        if tree.get("key").and_then(Node::as_str) == Some(key) {
            return Some(tree);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }

    fn shows(ui: &Ui<State>, key: &str, text: &str) {
        let tree = ui.accessibility_json();
        let item = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(
            item.to_string().contains(text),
            "{key} should show {text}: {item}"
        );
    }

    fn reveal(ui: &mut Ui<State>, key: &str) {
        ui.update(|_, tx| tx.scroll_center_in_instant("setup-scroll", key));
        ui.frame(FRAME);
    }

    fn press(ui: &mut Ui<State>, key: &str) {
        reveal(ui, key);
        ui.click(key);
        ui.frame(FRAME);
    }

    fn hold(ui: &mut Ui<State>, key: &str) -> (f32, f32) {
        reveal(ui, key);
        let (x, y) = ui.find(key).unwrap();
        ui.pointer_down(x, y);
        ui.frame(FRAME);
        assert!(ui.pressing());
        (x, y)
    }

    fn receive(ui: &mut Ui<State>, next: ScreenSnapshot) {
        ui.update(move |s, _| {
            s.setup.awareness.receive(next);
        });
        ui.frame(FRAME);
    }

    #[test]
    fn active_app_clears_on_pause_and_exclusion_edits() {
        let mut ui = screen("onboarding-screen-active-phone", "setup-awareness-active");
        shows(&ui, "setup-awareness-active", "Active · Firefox");
        shows(
            &ui,
            "setup-awareness-privacy",
            "banking, password and private windows",
        );
        shows(&ui, "setup-awareness-privacy", "can miss sensitive content");
        receive(&mut ui, ScreenSnapshot::Waiting);
        shows(
            &ui,
            "setup-awareness-waiting",
            "Waiting for an eligible active window",
        );
        assert!(!ui.accessibility_json().to_string().contains("Firefox"));
        receive(&mut ui, ScreenSnapshot::Active("Kate".into()));
        shows(&ui, "setup-awareness-active", "Active · Kate");
        let (x, y) = hold(&mut ui, "setup-awareness-pause");
        receive(&mut ui, ScreenSnapshot::Waiting);
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, "setup-awareness-paused", "Paused · Access ended");
        assert!(!ui.accessibility_json().to_string().contains("Kate"));
        press(&mut ui, "setup-awareness-resume");
        shows(&ui, "setup-awareness-list", "Allow listing");
        assert!(ui.find("setup-awareness-start").is_none());
        receive(&mut ui, ScreenSnapshot::Active("Firefox".into()));
        // After starting even at a different scroll position, both exits are on screen.
        for key in ["setup-awareness-pause", "setup-awareness-stop"] {
            let (x, y) = ui.find(key).unwrap();
            assert!((24.0..PHONE.0 - 24.0).contains(&x) && (24.0..PHONE.1 - 24.0).contains(&y));
        }
        ui.update(|_, tx| tx.focus("setup-awareness-exclusions", true));
        ui.frame(FRAME);
        ui.key(KeyEvent::from(Key::Text("payroll".into())));
        ui.frame(FRAME);
        shows(&ui, "setup-awareness-exclusions", "payroll");
        shows(&ui, "setup-awareness-off", "Screen preview off");
        assert!(!ui.accessibility_json().to_string().contains("Firefox"));
        let draft = serde_json::to_string(&ui.state.setup.snapshot(Step::Screen)).unwrap();
        assert!(!draft.contains("payroll"));
    }

    #[test]
    fn display_and_window_choices_require_separate_local_consent() {
        fn radio(tree: &Node, key: &str, name: &str, checked: bool) {
            let item = node(tree, key).unwrap();
            assert_eq!(
                item.get("role").and_then(Node::as_str),
                Some("radio-button")
            );
            assert_eq!(item.get("name").and_then(Node::as_str), Some(name));
            let state = if checked { "checked" } else { "unchecked" };
            assert!(
                item.get("states")
                    .and_then(Node::as_array)
                    .unwrap()
                    .iter()
                    .any(|entry| entry.as_str() == Some(state))
            );
        }
        let mut ui = screen(
            "onboarding-screen-sources-phone",
            "setup-awareness-source-0",
        );
        let before = ui.accessibility_json();
        radio(&before, "setup-awareness-source-0", "Display: DP-1", false);
        radio(
            &before,
            "setup-awareness-source-1",
            "Application window: Firefox",
            false,
        );
        assert!(node(&before, "setup-awareness-start").is_none());
        press(&mut ui, "setup-awareness-source-0");
        shows(&ui, "setup-awareness-selected", "Display: DP-1");
        press(&mut ui, "setup-awareness-source-1");
        let after = ui.accessibility_json();
        radio(&after, "setup-awareness-source-0", "Display: DP-1", false);
        radio(
            &after,
            "setup-awareness-source-1",
            "Application window: Firefox",
            true,
        );
        shows(&ui, "setup-awareness-start", "not keyboard focus");
        shows(
            &ui,
            "setup-awareness-start",
            "limits what’s shown, not what’s shared",
        );
        shows(
            &ui,
            "setup-awareness-eligibility",
            "require a unique app label",
        );
        assert!(node(&after, "setup-awareness-active").is_none());
        assert!(node(&after, "setup-awareness-waiting").is_none());
        press(&mut ui, "setup-awareness-refresh");
        shows(
            &ui,
            "setup-awareness-disclosure",
            "all windows, including titles",
        );
        shows(
            &ui,
            "setup-awareness-disclosure",
            "never shows or saves them",
        );
        assert!(ui.find("setup-awareness-start").is_none());
        press(&mut ui, "setup-awareness-cancel");
        shows(&ui, "setup-awareness-off", "Screen preview off");

        // A completed listing must not swallow a Stop in flight.
        receive(&mut ui, ScreenSnapshot::Listing);
        let (x, y) = hold(&mut ui, "setup-awareness-stop");
        receive(
            &mut ui,
            ScreenSnapshot::Sources(
                [ScreenSource {
                    kind: SourceKind::Display,
                    label: "DP-1".into(),
                }]
                .into(),
            ),
        );
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, "setup-awareness-off", "Screen preview off");
        assert!(ui.find("setup-awareness-source-0").is_none());
    }

    #[test]
    fn held_allow_cannot_authorize_a_replacement_source() {
        let mut ui = screen(
            "onboarding-screen-sources-phone",
            "setup-awareness-source-1",
        );
        press(&mut ui, "setup-awareness-source-1");
        let key = "setup-awareness-start";
        let (x, y) = hold(&mut ui, key);
        ui.update(|s, _| {
            preview(s, "onboarding-screen-sources-phone");
            Attempt::current(s).press(Intent::Select(1))(s);
        });
        ui.frame(FRAME);
        assert_eq!(ui.find(key), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(
            &ui,
            "setup-awareness-selected",
            "Application window: Firefox",
        );
        shows(&ui, key, "Start");
        // A deliberate press reaches the typed authorization gate. No fixture
        // can create the real session needed for a successful grant.
        press(&mut ui, key);
        shows(&ui, "setup-awareness-stale", "choice is no longer valid");
        assert!(ui.find("setup-awareness-selected").is_none());

        press(&mut ui, "setup-awareness-review");
        let key = "setup-awareness-list";
        let (x, y) = hold(&mut ui, key);
        ui.update(|s, _| {
            Attempt::current(s).press(Intent::Stop)(s);
            Attempt::current(s).press(Intent::Review)(s);
        });
        ui.frame(FRAME);
        assert_eq!(ui.find(key), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, key, "Allow listing");
        press(&mut ui, key);
        shows(
            &ui,
            "setup-awareness-unavailable",
            "Check your Wayland connection",
        );

        // Identical-looking replacements are separate leases. The old release
        // must not stop a new picker or pause a new preview.
        for (scene, exit, remaining) in [
            (
                "onboarding-screen-sources-phone",
                "setup-awareness-stop",
                "setup-awareness-source-0",
            ),
            (
                "onboarding-screen-active-phone",
                "setup-awareness-pause",
                "setup-awareness-active",
            ),
        ] {
            ui.update(|s, _| preview(s, scene));
            ui.frame(FRAME);
            let (x, y) = hold(&mut ui, exit);
            ui.update(|s, _| preview(s, scene));
            ui.frame(FRAME);
            assert_eq!(ui.find(exit), Some((x, y)));
            ui.pointer_up(x, y);
            ui.frame(FRAME);
            assert!(ui.find(remaining).is_some());
        }
    }

    #[test]
    fn empty_denied_unavailable_and_revoked_explain_local_processing() {
        use ScreenError::{Busy, Denied, Lost, Unavailable, Unsupported};
        use ScreenSnapshot::{Active, Empty, Failed};
        let mut ui = screen("onboarding-screen-consent-phone", "setup-awareness-list");
        shows(&ui, "setup-awareness-list", "filters titles locally");
        shows(&ui, "setup-awareness-local", "Only on this setup step");
        shows(&ui, "setup-awareness-local", "Pause before hiding");
        shows(
            &ui,
            "setup-awareness-disclosure",
            "while listing, choosing, waiting and previewing",
        );
        ui.update(|_, tx| tx.focus("setup-awareness-exclusions", true));
        ui.frame(FRAME);
        ui.key(KeyEvent::from(Key::Text("x".repeat(129).into())));
        ui.frame(FRAME);
        press(&mut ui, "setup-awareness-list");
        shows(&ui, "setup-awareness-invalid", "128 characters");
        assert!(ui.find("setup-awareness-unavailable").is_none());
        for (outcome, key, message) in [
            (
                Empty,
                "setup-awareness-empty",
                "No eligible sources. Windows may still be open",
            ),
            (
                Failed(Denied),
                "setup-awareness-denied",
                "Permission needed",
            ),
            (
                Failed(Busy),
                "setup-awareness-busy",
                "Another source picker or preview is open",
            ),
            (
                Failed(Unsupported),
                "setup-awareness-unsupported",
                "isn’t supported",
            ),
            (
                Failed(Unavailable),
                "setup-awareness-unavailable",
                "Screen awareness unavailable",
            ),
            (
                Failed(Lost),
                "setup-awareness-revoked",
                "permission was revoked",
            ),
        ] {
            receive(&mut ui, Active("Firefox".into()));
            receive(&mut ui, outcome);
            shows(&ui, key, message);
            shows(&ui, "setup-awareness-local", "Processed on this device");
            shows(&ui, "setup-awareness-review", "Review access");
            assert!(!ui.accessibility_json().to_string().contains("Firefox"));
            assert!(ui.find("setup-awareness-pause").is_none());
        }
    }
}
