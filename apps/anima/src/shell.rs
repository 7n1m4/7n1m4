// SPDX-License-Identifier: MIT
//! The Rune thread owns view state only. The application runtime owns every
//! durable edit, even when more than one native window is open.

use crate::{
    Location, adaptive, chat, data, integrations, library, memory, onboarding, providers, settings,
    stage, story, theme, voice,
};
use anima_core::{
    CoreEvent,
    settings::{
        AudioDeviceSettings, CaptionsSettings, CardsSettings, ChatProviderSettings, ChatSettings,
        ConsciousnessSettings, ControlStripSettings, DatingSimSettings, FactorioSettings,
        GeneralSettings,
        HearingSettings, Live2dSettings, LocalLlmSettings, MmdSettings, OnboardingSettings,
        PositioningSettings, SettingsSection, SpeechSettings, SpineSettings, StageModelSettings,
        StageWindowSettings, ThemeSettings, UserProfileSettings, VisionSettings,
    },
};
use anima_runtime::{
    AppEvent, OpenError, Runtime, RuntimeHandle,
    chat::TurnOutcome,
    settings::{
        ChatWindowMode, ChatWindowPlacement, ChatWindowSettings, ModelFavoritesSettings,
        SettingsError, ThemeRead,
    },
    voice::{CaptionMode, MouthPose, VoiceError, VoiceEvent, VoiceRoute},
};
use anima_store::{StoredCard, StoredSession};
use rune::{
    AppHandle, Cx, El, Key, KeyEvent, SharedWindowSpec, Tx, WindowHandle, col, el, row, text,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Stage,
    Chat,
    Settings,
    Onboarding,
    Providers,
    Cards,
    Sessions,
    Appearance,
    About,
    Memory,
    Data,
    Voice,
    Story,
    Integrations,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opening,
    Ready,
    Failed(OpenError),
    Draining,
    Closing,
    RetryClose,
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstRun {
    Inactive,
    Required,
    // The write already succeeded. Retry only the read, never the action.
    Refreshing,
    RetryRead,
    RecoverWrite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScreenProfile {
    Current,
    Refreshing,
    Failed,
}

type OpenedProfile = (Runtime, broadcast::Receiver<AppEvent>, Snapshot);

const PROFILE_NOTICE: &str = "Could not refresh the profile. Your last view is still here.";
const PREFERENCE_NOTICE: &str = "Some preferences could not be loaded. Open Settings to retry.";
const COLOR_INTERVAL_MS: i64 = 1000;

/// Only count a frame for which Rune reports actual presentation, not a
/// skeleton, CPU render completion, or an offscreen frame.
pub(crate) struct Launch {
    start: Instant,
    character: AtomicBool,
    measured: AtomicBool,
    pending: Mutex<std::collections::VecDeque<u64>>,
}
impl Launch {
    pub(crate) fn new(start: Instant) -> Self {
        Self {
            start,
            character: AtomicBool::new(false),
            measured: AtomicBool::new(false),
            pending: Mutex::default(),
        }
    }
    fn subscribed(&self) {
        eprintln!(
            "Anima runtime subscription: {} us",
            self.start.elapsed().as_micros()
        );
    }
    pub(crate) fn encoded(&self, seq: u64) {
        if self.measured.load(Ordering::Relaxed) || !self.character.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut queue) = self.pending.lock() {
            if queue.len() == 64 {
                queue.pop_front();
            }
            queue.push_back(seq);
        }
    }
    pub(crate) fn presented(&self, seq: u64, instant: Instant) {
        if self.measured.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut queue) = self.pending.lock() {
            while queue.front().is_some_and(|n| *n < seq) {
                queue.pop_front();
            }
            if queue.front() == Some(&seq) {
                self.measured.store(true, Ordering::Relaxed);
                queue.clear();
                eprintln!(
                    "Anima first character presented: {} us",
                    instant.saturating_duration_since(self.start).as_micros()
                );
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Reload {
    profile: bool,
    theme: bool,
    general: bool,
    // Refresh the stage only after resolving its potentially changed owner.
    stage: bool,
}

impl Reload {
    const ALL: Self = Self {
        profile: true,
        theme: true,
        general: true,
        stage: false,
    };

    fn pending(self) -> bool {
        self.profile || self.theme || self.general
    }

    fn include(&mut self, other: Self) {
        self.profile |= other.profile;
        self.theme |= other.theme;
        self.general |= other.general;
        self.stage |= other.stage;
    }
}

struct ProfileSnapshot {
    setup: OnboardingSettings,
    startup: Option<(ChatWindowSettings, bool)>,
    parked_draft: Option<String>,
    card: String,
    session: Option<StoredSession>,
    sessions: Vec<StoredSession>,
    sessions_revision: anima_runtime::sessions::SessionsRevision,
    cards: Vec<StoredCard>,
}

impl ProfileSnapshot {
    async fn read(h: &RuntimeHandle, initial: bool) -> Result<Self, OpenError> {
        let (setup, startup, cards, session, sessions, library) = tokio::join!(
            async {
                if initial {
                    h.onboarding_for_setup().await
                } else {
                    h.settings::<OnboardingSettings>().await
                }
            },
            async {
                if !initial {
                    return Ok(None);
                }
                let (window, strip) =
                    tokio::join!(h.settings::<ChatWindowSettings>(), h.strip_for_display());
                let mut window = window.map_err(|_| OpenError::Storage)?;
                if window.mode == ChatWindowMode::Fullscreen && !window.fullscreen_enabled {
                    window.mode = ChatWindowMode::Floating;
                }
                let open_chat = match strip {
                    Ok(strip) => strip.chat_open,
                    Err(SettingsError::Invalid) => false,
                    Err(_) => return Err(OpenError::Storage),
                };
                Ok(Some((window, open_chat)))
            },
            h.settings::<CardsSettings>(),
            h.active_session(),
            h.sessions_with_revision(),
            h.cards()
        );
        let session = session.map_err(|_| OpenError::Storage)?;
        let (sessions, sessions_revision) = sessions.map_err(|_| OpenError::Storage)?;
        let parked_draft = if initial && session.is_some() {
            Some(h.draft("").await.map_err(|_| OpenError::Storage)?)
        } else {
            None
        };
        Ok(Self {
            startup: startup?,
            parked_draft,
            setup: setup.map_err(|_| OpenError::Storage)?,
            card: cards.map_err(|_| OpenError::Storage)?.active_card_id,
            session,
            sessions,
            sessions_revision,
            cards: library.map_err(|_| OpenError::Storage)?,
        })
    }
}

/// None means this section was not invalidated. A failed read must never be
/// treated as an absent row: the corresponding editor remains unavailable.
pub(crate) struct Snapshot {
    theme: Option<Result<ThemeRead, SettingsError>>,
    general: Option<Result<GeneralSettings, SettingsError>>,
    profile: Result<Option<ProfileSnapshot>, OpenError>,
}

impl Snapshot {
    pub(crate) async fn read(h: &RuntimeHandle) -> Result<Self, OpenError> {
        Self::load(h, Reload::ALL, true).await
    }

    async fn load(h: &RuntimeHandle, requested: Reload, initial: bool) -> Result<Self, OpenError> {
        let (theme, general, profile) = tokio::join!(
            async {
                if requested.theme {
                    Some(h.theme_for_display().await)
                } else {
                    None
                }
            },
            async {
                if requested.general {
                    Some(h.general_for_display().await)
                } else {
                    None
                }
            },
            async {
                if requested.profile {
                    Some(ProfileSnapshot::read(h, initial).await)
                } else {
                    None
                }
            }
        );
        // Only known local decode errors are recoverable at startup. Never
        // attach a profile whose storage or service could not actually be read.
        if initial
            && (matches!(
                theme,
                Some(Err(SettingsError::Storage | SettingsError::Runtime(_)))
            ) || matches!(
                general,
                Some(Err(SettingsError::Storage | SettingsError::Runtime(_)))
            ))
        {
            return Err(OpenError::Storage);
        }
        // Startup requires a complete owner. Later section retries must not
        // lose a good preference read to an unrelated library read failure.
        let profile = profile.transpose();
        if initial && let Err(error) = profile {
            return Err(error);
        }
        Ok(Self {
            theme,
            general,
            profile,
        })
    }
}

struct WindowChange {
    target: ChatWindowSettings,
    deadline: Instant,
    opening: Option<WindowHandle>,
    saving: bool,
    cancelled: bool,
}

// Expiring or replacing a stage effect does not make its occurrence live again.
struct CueDelivery {
    message_id: String,
    last_ordinal: u64,
}

/// The ticket belongs to the runtime. This window retains only an exact stop
/// handle and the latest consumed position, never a second reply or audio queue.
enum ReplySpeech {
    Pending(VoiceRoute),
    Playing {
        route: VoiceRoute,
        cancel: Box<dyn Fn() + Send + Sync>,
        progress: watch::Receiver<(usize, usize, MouthPose, u64)>,
        mode: CaptionMode,
        position: Option<(usize, usize)>,
    },
}

#[derive(Default)]
struct SessionActivation {
    writing: bool,
    queued: Option<String>,
    failure: Option<ActivationFailure>,
    receipt: u64,
}

#[derive(Clone, Copy)]
enum ActivationFailure {
    Unavailable,
    NotSaved,
}

/// One shared state across the primary companion and optional chat window.
pub struct State {
    pub screen: Screen,
    pub(crate) theme: theme::Theme,
    pub(crate) theme_settings: ThemeSettings,
    pub(crate) chat: chat::Chat,
    pub(crate) stage: stage::Stage,
    pub(crate) setup: onboarding::Setup,
    pub(crate) setup_completed: bool,
    pub(crate) settings: settings::Settings,
    pub(crate) providers: providers::Providers,
    pub(crate) library: library::Library,
    pub(crate) adaptive: adaptive::Mobile,
    pub(crate) memory: memory::Memory,
    pub data: data::Data,
    pub(crate) story: story::Story,
    pub(crate) integrations: integrations::Integrations,
    pub(crate) voice: voice::VoiceView,
    pub(crate) window: ChatWindowSettings,
    pub(crate) mobile: bool,
    pub(crate) more: bool,
    pub(crate) notice: Option<String>,
    pub(crate) card_id: String,
    pub(crate) card_name: String,
    pub(crate) chat_card_id: String,
    pub(crate) chat_name: String,
    pub(crate) session_id: String,
    pub(crate) sessions: Vec<StoredSession>,
    pub(crate) cards: Vec<StoredCard>,
    pub(crate) app: AppHandle<State>,
    pub(crate) executor: tokio::runtime::Handle,
    workers: Option<tokio::runtime::Runtime>,
    owner: Option<Arc<Runtime>>,
    relay: Option<tokio::task::JoinHandle<()>>,
    location: Location,
    phase: Phase,
    launch: Arc<Launch>,
    primary: Option<WindowHandle>,
    primary_closed: bool,
    detached: Option<WindowHandle>,
    retiring: Option<WindowHandle>,
    changing: Option<WindowChange>,
    stack: Vec<Screen>,
    refresh_busy: bool,
    refresh_again: Reload,
    screen_profile: ScreenProfile,
    draining_preferences: settings::PreferenceSaves,
    task_epoch: u64,
    first_run: FirstRun,
    hidden: bool,
    primary_focused: bool,
    primary_width: std::cell::Cell<f32>,
    reduce_motion: bool,
    system_reduced_motion: std::cell::Cell<bool>,
    system_text_scale: std::cell::Cell<f32>,
    scaled_conversation: Option<theme::Theme>,
    preview: Option<theme::Theme>,
    color_sample: Option<i64>,
    activation: u64,
    selecting_chat: bool,
    session_activation: SessionActivation,
    return_focus: Option<&'static str>,
    cue_delivery: Option<CueDelivery>,
    speech_generation: u64,
    spoken_message: Option<String>,
    speech: Option<ReplySpeech>,
    #[cfg(feature = "ui-test")]
    temp: Option<tempfile::TempDir>,
    #[cfg(feature = "ui-test")]
    scene: Option<String>,
    #[cfg(feature = "ui-test")]
    scene_reveal: Option<(&'static str, &'static str)>,
}

impl Drop for State {
    fn drop(&mut self) {
        chat::invalidate_filler(self);
        if let Some(task) = self.relay.take() {
            task.abort();
        }
        self.owner.take();
        if let Some(workers) = self.workers.take() {
            workers.shutdown_background();
        }
    }
}

impl State {
    pub(super) fn new(
        location: Location,
        workers: tokio::runtime::Runtime,
        app: AppHandle<State>,
        launch: Arc<Launch>,
    ) -> Self {
        let theme_settings = ThemeSettings::default();
        Self {
            screen: Screen::Stage,
            theme: theme::Theme::new(&theme_settings, true),
            theme_settings,
            chat: Default::default(),
            stage: Default::default(),
            setup: Default::default(),
            setup_completed: false,
            settings: Default::default(),
            providers: Default::default(),
            library: Default::default(),
            adaptive: Default::default(),
            memory: Default::default(),
            data: Default::default(),
            story: Default::default(),
            integrations: Default::default(),
            voice: Default::default(),
            window: Default::default(),
            mobile: cfg!(any(target_os = "android", target_os = "ios")),
            more: false,
            notice: None,
            card_id: String::new(),
            card_name: String::new(),
            chat_card_id: String::new(),
            chat_name: String::new(),
            session_id: String::new(),
            sessions: Vec::new(),
            cards: Vec::new(),
            app,
            executor: workers.handle().clone(),
            workers: Some(workers),
            owner: None,
            relay: None,
            location,
            phase: Phase::Opening,
            launch,
            primary: None,
            primary_closed: false,
            detached: None,
            retiring: None,
            changing: None,
            stack: Vec::new(),
            refresh_busy: false,
            refresh_again: Reload::default(),
            screen_profile: ScreenProfile::Current,
            draining_preferences: Default::default(),
            task_epoch: 0,
            first_run: FirstRun::Inactive,
            hidden: false,
            primary_focused: false,
            primary_width: std::cell::Cell::new(0.),
            reduce_motion: true,
            system_reduced_motion: std::cell::Cell::new(false),
            system_text_scale: std::cell::Cell::new(1.),
            scaled_conversation: None,
            preview: None,
            color_sample: None,
            activation: 0,
            selecting_chat: false,
            session_activation: SessionActivation::default(),
            return_focus: None,
            cue_delivery: None,
            speech_generation: 0,
            spoken_message: None,
            speech: None,
            #[cfg(feature = "ui-test")]
            temp: None,
            #[cfg(feature = "ui-test")]
            scene: None,
            #[cfg(feature = "ui-test")]
            scene_reveal: None,
        }
    }

    pub(crate) fn open_window(&mut self, window: WindowHandle) {
        if self.phase == Phase::Closed {
            return;
        }
        self.primary = Some(window);
        if self.phase == Phase::Opening {
            self.open();
        }
    }

    fn open(&mut self) {
        self.phase = Phase::Opening;
        let location = self.location.clone();
        let app = self.app.clone();
        let launch = self.launch.clone();
        self.executor.spawn(async move {
            let opened = async {
                let profile = tokio::task::spawn_blocking(move || location.open())
                    .await
                    .map_err(|_| OpenError::Storage)??;
                let h = profile.handle();
                let mut events = h.subscribe();
                launch.subscribed();
                let snapshot = loop {
                    let snapshot = Snapshot::read(&h).await;
                    match events.try_recv() {
                        Err(broadcast::error::TryRecvError::Empty) => break snapshot?,
                        Err(broadcast::error::TryRecvError::Closed) => {
                            return Err(OpenError::Storage);
                        }
                        Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                    }
                    // Discard only invalidations that the next read supersedes.
                    events = events.resubscribe();
                };
                Ok::<_, OpenError>((profile, events, snapshot))
            }
            .await;
            app.update(move |s, _| s.opened(opened));
        });
    }

    fn opened(&mut self, opened: Result<OpenedProfile, OpenError>) {
        if self.phase != Phase::Opening {
            return;
        }
        match opened {
            Err(error) => self.phase = Phase::Failed(error),
            Ok((profile, events, snapshot)) => {
                self.attach(profile, events);
                self.apply(snapshot, true);
                if self.screen == Screen::Chat && self.free_chat() {
                    self.open_detached();
                }
            }
        }
    }

    fn attach(&mut self, profile: Runtime, events: broadcast::Receiver<AppEvent>) {
        self.owner = Some(Arc::new(profile));
        self.phase = Phase::Ready;
        self.listen(events);
    }

    fn listen(&mut self, mut events: broadcast::Receiver<AppEvent>) {
        let app = self.app.clone();
        self.relay = Some(self.executor.spawn(async move {
            loop {
                let first = match events.recv().await {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        // The surviving tail cannot establish a live admission.
                        events = events.resubscribe();
                        AppEvent::CoreResyncRequired
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let mut pending = vec![first];
                while pending.len() < 256
                    && !matches!(pending.last(), Some(AppEvent::CoreResyncRequired))
                {
                    match events.try_recv() {
                        Ok(event) => pending.push(event),
                        Err(broadcast::error::TryRecvError::Lagged(_)) => {
                            events = events.resubscribe();
                            pending.clear();
                            pending.push(AppEvent::CoreResyncRequired);
                        }
                        Err(_) => break,
                    }
                }
                let (next, applied) = tokio::sync::oneshot::channel();
                app.update(move |s, _| {
                    s.apply_events(pending);
                    let _ = next.send(());
                });
                if applied.await.is_err() {
                    break;
                }
            }
        }));
    }

    pub(crate) fn interactive(&self) -> bool {
        self.phase == Phase::Ready
    }

    pub(crate) fn selecting_chat(&self) -> bool {
        self.selecting_chat
    }

    /// Distinguish returning to the same chat from staying on the original visit.
    pub(crate) fn chat_navigation(&self) -> u64 {
        self.activation
    }

    pub(crate) fn ready(&self) -> bool {
        matches!(self.phase, Phase::Ready | Phase::Draining)
    }
    pub fn runtime_handle(&self) -> Option<RuntimeHandle> {
        self.ready()
            .then(|| self.owner.as_ref().map(|owner| owner.handle()))
            .flatten()
    }

    pub(crate) fn task<T, F>(
        &self,
        run: impl FnOnce(RuntimeHandle) -> F + Send + 'static,
        apply: impl FnOnce(&mut State, T) + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        self.task_with_tx(run, move |s, value, _| apply(s, value));
    }

    /// Complete a worker operation in the current UI transaction, subject to
    /// the same profile and shutdown fence as other task receipts.
    pub(crate) fn task_with_tx<T, F>(
        &self,
        run: impl FnOnce(RuntimeHandle) -> F + Send + 'static,
        apply: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let Some(handle) = self.runtime_handle() else {
            return;
        };
        let app = self.app.clone();
        let epoch = self.task_epoch;
        self.executor.spawn(async move {
            let result = run(handle).await;
            app.update(move |s, tx| {
                if s.ready() && s.task_epoch == epoch {
                    apply(s, result, tx)
                }
            });
        });
    }

    pub(crate) fn window_hidden(&self) -> bool {
        self.hidden || self.primary_closed
    }

    // A transfer can briefly mount the same conversation in two windows.
    // Picker ownership follows the committed layout, not native presentation.
    pub(crate) fn committed_chat_host(&self) -> Option<chat::images::Host> {
        if self.changing.is_some() || self.retiring.is_some() {
            return None;
        }
        if let Some(window) = &self.detached {
            return (!window.is_closed() && window.failure().is_none())
                .then_some(chat::images::Host::Detached);
        }
        (!self.window_hidden()
            && (self.screen == Screen::Chat || self.mobile && self.screen == Screen::Stage))
            .then_some(chat::images::Host::Primary)
    }

    pub(crate) fn chat_host(&self) -> Option<chat::images::Host> {
        self.committed_chat_host()
            .filter(|_| self.detached.as_ref().is_none_or(WindowHandle::is_ready))
    }

    pub(crate) fn desktop_chat_presented(&self) -> bool {
        !self.mobile
            && ((self.screen == Screen::Chat && !self.window_hidden())
                || self
                    .detached
                    .as_ref()
                    .is_some_and(|window| !window.is_closed()))
    }

    /// Only the primary Appearance page sees a draft. A detached conversation
    /// shares this state but always paints the persisted palette.
    pub(crate) fn page_theme(&self) -> &theme::Theme {
        self.preview.as_ref().unwrap_or(&self.theme)
    }

    pub(crate) fn conversation_theme(&self) -> &theme::Theme {
        self.scaled_conversation.as_ref().unwrap_or(&self.theme)
    }

    pub(crate) fn conversation_scale_ready(&self) -> bool {
        self.conversation_theme().kit.text_scale() == self.system_text_scale.get()
    }

    fn reduced_motion(&self) -> bool {
        self.reduce_motion || self.system_reduced_motion.get()
    }

    fn cycles(&self) -> bool {
        let reduced = self.reduced_motion();
        (!self.window_hidden()
            && theme::Theme::cycles(settings::appearance::active_theme(self), reduced))
            || (self.detached.is_some() && theme::Theme::cycles(&self.theme_settings, reduced))
    }

    // Shared windows have separate Rune clocks. Only one schedules the shared
    // palette: the companion, or the conversation if it is the last window.
    fn window_motion(&self, cx: &mut Cx<State>, detached: bool) {
        let system = cx.system_reduced_motion();
        cx.reduced_motion(self.reduce_motion || system);
        let scale = theme::system_text_scale(cx.system_text_scale());
        if self.system_text_scale.replace(scale) != scale {
            self.app.wake();
        }
        if self.primary_closed != detached {
            return;
        }
        if self.system_reduced_motion.replace(system) != system {
            // Only Cx exposes the host preference. Rebuild control tokens in
            // the next mutable pass without modifying the user's preference.
            self.app.wake();
        }
        if self.interactive() && self.cycles() {
            let now = cx.unix_ms();
            cx.wake_at_unix(
                now.saturating_add(COLOR_INTERVAL_MS - now.rem_euclid(COLOR_INTERVAL_MS)),
            );
        }
    }

    pub(crate) fn repaint_theme(&mut self) {
        let reduced = self.reduced_motion();
        let millis = self.color_sample.unwrap_or_default().rem_euclid(3_600_000) as u64;
        self.theme = theme::Theme::at_millis(&self.theme_settings, reduced, millis);
        self.scaled_conversation = self.theme.scaled_conversation(self.system_text_scale.get());
        let active = settings::appearance::active_theme(self);
        self.preview = (active != &self.theme_settings)
            .then(|| theme::Theme::at_millis(active, reduced, millis));
    }

    fn poll_color(&mut self, tx: &Tx) -> bool {
        if self.window_hidden() && self.detached.is_none() {
            return false;
        }
        // Use the same wall-clock boundary as the view-owned wake. Repeated
        // commits in a bucket cannot rotate again or postpone the next tick.
        let sample = self.cycles().then(|| {
            let now = tx.unix_ms();
            now.saturating_sub(now.rem_euclid(COLOR_INTERVAL_MS))
        });
        if self.color_sample == sample
            && self.theme.reduced_motion == self.reduced_motion()
            && self.conversation_scale_ready()
        {
            return false;
        }
        self.color_sample = sample;
        self.repaint_theme();
        true
    }

    fn side_by_side(&self) -> bool {
        self.screen == Screen::Chat
            && !self.mobile
            && self.window.mode == ChatWindowMode::Floating
            && self.primary_width.get() >= 840.
    }

    pub(crate) fn stage_visible(&self) -> bool {
        !self.window_hidden()
            && stage::accepts_reply(self)
            && (self.screen == Screen::Stage
                || (self.screen == Screen::Chat
                    && (self.mobile || self.detached.is_some() || self.side_by_side())))
    }

    pub(crate) fn speech_generation(&self) -> u64 {
        self.speech_generation
    }

    pub(crate) fn stop_reply_effects(&mut self, session: &str, message: &str) {
        // A deferred Stop may arrive after switching conversations or after a
        // replacement reply for the same actor. Neither belongs to that Stop.
        if session != self.session_id
            || self.chat_card_id != self.card_id
            || !self
                .runtime_handle()
                .is_some_and(|h| h.is_current_turn(session, message, &self.chat_card_id))
        {
            return;
        }
        self.stage.stop_motion(&self.chat_card_id);
        self.cancel_pending_speech();
    }

    pub(crate) fn cancel_pending_speech(&mut self) {
        // Unlike retire_speech (also used to admit a new reply), this is
        // an interruption, including before a first Send knows its session.
        chat::invalidate_filler(self);
        self.chat.clear_cue();
        self.retire_speech();
        // Even an intact Turn(0) + TurnFinished pair can have queued while
        // hidden, or before A → B → A. Retire effects, not the chat snapshot.
        self.spoken_message = self
            .runtime_handle()
            .and_then(|h| h.current_turn_id(&self.session_id));
    }

    fn retire_speech(&mut self) {
        self.speech_generation = self.speech_generation.wrapping_add(1);
        if let Some(delivery) = self.cue_delivery.take() {
            self.spoken_message = Some(delivery.message_id);
        }
        if let Some(ReplySpeech::Playing { cancel, .. }) = self.speech.take() {
            cancel();
            self.stage.captions.stop();
            stage::spoken_level(self, MouthPose::default());
        }
    }

    fn owns_reply_actor(&self) -> bool {
        self.interactive()
            && !self.window_hidden()
            && matches!(self.screen, Screen::Stage | Screen::Chat)
            && stage::accepts_reply(self)
            && self.chat.accepts_effects()
            && !self.card_id.is_empty()
            && !self.card_name.trim().is_empty()
            && self.chat_card_id == self.card_id
    }

    /// Only the primary conversation can offer or retain a one-Send grant.
    /// The detached window shares this State and also runs chat::poll. A Send
    /// in progress is still foreground, even before its session ID is known.
    pub(crate) fn filler_foreground(&self) -> bool {
        self.primary_focused
            && !self.screen_profile_failed()
            && (self.mobile || self.screen == Screen::Chat)
            && !self.selecting_chat
            && !self.more
            && !adaptive::obscured(self)
            && self.detached.is_none()
            && self.changing.is_none()
            && self.retiring.is_none()
            && self.owns_reply_actor()
            && self.app.is_minimized() != Some(true)
    }

    fn owns_reply(&self, message: &str) -> bool {
        self.owns_reply_actor()
            && self
                .runtime_handle()
                .is_some_and(|h| h.is_current_turn(&self.session_id, message, &self.card_id))
    }

    fn cue_message(&self) -> Option<&str> {
        self.cue_delivery
            .as_ref()
            .map(|delivery| delivery.message_id.as_str())
    }

    fn begin_reply(&mut self, message: String) {
        if self.cue_message() == Some(message.as_str())
            || self.spoken_message.as_ref() == Some(&message)
            || !self.owns_reply(&message)
        {
            return;
        }
        self.chat.clear_cue();
        self.retire_speech();
        self.cue_delivery = Some(CueDelivery {
            message_id: message,
            last_ordinal: 0,
        });
    }

    fn prepare_speech(&mut self, message: String) {
        if self.spoken_message.as_ref() == Some(&message) || !self.owns_reply(&message) {
            return;
        }
        self.spoken_message = Some(message);
        self.speech = self
            .runtime_handle()
            .and_then(|h| h.voice_route().ok())
            .map(ReplySpeech::Pending);
    }

    /// A brand-new chat may learn its ID after both admission and completion.
    /// Only the still-owned submit receipt (not a snapshot replay) arms speech.
    pub(crate) fn first_reply(&mut self, message: &str) {
        self.begin_reply(message.to_owned());
        if self.cue_message() == Some(message) {
            self.prepare_speech(message.to_owned());
        }
    }

    /// Wait for both independent reads: a session can change speaker without
    /// changing ID, and a terminal notification does not carry reply text.
    pub(crate) fn admit_completed_speech(&mut self) {
        if !matches!(self.speech, Some(ReplySpeech::Pending(_)))
            || self.refresh_busy
            || self.refresh_again.profile
        {
            return;
        }
        let Some(enabled) = self.chat.automatic_speech() else {
            return;
        };
        let Some(turn) = self.chat.caption_turn() else {
            return;
        };
        if turn.outcome.is_none() {
            return;
        }
        if !enabled
            || turn.outcome != Some(TurnOutcome::Complete)
            || turn.text.trim().is_empty()
            || self.spoken_message.as_ref() != Some(&turn.message_id)
            || turn.session_id != self.session_id
            || turn.character_id != self.card_id
            || !self.owns_reply(&turn.message_id)
        {
            self.retire_speech();
            return;
        }
        let Some(ReplySpeech::Pending(route)) = self.speech.take() else {
            return;
        };
        let message_id = turn.message_id.clone();
        let generation = self.speech_generation;
        let mode = stage::captions::mode(self);
        let (sender, progress) = watch::channel((0, 0, MouthPose::default(), 0u64));
        let app = self.app.clone();
        let ticket = {
            // Admission is synchronous: a subsequent Stop owns the exact
            // canceller before the executor can deliver anything to Rune.
            let _entered = self.executor.enter();
            route.speak_captioned(
                turn.text.clone(),
                Default::default(),
                mode,
                move |index, chunk, pose| {
                    sender.send_modify(|sample| {
                        *sample = (index, chunk, pose, sample.3.wrapping_add(1));
                    });
                    app.wake();
                },
            )
        };
        let ticket = match ticket {
            Ok(ticket) => ticket,
            Err(error) => {
                self.speech_finished(generation, Some(error));
                return;
            }
        };
        self.speech = Some(ReplySpeech::Playing {
            route,
            cancel: Box::new(ticket.canceller()),
            progress,
            mode,
            position: None,
        });
        if mode != CaptionMode::Off {
            stage::captions::start(self, &message_id);
        }
        self.task(
            move |_| async move {
                match ticket.wait().await {
                    Ok(receipt) if receipt.aborted => Some(VoiceError::Cancelled),
                    result => result.err(),
                }
            },
            move |s, error| s.speech_finished(generation, error),
        );
    }

    fn speech_finished(&mut self, generation: u64, error: Option<VoiceError>) {
        if generation != self.speech_generation {
            return;
        }
        if error.is_none() {
            // A short last clip can close the sender before the next poll.
            self.poll_speech(true);
        }
        if matches!(self.speech.take(), Some(ReplySpeech::Playing { .. })) {
            self.stage.captions.stop();
            stage::spoken_level(self, MouthPose::default());
        }
        if error.is_some_and(|e| !matches!(e, VoiceError::Cancelled))
            && self
                .spoken_message
                .as_deref()
                .is_some_and(|id| self.owns_reply(id))
        {
            self.notice = Some("Voice output is unavailable. Check Voice settings.".into());
        }
    }

    fn poll_speech(&mut self, completed: bool) -> bool {
        let Some(ReplySpeech::Playing {
            route,
            progress,
            position,
            mode,
            ..
        }) = self.speech.as_mut()
        else {
            return false;
        };
        if route.output_changed() {
            self.retire_speech();
            return true;
        }
        if !completed && !progress.has_changed().unwrap_or(false) {
            return false;
        }
        let (index, chunk, pose, sequence) = {
            let latest = progress.borrow_and_update();
            if !latest.has_changed() {
                return false;
            }
            *latest
        };
        let advanced =
            *mode != CaptionMode::Off && position.is_none_or(|last| last < (index, chunk));
        if advanced {
            *position = Some((index, chunk));
        }
        let Some(message) = self
            .spoken_message
            .as_deref()
            .filter(|id| self.owns_reply(id))
        else {
            self.retire_speech();
            return true;
        };
        if advanced {
            let message = message.to_owned();
            stage::captions::progress(self, &message, index, chunk);
        }
        self.stage.spoken_sample(&self.card_id, sequence, pose);
        true
    }

    fn apply_events(&mut self, events: Vec<AppEvent>) {
        if !self.interactive() {
            return;
        }
        let mut requested = Reload::default();
        let mut profile_editor = false;
        let mut model_editor = false;
        let mut vision_editor = false;
        let mut factorio_editor = false;
        let mut chat_settings = false;
        let mut inference_editor = false;
        let mut render_editor = false;
        let mut setup_profile = false;
        let mut setup_changed = false;
        let mut setup_tools = false;
        let mut audio = false;
        let mut selection = false;
        let mut transcript = false;
        let mut actor = false;
        let mut captions = false;
        let mut speech = false;
        let mut strip = false;
        let mut stickers = false;
        let mut integrations = false;
        let mut providers = false;
        let mut cards_changed = false;
        let mut card_flags_changed = false;
        let mut story_cards = false;
        let mut memory_changed = false;
        let mut meter = None;
        let resync = events
            .iter()
            .any(|event| matches!(event, AppEvent::CoreResyncRequired));
        for event in events {
            // Apply all durable invalidations, but never replay side effects
            // from a batch whose admission/effect ordering was lost.
            if resync
                && matches!(
                    event,
                    AppEvent::Turn { .. }
                        | AppEvent::TurnFinished { .. }
                        | AppEvent::Cue { .. }
                        | AppEvent::Voice(_)
                )
            {
                continue;
            }
            match event {
                AppEvent::CoreResyncRequired => {
                    library::search::retire_unanswered(self);
                    requested = Reload::ALL;
                    transcript = true;
                    actor = true;
                    audio = true;
                    integrations = true;
                    providers = true;
                    cards_changed = true;
                    memory_changed = true;
                    stickers = true;
                    stage::interrupt(self);
                    chat::invalidate_caption(self);
                    meter = Some(MouthPose::default());
                }
                AppEvent::Core(CoreEvent::SettingsChanged { key }) => {
                    if matches!(
                        key.as_str(),
                        CardsSettings::KEY | StageModelSettings::KEY | AudioDeviceSettings::KEY
                    ) {
                        chat::invalidate_filler(self);
                    }
                    setup_changed |= key == OnboardingSettings::KEY;
                    requested.profile |= setup_changed || key == CardsSettings::KEY;
                    requested.general |= key == GeneralSettings::KEY;
                    requested.theme |= key == ThemeSettings::KEY;
                    profile_editor |=
                        matches!(key.as_str(), UserProfileSettings::KEY | SpeechSettings::KEY);
                    model_editor |= key == StageModelSettings::KEY;
                    vision_editor |= key == VisionSettings::KEY;
                    factorio_editor |= key == FactorioSettings::KEY;
                    chat_settings |= key == ChatSettings::KEY;
                    inference_editor |= matches!(
                        key.as_str(),
                        LocalLlmSettings::KEY
                            | ConsciousnessSettings::KEY
                            | ChatProviderSettings::KEY
                    );
                    render_editor |= matches!(
                        key.as_str(),
                        PositioningSettings::KEY
                            | StageWindowSettings::KEY
                            | Live2dSettings::KEY
                            | MmdSettings::KEY
                            | SpineSettings::KEY
                    );
                    setup_profile |= key == UserProfileSettings::KEY;
                    setup_tools |= key == "settings/mcp";
                    selection |= matches!(
                        key.as_str(),
                        ChatProviderSettings::KEY | ModelFavoritesSettings::KEY
                    );
                    audio |= matches!(
                        key.as_str(),
                        HearingSettings::KEY | AudioDeviceSettings::KEY
                    );
                    speech |= key == SpeechSettings::KEY;
                    transcript |= matches!(key.as_str(), SpeechSettings::KEY | ChatSettings::KEY);
                    integrations |=
                        matches!(key.as_str(), "settings/mcp" | "settings/discord" | "acp");
                    captions |= key == CaptionsSettings::KEY;
                    strip |= key == ControlStripSettings::KEY;
                    story_cards |=
                        matches!(key.as_str(), CardsSettings::KEY | DatingSimSettings::KEY);
                    actor |= render_editor
                        || matches!(key.as_str(), CardsSettings::KEY | StageModelSettings::KEY);
                }
                AppEvent::Core(CoreEvent::MessageAppended { session_id, .. }) => {
                    requested.profile |= self.library.messages.submitted();
                    transcript |= session_id == self.session_id;
                }
                AppEvent::DraftChanged { session_id } => {
                    transcript |= session_id == self.session_id
                }
                AppEvent::Turn {
                    session_id,
                    message_id,
                    revision,
                } => {
                    if session_id == self.session_id {
                        transcript = true;
                        // Only a fresh admission starts live effects. Later
                        // invalidations repair text, never re-arm a stopped turn.
                        if revision == 0 {
                            if self
                                .chat
                                .caption_turn()
                                .is_some_and(|old| old.message_id != message_id)
                                && self.owns_reply(&message_id)
                            {
                                chat::invalidate_caption(self);
                            }
                            self.begin_reply(message_id);
                        }
                    }
                }
                AppEvent::Core(CoreEvent::SessionCreated { .. }) | AppEvent::SessionsChanged => {
                    if matches!(event, AppEvent::SessionsChanged) {
                        library::search::retire_unanswered(self);
                        // Retire held presses on session actions (fork, etc.) when
                        // conversations are imported or replaced.
                        if self.screen == Screen::Sessions {
                            self.library.retire_held_presses();
                        }
                    }
                    requested.profile = true;
                    transcript = true;
                    memory_changed = true;
                }
                AppEvent::Core(CoreEvent::ProvidersChanged) => providers = true,
                AppEvent::CardsChanged => {
                    requested.profile = true;
                    actor = true;
                    cards_changed = true;
                }
                AppEvent::CardFlagsChanged => card_flags_changed = true,
                AppEvent::ScenesChanged => actor = true,
                AppEvent::StickersChanged => stickers = true,
                AppEvent::Cue {
                    session_id,
                    message_id,
                    ordinal,
                    cue,
                } => {
                    if session_id == self.session_id
                        && stage::targets_actor(&self.card_id, &cue)
                        && self.owns_reply(&message_id)
                        && let Some(delivery) = &mut self.cue_delivery
                        && delivery.message_id == message_id
                        && ordinal > delivery.last_ordinal
                    {
                        delivery.last_ordinal = ordinal;
                        self.chat.note_cue(message_id, &cue);
                        stage::cue(self, cue);
                    }
                }
                AppEvent::TurnFinished {
                    session_id,
                    message_id,
                    outcome,
                } => {
                    // Only settled text is searchable, never streaming deltas.
                    requested.profile |= self.library.messages.submitted();
                    if session_id != self.session_id {
                        continue;
                    }
                    transcript = true;
                    if outcome != TurnOutcome::Complete
                        && self.runtime_handle().is_some_and(|h| {
                            h.is_current_turn(&session_id, &message_id, &self.chat_card_id)
                        })
                    {
                        // Fence a partial read even when its caption was already
                        // hidden by lag or a preceding admission invalidation.
                        chat::invalidate_caption(self);
                    }
                    if self.cue_message() == Some(message_id.as_str()) {
                        if outcome == TurnOutcome::Complete {
                            self.cue_delivery = None;
                            self.prepare_speech(message_id);
                            requested.profile = true;
                        } else {
                            self.chat.clear_cue();
                            self.retire_speech();
                        }
                    }
                }
                AppEvent::Voice(VoiceEvent::Level(pose)) => meter = Some(pose),
                AppEvent::Voice(VoiceEvent::Stopped | VoiceEvent::Error(_)) => {
                    meter = Some(MouthPose::default());
                }
                AppEvent::MemoryChanged => {
                    memory_changed = true;
                    if self.screen == Screen::Story {
                        story::refresh(self);
                    }
                }
                AppEvent::StoryChanged { character_id } => {
                    if self.screen == Screen::Story {
                        story::changed(self, &character_id)
                    }
                }
            }
        }
        // Ordinary PCM carries no reply identity. It cannot move or reset a
        // captioned ticket, including a late Stopped from an earlier clip.
        if let Some(value) = meter
            && !matches!(self.speech, Some(ReplySpeech::Playing { .. }))
        {
            stage::spoken_level(self, value);
        }
        // A session can be retagged without changing its ID. Invalidate the
        // editable memory owner before waiting for the shell snapshot.
        if memory_changed && self.screen == Screen::Memory {
            memory::refresh(self);
        }
        if cards_changed || providers || speech {
            chat::invalidate_filler(self);
        }
        if chat_settings || resync {
            chat::invalidate_settings(self);
        }
        if resync
            || (chat_settings && self.settings.editing(settings::StagePage::ChatPreferences))
            || ((inference_editor || providers)
                && self.settings.editing(settings::StagePage::LocalInference))
            || ((render_editor || model_editor)
                && self.settings.editing(settings::StagePage::RenderOptions))
        {
            settings::refresh_editor(self);
        }
        requested.stage = actor && requested.profile;
        if setup_changed || resync {
            self.reload_setup(requested);
        } else if requested.pending() {
            self.reload(requested);
        }
        if !requested.profile
            && ((profile_editor && self.settings.editing_profile())
                || (model_editor
                    && (self.settings.editing(settings::StagePage::Display)
                        || self.settings.editing(settings::StagePage::Discover)))
                || ((vision_editor || providers)
                    && self.settings.editing(settings::StagePage::Vision))
                || (factorio_editor
                    && self.settings.editing(settings::StagePage::Factorio)))
        {
            settings::apply_snapshot(self);
        }
        if providers || inference_editor {
            chat::provider_hint::invalidate(self);
        }
        if providers && self.screen == Screen::Onboarding {
            onboarding::provider_changed(self);
        }
        if (setup_profile || resync) && self.screen == Screen::Onboarding {
            onboarding::refresh_profile(self);
        }
        if (setup_tools || resync) && self.screen == Screen::Onboarding {
            onboarding::tools_changed(self);
        }
        if cards_changed || card_flags_changed {
            chat::character_flags::refresh(self);
            library::refresh_card_flags(self);
        }
        if (story_cards || cards_changed) && self.screen == Screen::Story {
            story::cards_changed(self);
        }
        if integrations && self.screen == Screen::Integrations {
            integrations::refresh(self);
        }
        if providers && matches!(self.screen, Screen::Settings | Screen::Providers) {
            providers::refresh(self);
        } else if selection && self.screen == Screen::Providers {
            providers::refresh_selection(self);
        }
        if self.screen == Screen::Voice && !self.window_hidden() {
            if audio {
                // Lag also takes this path: refresh checks live route revocation.
                voice::refresh(self);
            } else {
                if providers {
                    voice::providers_changed(self);
                }
                if speech {
                    voice::speech_changed(self);
                }
            }
        }
        if stickers {
            stage::stickers::invalidate(self);
        }
        if actor && !requested.profile {
            stage::refresh(self);
        } else if !actor {
            if captions {
                stage::caption_settings::refresh(self);
            }
            if strip {
                stage::refresh_strip(self);
            }
        }
        if transcript {
            chat::refresh(self);
        }
    }

    /// Re-read the current profile and preferences without replacing local drafts.
    pub fn refresh(&mut self) {
        if !self.interactive() {
            return;
        }
        settings::refresh_editor(self);
        chat::provider_hint::invalidate(self);
        chat::character_flags::refresh(self);
        library::refresh_card_flags(self);
        chat::refresh(self);
        self.reload_setup(Reload::ALL);
    }

    // A replacement may queue behind an older snapshot or a save. Retire consent
    // now and wait for the authoritative profile, not a superseded receipt. An
    // ordinary conversation invalidation also reads the profile but isn't a reset.
    fn reload_setup(&mut self, requested: Reload) {
        onboarding::interrupt_screen(self);
        self.screen_profile = ScreenProfile::Refreshing;
        self.reload(requested);
    }

    pub(crate) fn screen_profile_pending(&self) -> bool {
        self.screen_profile != ScreenProfile::Current
    }

    pub(crate) fn screen_profile_failed(&self) -> bool {
        self.screen_profile == ScreenProfile::Failed
    }

    pub(crate) fn suggestion_profile_ready(&self) -> bool {
        // Ordinary card/session invalidations also rebind the speaker, but
        // unlike a setup reset they don't mark the screen as refreshing.
        !self.refresh_busy && !self.refresh_again.profile && !self.screen_profile_pending()
    }

    pub(crate) fn retry_general(&mut self) {
        self.reload(Reload {
            general: true,
            ..Reload::default()
        });
    }

    /// A pre-save read can be delivered after the writer's receipt but before
    /// its invalidation. Retire it now, not when the notification happens to arrive.
    pub(crate) fn begin_preference_save(&mut self) {
        if self.refresh_busy {
            self.refresh_again.theme = true;
            self.refresh_again.general = true;
        }
    }

    pub(crate) fn refresh_session_picker(&mut self) {
        self.reload(Reload {
            profile: true,
            ..Reload::default()
        });
    }

    fn reload(&mut self, requested: Reload) {
        if !self.interactive() {
            return;
        }
        if requested.profile {
            chat::session_row::profile_pending(self);
            self.library.messages.profile_pending();
        }
        self.refresh_again.include(requested);
        self.dispatch_reload();
    }

    fn take_reload(&mut self) -> Option<Reload> {
        // A starter commit can change the gate, library and preferences together.
        // Defer the read until every accepted preference write has a receipt.
        if self.refresh_busy || onboarding::committing(self) || settings::saving_preferences(self) {
            return None;
        }
        self.refresh_busy = true;
        Some(std::mem::take(&mut self.refresh_again))
    }

    fn dispatch_reload(&mut self) {
        let Some(requested) = self.take_reload() else {
            return;
        };
        self.task(
            move |h| async move { Snapshot::load(&h, requested, false).await },
            move |s, result| s.finish_reload(requested, result),
        );
    }

    fn finish_reload(&mut self, requested: Reload, result: Result<Snapshot, OpenError>) {
        if !self.interactive() {
            return;
        }
        self.refresh_busy = false;
        let pending = self.refresh_again;
        if (requested.profile && pending.profile)
            || (requested.theme && pending.theme)
            || (requested.general && pending.general)
            || onboarding::committing(self)
            || settings::saving_preferences(self)
        {
            self.reload(requested);
            return;
        }
        match result {
            Ok(snapshot) => self.apply(snapshot, requested.stage),
            Err(_) => self.profile_failed(requested.stage),
        }
        if self.refresh_again.pending() {
            self.dispatch_reload();
        }
    }

    /// A successful save must not expose chat until its selected identity is loaded.
    pub(crate) fn finish_setup(&mut self) {
        onboarding::finish_refresh(self);
        self.refresh_setup();
    }

    fn refresh_setup(&mut self) {
        self.first_run = FirstRun::Refreshing;
        self.refresh();
    }

    /// Preserve a rejected wizard write while the other accepted writes drain.
    pub(crate) fn recover_setup_write(&mut self) {
        self.first_run = FirstRun::RecoverWrite;
    }

    pub(crate) fn can_leave_setup(&self) -> bool {
        self.interactive()
            && self.screen == Screen::Onboarding
            && self.first_run == FirstRun::Inactive
            && !self.stack.is_empty()
    }

    fn setup_blocks_navigation(&mut self) -> bool {
        if self.first_run == FirstRun::Inactive
            || (self.screen != Screen::Onboarding && !self.stack.contains(&Screen::Onboarding))
        {
            return false;
        }
        self.notice =
            Some("Go back and finish setup or choose Setup Later before opening chat.".into());
        true
    }

    fn profile_failed(&mut self, refresh_stage: bool) {
        onboarding::interrupt_screen(self);
        chat::invalidate_filler(self);
        self.screen_profile = ScreenProfile::Failed;
        self.library.messages.profile_failed();
        if self.first_run == FirstRun::Refreshing {
            self.first_run = FirstRun::RetryRead;
        } else {
            self.cancel_pending_speech();
            self.notice = Some(PROFILE_NOTICE.into());
            if refresh_stage {
                stage::refresh(self);
            }
        }
    }

    fn apply(&mut self, snapshot: Snapshot, refresh_stage: bool) {
        let initial = matches!(&snapshot.profile, Ok(Some(p)) if p.startup.is_some());
        let mut repaint = false;
        let mut warn = false;
        if let Some(general) = snapshot.general {
            match general {
                Ok(value) => {
                    repaint = self.reduce_motion != value.disable_transitions;
                    self.reduce_motion = value.disable_transitions;
                    settings::apply_general(self, Some(value));
                }
                Err(_) => {
                    warn = self.screen != Screen::Settings;
                    settings::apply_general(self, None);
                }
            }
        }
        if let Some(theme) = snapshot.theme {
            let loaded = matches!(theme, Ok(ThemeRead::Valid(_)));
            warn |= !loaded && self.screen != Screen::Appearance;
            if let Ok(ThemeRead::Valid(value) | ThemeRead::Recovered(value)) = theme
                && (loaded || initial)
            {
                repaint |= self.theme_settings != value;
                self.theme_settings = value;
            }
            settings::apply_theme(self, loaded);
            repaint |= self.screen == Screen::Appearance;
        }
        if repaint {
            self.repaint_theme();
        }
        match snapshot.profile {
            Ok(Some(profile)) => self.apply_profile(profile, refresh_stage),
            Ok(None) => {}
            Err(_) => {
                self.profile_failed(refresh_stage);
                return;
            }
        }
        if warn && self.notice.is_none() {
            self.notice = Some(PREFERENCE_NOTICE.into());
        } else if self.notice.as_deref() == Some(PREFERENCE_NOTICE)
            && !settings::preferences_unavailable(self)
        {
            self.notice = None;
        }
        self.admit_completed_speech();
    }

    fn apply_profile(&mut self, snapshot: ProfileSnapshot, refresh_stage: bool) {
        self.screen_profile = ScreenProfile::Current;
        if self.notice.as_deref() == Some(PROFILE_NOTICE) {
            self.notice = None;
        }
        let initial = snapshot.startup.is_some();
        let previous_card = std::mem::replace(&mut self.card_id, snapshot.card);
        library::apply_snapshot(self, &snapshot.cards, &snapshot.sessions);
        self.cards = snapshot.cards;
        self.sessions = snapshot.sessions;
        self.card_name = self.name(&self.card_id);
        if self.screen == Screen::Onboarding && !self.setup_completed && snapshot.setup.completed {
            onboarding::interrupt(self);
        }
        self.setup_completed = snapshot.setup.completed;
        let first_run = !snapshot.setup.completed && !snapshot.setup.skipped;
        if let Some((window, open_chat)) = snapshot.startup {
            self.window = window;
            self.screen = if first_run {
                self.first_run = FirstRun::Required;
                Screen::Onboarding
            } else if open_chat && !self.mobile {
                Screen::Chat
            } else {
                Screen::Stage
            };
            // Settings → Setup also resumes the saved form after dismissal.
            onboarding::restore(self, snapshot.setup.draft);
        } else if !first_run && self.first_run != FirstRun::Inactive {
            let dismissed = snapshot.setup.skipped
                && !snapshot.setup.completed
                && matches!(self.first_run, FirstRun::Refreshing | FirstRun::RetryRead);
            self.first_run = FirstRun::Inactive;
            // A completion after leaving setup must not pull the user out of
            // another screen, nor let Back reopen the finished wizard.
            if self.screen == Screen::Onboarding {
                self.stack.clear();
                self.show(Screen::Stage);
                if dismissed {
                    self.notice =
                        Some("Setup saved for later. Reopen it in Settings → Setup.".into());
                }
            } else {
                self.stack.retain(|screen| *screen != Screen::Onboarding);
            }
        } else if self.first_run == FirstRun::Refreshing {
            self.first_run = FirstRun::RetryRead;
        }
        if initial
            || (!self.session_id.is_empty()
                && !self.sessions.iter().any(|r| r.id == self.session_id))
        {
            let selected = snapshot.session.map(|r| r.id).unwrap_or_default();
            if !initial && self.activating_session() {
                self.activation_failed(ActivationFailure::Unavailable);
            }
            self.choose_session(selected);
            if let Some(text) = snapshot.parked_draft {
                self.chat.restore_parked_draft(text);
            }
        } else {
            self.bind_speaker(previous_card != self.card_id);
        }
        chat::session_row::profile_received(self, snapshot.sessions_revision);
        library::search::profile_received(self);
        if refresh_stage || (!initial && self.card_id != previous_card) {
            stage::refresh(self);
        }
        settings::apply_snapshot(self);
        if self.screen == Screen::Memory {
            memory::refresh(self);
        }
    }

    fn name(&self, id: &str) -> String {
        self.cards
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    }

    // Data and the paged library still need the full snapshot, including
    // imports that cannot be opened. The empty ID belongs to a new composer.
    pub(crate) fn chat_sessions(&self) -> impl Iterator<Item = &StoredSession> {
        self.sessions.iter().filter(|row| !row.id.trim().is_empty())
    }

    fn bind_speaker(&mut self, scope_changed: bool) {
        // Match runtime admission: only unscoped conversations inherit the stage.
        let card = self
            .chat_sessions()
            .find(|row| row.id == self.session_id)
            .and_then(|row| row.metadata.get("characterId"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(&self.card_id);
        let changed = self.chat_card_id != card;
        if changed {
            self.chat_card_id = card.to_owned();
            chat::session_row::retire(self);
            self.chat.clear_suggestions();
        }
        self.chat_name = self.name(&self.chat_card_id);
        chat::character_flags::bind(self);
        if scope_changed || changed {
            stage::interrupt(self);
            stage::stickers::scope_changed(self);
            stage::captions::refresh(self);
        }
    }

    fn choose_session(&mut self, id: String) {
        let changed = self.session_id != id;
        if changed {
            self.activation = self.activation.wrapping_add(1);
            self.selecting_chat = false;
            self.session_activation.queued = None;
            if matches!(
                self.session_activation.failure,
                Some(ActivationFailure::NotSaved)
            ) {
                self.session_activation.failure = None;
            }
        }
        chat::switch_session(self, id);
        self.bind_speaker(changed);
    }

    pub(crate) fn open_created_session(&mut self, row: StoredSession) {
        let id = row.id.clone();
        if let Some(existing) = self.sessions.iter_mut().find(|r| r.id == id) {
            *existing = row;
        } else {
            self.sessions.insert(0, row);
        }
        // Retire a read that predates the new row before it can remove our selection.
        self.reload(Reload {
            profile: true,
            ..Reload::default()
        });
        self.open_session(id);
    }

    pub fn open_session(&mut self, id: String) {
        if !self.interactive() || self.setup_blocks_navigation() {
            return;
        }
        if !id.is_empty() && id.trim().is_empty() {
            self.activation_failed(ActivationFailure::Unavailable);
            return;
        }
        self.choose_session(id);
        self.navigate(Screen::Chat);
        self.remember_session();
    }

    pub(crate) fn activating_session(&self) -> bool {
        self.session_activation.writing || self.session_activation.queued.is_some()
    }

    pub(crate) fn begin_library_activation(&mut self) {
        chat::invalidate_filler(self);
        self.activation = self.activation.wrapping_add(1);
        self.selecting_chat = false;
        self.session_activation.failure = None;
    }

    fn activation_failed(&mut self, failure: ActivationFailure) {
        self.session_activation.receipt = self.session_activation.receipt.wrapping_add(1);
        self.session_activation.failure = Some(failure);
    }

    /// A first message can create a session without opening a new page.
    pub(crate) fn remember_session(&mut self) {
        self.session_activation.failure = None;
        if self.session_id.is_empty() {
            // None means automatic recovery in the runtime, not a blank composer.
            return;
        }
        self.session_activation.queued = Some(self.session_id.clone());
        self.dispatch_activation();
    }

    /// Only one active-session writer may run, even across detached windows.
    /// A later choice replaces a queued one, never an already admitted write.
    pub(crate) fn dispatch_activation(&mut self) {
        if self.session_activation.writing || library::activating_session(self) {
            return;
        }
        let Some(id) = self.session_activation.queued.take() else {
            return;
        };
        self.session_activation.writing = true;
        self.task(
            move |h| async move {
                let result = h.activate_session(Some(&id)).await;
                (id, result)
            },
            |s, (id, result)| {
                s.session_activation.writing = false;
                if s.session_activation.queued.is_some() {
                    s.dispatch_activation();
                } else if s.session_id == id
                    && let Err(error) = result
                {
                    use anima_runtime::sessions::SessionError;
                    if matches!(error, SessionError::NotFound | SessionError::InvalidId) {
                        s.activation_failed(ActivationFailure::Unavailable);
                        s.reload(Reload {
                            profile: true,
                            ..Reload::default()
                        });
                    } else {
                        s.activation_failed(ActivationFailure::NotSaved);
                    }
                }
            },
        );
    }

    pub(crate) fn start_chat(&mut self, card_id: String) {
        if !self.interactive() || self.setup_blocks_navigation() {
            return;
        }
        if !self.cards.iter().any(|row| row.id == card_id) {
            self.navigate(Screen::Cards);
            return;
        }
        let existing = self
            .chat_sessions()
            .find(|row| row.metadata.get("characterId").and_then(|v| v.as_str()) == Some(&card_id))
            .map(|row| row.id.clone());
        if let Some(id) = existing {
            self.open_session(id);
            return;
        }
        chat::invalidate_filler(self);
        chat::session_row::retire(self);
        self.activation = self.activation.wrapping_add(1);
        let generation = self.activation;
        self.selecting_chat = true;
        let title = self.name(&card_id);
        self.task(
            move |h| async move {
                h.create_session_with_metadata(&title, serde_json::json!({"characterId":card_id}))
                    .await
            },
            move |s, result| {
                if !s.interactive() || s.activation != generation {
                    return;
                }
                s.selecting_chat = false;
                match result {
                    Ok(row) => s.open_created_session(row),
                    Err(_) => s.notice = Some("Could not create this conversation.".into()),
                }
            },
        );
    }

    fn leave(&mut self) {
        if self.selecting_chat {
            self.activation = self.activation.wrapping_add(1);
            self.selecting_chat = false;
        }
        match self.screen {
            Screen::Stage | Screen::Chat => stage::leave(self),
            Screen::Settings | Screen::About => settings::leave(self),
            Screen::Onboarding => onboarding::interrupt(self),
            Screen::Cards | Screen::Sessions => library::leave(self),
            Screen::Voice => voice::leave(self),
            Screen::Story => story::stop(self),
            Screen::Memory => memory::leave(self),
            Screen::Integrations => integrations::leave(self),
            Screen::Data => self.data.cancel(),
            _ => {}
        }
        self.more = false;
    }

    fn show(&mut self, target: Screen) {
        chat::invalidate_filler(self);
        // The primary route can change while the same detached picker stays open.
        if !chat::session_row::detached_editor(self) {
            chat::session_row::retire(self);
        }
        if self.screen != target {
            self.leave();
        }
        self.activation = self.activation.wrapping_add(1);
        self.selecting_chat = false;
        self.return_focus = None;
        if target != Screen::Chat && std::mem::take(&mut self.primary_closed) {
            // A detached chat cannot display a settings or library route.
            self.cancel_pending_speech();
            self.app.open();
        }
        let reopening_setup = self.screen != Screen::Onboarding && target == Screen::Onboarding;
        let preview_changed = (self.screen == Screen::Appearance) != (target == Screen::Appearance);
        self.screen = target;
        if preview_changed {
            self.repaint_theme();
        }
        self.more = false;
        self.notice = None;
        stage::pause(
            self,
            self.hidden
                || adaptive::obscured(self)
                || !matches!(target, Screen::Stage | Screen::Chat),
        );
        match target {
            Screen::Stage | Screen::Chat => {
                // The conversation, not its panel, owns the authoritative turn.
                chat::refresh(self);
                if target == Screen::Chat && self.free_chat() {
                    self.open_detached();
                }
            }
            Screen::Settings | Screen::Appearance | Screen::About => {
                self.draining_preferences.presented(target);
                settings::activate(self, target);
                if target == Screen::Settings {
                    providers::refresh(self);
                }
            }
            Screen::Onboarding if reopening_setup => onboarding::refresh_profile(self),
            Screen::Providers => providers::refresh(self),
            Screen::Cards | Screen::Sessions => library::refresh(self),
            Screen::Memory => memory::refresh(self),
            Screen::Data => data::refresh(self),
            Screen::Voice => voice::refresh(self),
            Screen::Integrations => integrations::refresh(self),
            Screen::Story => story::refresh(self),
            _ => {}
        }
    }

    /// Navigate to a feature without constructing another runtime or view model.
    pub fn navigate(&mut self, target: Screen) {
        if self.phase != Phase::Ready {
            return;
        }
        if target == Screen::Stage || target == Screen::Chat {
            if self.setup_blocks_navigation() {
                return;
            }
            if target == Screen::Chat && self.screen == Screen::Sessions {
                self.stack.push(Screen::Sessions);
            } else if target != Screen::Chat || self.screen != Screen::Chat {
                self.stack.clear();
            }
        } else if self.screen != target {
            self.stack.push(self.screen);
        }
        if target == Screen::Stage {
            self.cancel_window_change();
            self.close_detached();
        }
        if self.screen == Screen::Integrations && target != Screen::Integrations {
            settings::discard_tool_return(self);
        }
        self.show(target);
        if matches!(target, Screen::Chat | Screen::Stage) && !self.mobile {
            let open = target == Screen::Chat;
            self.task(
                move |h| async move {
                    h.update_control_strip(None, move |s| s.chat_open = open)
                        .await
                },
                |s, result| {
                    if result.is_err() {
                        s.notice = Some("Could not remember whether chat was open.".into());
                    }
                },
            );
            self.resize_primary();
        }
    }

    pub(crate) fn back(&mut self) {
        if self.screen == Screen::Settings && settings::back(self) {
            return;
        }
        if self.screen == Screen::Voice && voice::back(self) {
            return;
        }
        if self.screen == Screen::Providers && providers::back(self) {
            return;
        }
        if matches!(self.screen, Screen::Stage | Screen::Chat) && stage::back(self) {
            return;
        }
        if self.mobile && adaptive::back(self) {
            return;
        }
        if let Some(target) = self.stack.pop() {
            let from_providers = self.screen == Screen::Providers;
            self.show(target);
            if from_providers {
                // A provider selection may remove the nudge that opened this page.
                // Never summon the phone keyboard or steal detached-window focus.
                self.return_focus = match target {
                    Screen::Chat | Screen::Stage if self.mobile => Some("mobile-menu"),
                    Screen::Chat if !self.free_chat() => Some("chat-providers"),
                    _ => None,
                };
            }
        } else if self.screen != Screen::Stage && self.screen != Screen::Onboarding {
            self.navigate(Screen::Stage);
        }
    }

    fn free_chat(&self) -> bool {
        !self.mobile
            && self.window.mode != ChatWindowMode::Fullscreen
            && self.window.placement == ChatWindowPlacement::Free
    }

    fn resize_primary(&self) {
        if let Some(primary) = &self.primary {
            let size = if self.screen != Screen::Chat || self.free_chat() {
                (450., 600.)
            } else {
                match self.window.mode {
                    ChatWindowMode::Floating => (970., 640.),
                    ChatWindowMode::Legacy => (1000., 700.),
                    ChatWindowMode::Fullscreen => return,
                }
            };
            primary.resize(size);
        }
    }

    fn new_chat_window(&self, target: &ChatWindowSettings) -> WindowHandle {
        let legacy = target.mode == ChatWindowMode::Legacy;
        let size = if legacy {
            (1000., 700.)
        } else {
            (
                (target.floating.width as f32).clamp(440., 1920.),
                (target.floating.height as f32).clamp(360., 1200.),
            )
        };
        let app = self.app.clone();
        let spec = SharedWindowSpec::new("conversation", "Conversation", size, chat_window)
            .min_size(if legacy { (760., 480.) } else { (440., 360.) })
            .poll(|s, _, tx| {
                chat::poll(s)
                    | chat::session_row::focus_detached(s, tx)
                    | (s.primary_closed && s.interactive() && s.poll_color(tx))
            })
            .on_key(|s, event, tx| {
                if s.screen == Screen::Chat {
                    key(s, event, tx)
                } else {
                    s.interactive()
                        && matches!(event.key, Key::Escape | Key::BrowserBack)
                        && chat::session_row::back(s, tx)
                }
            })
            .on_ready(move |_| app.wake())
            .on_close_request(|s, _| {
                // Keep the last host alive until an admitted title has a
                // receipt. Its on_close hook would be too late to recover it.
                if s.primary_closed
                    && s.detached.is_some()
                    && (chat::session_row::submitted(s)
                        || matches!(s.phase, Phase::Draining | Phase::Closing))
                {
                    s.quit();
                    rune::CloseResponse::Defer
                } else {
                    rune::CloseResponse::Close
                }
            })
            .on_close(|s, _| {
                // Rune calls this before the handle is marked closed. Wait for
                // programmatic close acknowledgement before reusing the key.
                if s.retiring.take().is_some() {
                    s.app.wake();
                } else if let Some(window) = s.detached.take() {
                    if window.failure().is_some() {
                        s.detached_failed();
                    } else if std::mem::take(&mut s.primary_closed) {
                        s.quit();
                    } else if s.screen == Screen::Chat {
                        s.navigate(Screen::Stage);
                    } else {
                        chat::session_row::retire(s);
                    }
                } else if let Some(change) = &mut s.changing
                    && let Some(window) = change.opening.take()
                {
                    if window.failure().is_some() {
                        s.notice = Some(
                            "Could not open a separate chat. Your draft is still here.".into(),
                        );
                    }
                    s.cancel_window_change();
                }
            });
        self.app.open_shared_window(spec)
    }

    fn open_detached(&mut self) -> bool {
        if self.detached.is_some()
            || self.retiring.is_some()
            || self.changing.is_some()
            || self.primary.is_none()
        {
            return false;
        }
        chat::invalidate_filler(self);
        self.detached = Some(self.new_chat_window(&self.window));
        true
    }

    fn retire_window(&mut self, window: WindowHandle) {
        if !window.is_closed() {
            window.close();
            self.retiring = Some(window);
        }
    }

    fn detached_failed(&mut self) {
        chat::session_row::retire(self);
        self.window.placement = ChatWindowPlacement::Attached;
        if std::mem::take(&mut self.primary_closed) {
            self.cancel_pending_speech();
            self.app.open();
        }
        self.resize_primary();
        self.notice = Some("Could not open a separate chat. Your draft is still here.".into());
    }

    fn close_detached(&mut self) {
        if let Some(window) = self.detached.take() {
            if std::mem::take(&mut self.primary_closed) {
                self.cancel_pending_speech();
                self.app.show();
            }
            self.retire_window(window);
        }
    }

    fn cancel_window_change(&mut self) {
        let Some(mut change) = self.changing.take() else {
            return;
        };
        if let Some(window) = change.opening.take() {
            self.retire_window(window);
        }
        if change.saving {
            // Reserve this attempt until its write (and any rollback) settles.
            change.cancelled = true;
            self.changing = Some(change);
        }
    }

    pub(crate) fn change_window(&mut self, mut target: ChatWindowSettings) {
        if !self.interactive() || self.changing.is_some() || self.mobile {
            return;
        }
        if target.mode == ChatWindowMode::Fullscreen && !target.fullscreen_enabled {
            target.mode = ChatWindowMode::Floating;
        }
        chat::invalidate_filler(self);
        chat::session_row::retire(self);
        self.changing = Some(WindowChange {
            target,
            deadline: Instant::now() + Duration::from_secs(10),
            opening: None,
            saving: false,
            cancelled: false,
        });
        let app = self.app.clone();
        self.executor.spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            app.wake();
        });
        self.advance_window();
    }

    fn advance_window(&mut self) -> bool {
        // Pre-host rejection (e.g. a duplicate key) has no on_close callback.
        if let Some(window) = &self.retiring {
            if !window.is_closed() {
                return false;
            }
            self.retiring = None;
        }
        if self.screen == Screen::Chat && self.free_chat() && self.open_detached() {
            return true;
        }
        if self.detached.as_ref().is_some_and(WindowHandle::is_closed) {
            self.detached = None;
            self.detached_failed();
            return true;
        }
        let Some(mut change) = self.changing.take() else {
            return false;
        };
        if change.saving {
            self.changing = Some(change);
            return false;
        }
        if Instant::now() >= change.deadline
            || change
                .opening
                .as_ref()
                .is_some_and(|w| w.is_closed() || w.failure().is_some())
        {
            if let Some(window) = change.opening {
                self.retire_window(window);
            }
            self.notice = Some("Could not change chat layout. Your draft is still here.".into());
            return true;
        }
        if chat::pending_files(self) {
            self.changing = Some(change);
            return false;
        }
        if change.target.mode != ChatWindowMode::Fullscreen
            && change.target.placement == ChatWindowPlacement::Free
            && self.detached.is_none()
            && self.primary.is_some()
        {
            let window = change
                .opening
                .get_or_insert_with(|| self.new_chat_window(&change.target));
            if !window.is_ready() {
                self.changing = Some(change);
                return false;
            }
        }
        self.save_window(change);
        true
    }

    fn save_window(&mut self, mut change: WindowChange) {
        change.saving = true;
        let prefs = change.target.clone();
        self.changing = Some(change);
        self.task(
            move |h| async move { h.update::<ChatWindowSettings>(move |w| *w = prefs).await },
            |s, result| {
                let Some(mut change) = s.changing.take() else {
                    return;
                };
                let Ok(saved) = result else {
                    if let Some(window) = change.opening {
                        s.retire_window(window);
                    }
                    s.notice = Some("Could not save chat layout. Try again.".into());
                    return;
                };
                if change.cancelled
                    || change
                        .opening
                        .as_ref()
                        .is_some_and(|w| w.is_closed() || w.failure().is_some() || !w.is_ready())
                {
                    if let Some(window) = change.opening.take() {
                        s.retire_window(window);
                    }
                    let previous = s.window.clone();
                    s.changing = Some(change);
                    s.task(
                        move |h| async move {
                            h.update::<ChatWindowSettings>(move |w| {
                                // Never restore over an intervening settings edit.
                                if *w == saved {
                                    *w = previous;
                                }
                            })
                            .await
                        },
                        |s, result| {
                            s.changing = None;
                            if result.is_err() {
                                s.notice = Some(
                                    "Could not restore the previous chat layout. Try again.".into(),
                                );
                            }
                        },
                    );
                    return;
                }
                if saved.mode != s.window.mode
                    || saved.legacy_sessions_collapsed != s.window.legacy_sessions_collapsed
                    || saved.placement != s.window.placement
                {
                    chat::character_flags::retire_surface(s);
                }
                s.window = saved;
                if let Some(opened) = change.opening {
                    s.detached = Some(opened);
                }
                if !s.free_chat() {
                    s.close_detached();
                }
                s.resize_primary();
            },
        );
    }

    pub(crate) fn visible(&mut self, visible: bool) {
        self.hidden = !visible;
        stage::pause(
            self,
            !visible
                || adaptive::obscured(self)
                || !matches!(self.screen, Screen::Stage | Screen::Chat),
        );
        if !self.ready() {
            return;
        }
        if visible {
            self.reload_setup(Reload {
                stage: true,
                ..Reload::ALL
            });
            chat::provider_hint::invalidate(self);
            chat::character_flags::refresh(self);
            library::refresh_card_flags(self);
            chat::refresh(self);
            stage::stickers::invalidate(self);
            match self.screen {
                Screen::Integrations => integrations::refresh(self),
                Screen::Settings => {
                    settings::refresh_runtime_status(self);
                    settings::refresh_editor(self);
                    providers::refresh(self);
                }
                Screen::Providers => providers::refresh(self),
                Screen::Voice if self.interactive() => voice::refresh(self),
                Screen::Onboarding if self.interactive() => onboarding::resume(self),
                _ => {}
            }
        } else {
            if self.screen == Screen::Onboarding {
                onboarding::suspend(self);
            } else if self.settings.editing(settings::StagePage::LocalInference) {
                onboarding::downloads::leave(self);
            }
            settings::flush(self);
            voice::stop(self);
            chat::flush_on_hide(self);
        }
    }

    pub(crate) fn trim(&mut self) -> bool {
        self.cards.shrink_to_fit();
        self.sessions.shrink_to_fit();
        if self.hidden {
            stage::pause(self, true);
        }
        true
    }

    pub(crate) fn quit(&mut self) {
        if self.begin_shutdown() {
            self.app.quit();
        }
    }
    pub(crate) fn close_primary(&mut self) -> bool {
        if self.interactive()
            && self
                .detached
                .as_ref()
                .is_some_and(|w| !w.is_closed() && w.failure().is_none())
        {
            library::cancel_picker(self);
            self.library.messages.close();
            self.data.cancel();
            self.primary_closed = true;
            if self.screen == Screen::Onboarding {
                onboarding::interrupt(self);
            } else if self.settings.editing(settings::StagePage::LocalInference) {
                onboarding::downloads::leave(self);
            }
            settings::flush(self);
            // AppHandle::hide queues a primary-only request. A detached chat
            // can keep delivering updates before any visibility notification.
            stage::interrupt(self);
            self.app.hide();
            return false;
        }
        self.begin_shutdown()
    }
    pub(crate) fn begin_shutdown(&mut self) -> bool {
        if matches!(
            self.phase,
            Phase::Closed | Phase::Failed(_) | Phase::Opening
        ) {
            // Fence both a queued on_ready and an already running profile read.
            self.phase = Phase::Closed;
            return true;
        }
        if self.phase != Phase::Ready && self.phase != Phase::RetryClose {
            return false;
        }
        // A failed save can keep an editor open, never its microphone or screen access.
        voice::stop(self);
        if self.screen == Screen::Onboarding {
            onboarding::interrupt(self);
        }
        settings::flush(self);
        // A failed activation can veto Quit without navigating away. Retire
        // unconfirmed conversation bytes even when leave() won't run.
        self.library.cancel_session_import();
        self.library.messages.close();
        if self.interactive() && self.recover_failed_editor() {
            return false;
        }
        chat::session_row::prepare_shutdown(self);
        self.leave();
        stage::pause(self, true);
        if self
            .changing
            .as_ref()
            .is_some_and(|c| !c.saving || c.opening.is_some())
        {
            self.cancel_window_change();
        }
        self.draining_preferences
            .interrupt(settings::preference_saves(self));
        self.phase = Phase::Draining;
        self.drain();
        false
    }
    fn drain(&mut self) {
        if self.phase != Phase::Draining {
            return;
        }
        chat::poll(self);
        // Confirmed writes may still be acquiring a runtime permit or flushing
        // an external document after their originating editor has closed.
        if chat::pending_saves(self)
            || chat::character_flags::committing(self)
            || chat::session_row::committing(self)
            || self.activating_session()
            || onboarding::committing(self)
            || self.data.committing()
            || self.library.committing()
            || settings::committing(self)
            || providers::committing(self)
            || integrations::committing(self)
            || voice::committing(self)
            || stage::committing(self)
            || self.stage.stickers.committing()
            || self.changing.is_some()
        {
            return;
        }
        if self.first_run == FirstRun::RecoverWrite {
            self.first_run = FirstRun::Required;
            self.keep_editing();
            self.stack.clear();
            self.show(Screen::Onboarding);
            self.app.show();
            return;
        }
        // Changing pages would discard an inline rename. Other interrupted
        // preferences can still be presented on the next Quit.
        if !chat::session_row::failed(self)
            && let Some(target) = settings::failed_preference(self, self.draining_preferences)
        {
            self.keep_editing();
            settings::recover_preference(self, target);
            self.navigate(target);
            self.primary_closed = false;
            self.app.show();
            return;
        }
        if self.recover_failed_editor() {
            return;
        }
        self.draining_preferences = Default::default();
        let mut drafts = chat::unsaved(self);
        if let Some(current) = chat::persist(self) {
            drafts.push(current);
        }
        let Some(profile) = self.owner.clone() else {
            self.app.quit();
            return;
        };
        self.phase = Phase::Closing;
        let app = self.app.clone();
        self.executor.spawn(async move {
            let result = async {
                let h = profile.handle();
                for (id, text) in drafts {
                    h.set_draft(&id, text).await.map_err(|_| ())?;
                }
                profile.shutdown().await.map_err(|_| ())
            }
            .await;
            app.update(move |s, _| {
                if result.is_ok() {
                    s.phase = Phase::Closed;
                    s.owner.take();
                    s.app.quit();
                } else {
                    s.phase = Phase::RetryClose;
                    s.primary_closed = false;
                    s.app.show();
                }
            });
        });
    }

    // Check the editors' current results, not a latched shell error that can
    // outlive a successful retry or an explicit cancellation. Only retire the
    // task epoch after all accepted writes have delivered their callbacks.
    fn recover_failed_editor(&mut self) -> bool {
        if chat::session_row::failed(self) {
            if self.phase == Phase::Draining {
                self.keep_editing();
            }
            if self.primary_closed {
                stage::pause(self, true);
            } else {
                self.app.show();
            }
            return true;
        }
        if chat::session_row::submitted(self) {
            // Wait for the active submission before navigating to another
            // rejected editor. Draining has already waited for every receipt.
            return false;
        }
        let page = settings::failed_editor(self);
        let target = if page.is_some() {
            Screen::Settings
        } else if voice::profile_failed(self) {
            voice::recover_profiles(self);
            Screen::Voice
        } else if voice::device_failed(self) {
            voice::recover_devices(self);
            Screen::Voice
        } else if integrations::discord_failed(self) {
            integrations::recover_discord(self);
            Screen::Integrations
        } else if matches!(
            self.session_activation.failure,
            Some(ActivationFailure::NotSaved)
        ) {
            self.screen
        } else {
            return false;
        };
        if self.phase == Phase::Draining {
            self.keep_editing();
        }
        if let Some(page) = page {
            settings::recover_editor(self, page);
        } else if self.screen != target {
            self.navigate(target);
        }
        self.primary_closed = false;
        self.app.show();
        true
    }

    fn keep_editing(&mut self) {
        // A snapshot may have finished while shutdown was ignoring reads.
        // Retire old callbacks before restarting the authoritative snapshots.
        self.task_epoch = self.task_epoch.wrapping_add(1);
        self.refresh_busy = false;
        self.refresh_again = Reload::default();
        self.cue_delivery = None;
        self.phase = Phase::Ready;
        chat::recover_after_close(self);
        stage::stickers::recover_after_close(self);
        self.visible(true);
        if self.screen == Screen::Story {
            story::cards_changed(self);
        }
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn is_fixture(&self) -> bool {
        self.scene.is_some()
    }

    #[cfg(feature = "ui-test")]
    pub(super) fn fixture(
        &mut self,
        scene: &str,
        capture: bool,
        temp: Option<tempfile::TempDir>,
        profile: Runtime,
        snapshot: Snapshot,
        events: broadcast::Receiver<AppEvent>,
    ) {
        self.temp = temp;
        self.attach(profile, events);
        self.apply(snapshot, false);
        self.present_scene(scene);
        if capture || scene == "onboarding-hearing-review" {
            self.scene_reveal = if scene == "mcp-peers" {
                Some(("integrations-scroll", "mcp-test-Local tools"))
            } else if matches!(scene, "mcp-registry-initial" | "mcp-registry-results") {
                Some(("integrations-scroll", "mcp-registry-search"))
            } else {
                crate::stage_fixtures::model_action(scene)
            };
        }
    }
    #[cfg(feature = "ui-test")]
    fn scene_page(scene: &str) -> Option<settings::StagePage> {
        use settings::StagePage;
        match scene {
            "caption-settings" => Some(StagePage::Captions),
            "strip-settings" => Some(StagePage::Controls),
            "model-customizer" => Some(StagePage::Models),
            "stickers" => Some(StagePage::Stickers),
            "user-profile" => Some(StagePage::Profile),
            "display-settings" => Some(StagePage::Display),
            "discover-avatars" => Some(StagePage::Discover),
            "emotion-settings" => Some(StagePage::Emotions),
            "signal-settings" => Some(StagePage::Signals),
            "vision-settings" => Some(StagePage::Vision),
            "chat-preferences" => Some(StagePage::ChatPreferences),
            "local-inference" | "local-inference-phone" => Some(StagePage::LocalInference),
            "render-options" => Some(StagePage::RenderOptions),
            "factorio" => Some(StagePage::Factorio),
            _ => None,
        }
    }

    #[cfg(feature = "ui-test")]
    pub(super) fn present_scene(&mut self, scene: &str) {
        if self.scene.as_deref() == Some(scene) {
            return;
        }
        self.scene = Some(scene.to_owned());
        if matches!(
            scene,
            "onboarding-hearing-phone" | "onboarding-analysis-phone" | "local-inference-phone"
        ) || (scene.starts_with("onboarding-screen-") && scene.ends_with("-phone"))
        {
            self.mobile = true;
        }
        if let Some(page) = Self::scene_page(scene) {
            stage::seed(self, scene);
            settings::open_stage(self, page);
            return;
        }
        let screen = match scene {
            "floating" | "legacy" | "missing-provider" | "chat-markdown" | "provider-hint" => {
                Screen::Chat
            }
            "provider-hint-phone" => {
                self.mobile = true;
                Screen::Chat
            }
            "settings" | "settings-search" | "login" | "login-conflict" => Screen::Settings,
            "providers" | "provider-accounts" => Screen::Providers,
            name if crate::stage_fixtures::setup_step(name).is_some() => Screen::Onboarding,
            "about" | "about-notices" | "local-health" => Screen::About,
            "appearance" => Screen::Appearance,
            "cards" => Screen::Cards,
            "sessions" | "session-library" => Screen::Sessions,
            "memory" => Screen::Memory,
            "data" | "session-export" => Screen::Data,
            "voice" | "voice-devices" => Screen::Voice,
            "voice-profiles" => {
                voice::open_profiles(self);
                Screen::Voice
            }
            "story" | "story-rooftop" => Screen::Story,
            "integrations"
            | "discord"
            | "mcp-peers"
            | "mcp-test-review"
            | "mcp-registry-initial"
            | "mcp-registry-results" => Screen::Integrations,
            "stage" | "model-ready" | "model-error" | "phone" | "tablet" | "contacts"
            | "drawer" | "caption-stage" | "sticker-stage" => Screen::Stage,
            _ => panic!("unknown scene {scene}"),
        };
        if scene == "legacy" {
            self.window.mode = ChatWindowMode::Legacy;
        }
        self.show(screen);
        stage::seed(self, scene);
        chat::seed(self, scene);
        adaptive::seed(self, scene);
        match scene {
            "chat-markdown" | "provider-hint" | "provider-hint-phone" => stage::refresh(self),
            "sticker-stage" => stage::stickers::seed_stage(self),
            "about-notices" => settings::open_notices(self),
            "local-health" => settings::check_health(self),
            "settings-search" => self.settings.set_search("dating sim"),
            "login" | "login-conflict" => self.settings.reveal_login(),
            "voice-devices" => voice::open_devices(self),
            "discord" => integrations::show_discord(self),
            "mcp-test-review" => integrations::fixture_review(self),
            "mcp-registry-initial" | "mcp-registry-results" => {
                integrations::fixture_registry(self, scene == "mcp-registry-results");
            }
            "onboarding-tools-check" | "onboarding-vessel-library" => {
                onboarding::preview_step(self, scene);
            }
            name if name.starts_with("onboarding-screen-") => onboarding::preview_step(self, name),
            _ => {}
        }
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn studio_ready(&self, scene: &str) -> bool {
        self.scene_reveal.is_none()
            && self.scene_loaded(scene)
            && (scene != "onboarding-hearing-review"
                || onboarding::downloads::reviewing(
                    self,
                    anima_runtime::downloads::ModelId::Whisper,
                ))
    }

    // Resolve the scroll request against the real action after the cache read.
    // Ordinary view tests and interactive launches retain their own scroll position.
    #[cfg(feature = "ui-test")]
    fn reveal_scene(&mut self, tx: &mut Tx) -> bool {
        let Some((scroll, action)) = self.scene_reveal else {
            return false;
        };
        let Some(scene) = self
            .scene
            .as_deref()
            .filter(|scene| self.scene_loaded(scene))
        else {
            return false;
        };
        if scene == "onboarding-hearing-review" {
            onboarding::preview_step(self, "onboarding-hearing-review");
        }
        self.scene_reveal = None;
        tx.scroll_center_in_instant(scroll, action);
        true
    }

    #[cfg(feature = "ui-test")]
    fn scene_loaded(&self, scene: &str) -> bool {
        use anima_runtime::downloads::ModelId;
        use onboarding::downloads;
        if self.scene.as_deref() != Some(scene)
            || !self.interactive()
            || self.window_hidden()
            || self.notice.is_some()
        {
            return false;
        }
        if let Some(step) = crate::stage_fixtures::setup_step(scene) {
            return self.screen == Screen::Onboarding
                && self.first_run == FirstRun::Required
                && self.setup.capture_ready(step, scene)
                && match step {
                    "hearing" if scene == "onboarding-hearing-recovery" => {
                        downloads::failed(self, ModelId::Whisper)
                    }
                    "hearing" => downloads::settled(self, ModelId::Whisper),
                    "screen"
                        if matches!(scene, "onboarding-analysis" | "onboarding-analysis-phone") =>
                    {
                        downloads::settled(self, ModelId::Moondream)
                    }
                    _ => true,
                };
        }
        match scene {
            "providers"
            | "provider-accounts"
            | "session-library"
            | "session-export"
            | "provider-hint"
            | "provider-hint-phone" => crate::scene::selection_ready(self, scene),
            "settings-search" => self.screen == Screen::Settings && self.settings.search_ready(),
            "login" | "login-conflict" => {
                self.screen == Screen::Settings
                    && self.settings.login_ready(scene == "login-conflict")
            }
            "local-inference" | "local-inference-phone" => {
                settings::studio_ready(self, settings::StagePage::LocalInference)
                    && downloads::settled(self, ModelId::Whisper)
                    && downloads::settled(self, ModelId::Moondream)
            }
            "story-rooftop" => self.screen == Screen::Story && self.story.capture_ready(),
            "chat-markdown" => self.screen == Screen::Chat && chat::markdown_ready(self),
            "caption-stage" => stage::capture_ready(self, scene) && stage::captions::showing(self),
            "sticker-stage" => {
                stage::capture_ready(self, scene) && self.stage.stickers.ready(scene)
            }
            "voice-profiles" => voice::profiles_ready(self),
            "voice-devices" => self.screen == Screen::Voice && voice::devices_ready(self),
            "discord" => self.screen == Screen::Integrations && self.integrations.discord_ready(),
            "mcp-peers" | "mcp-test-review" => {
                self.screen == Screen::Integrations
                    && integrations::fixture_ready(self, scene == "mcp-test-review")
            }
            "mcp-registry-initial" | "mcp-registry-results" => {
                integrations::registry_fixture_ready(self, scene == "mcp-registry-results")
            }
            "about-notices" => settings::notices_ready(self),
            "local-health" => settings::health_ready(self),
            _ => Self::scene_page(scene).is_some_and(|page| settings::studio_ready(self, page)),
        }
    }
}

pub(crate) fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    if s.phase == Phase::Draining {
        s.drain();
        return s.phase != Phase::Draining;
    }
    if s.phase != Phase::Ready {
        return false;
    }
    if s.refresh_again.pending() {
        s.dispatch_reload();
    }
    if let Some(key) = s.return_focus.take() {
        tx.focus(key, tx.by_keys());
    }
    let mut changed = chat::poll(s)
        | memory::poll(s, tx)
        | settings::poll(s, tx)
        | stage::poll(s, tx)
        | s.stage.stickers.expire(tx)
        | s.poll_speech(false)
        | s.advance_window();
    if s.screen == Screen::Integrations {
        changed |= integrations::poll(s);
    }
    #[cfg(feature = "ui-test")]
    {
        changed |= s.reveal_scene(tx);
    }
    changed | (!s.primary_closed && s.poll_color(tx))
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.phase != Phase::Ready || (s.screen == Screen::Settings && s.window_hidden()) {
        return false;
    }
    // One held Back may blur a field, but must not also discard its draft.
    if tx.key_repeat() && matches!(event.key, Key::Escape | Key::BrowserBack) {
        return true;
    }
    if settings::key(s, event, tx) {
        return true;
    }
    matches!(event.key, Key::Escape | Key::BrowserBack) && back(s, tx)
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    if s.phase != Phase::Ready {
        return false;
    }
    if chat::session_row::back(s, tx) {
        return true;
    }
    if s.screen == Screen::Integrations && integrations::back(s, tx) {
        return true;
    }
    if s.mobile && adaptive::back(s) {
        return true;
    }
    if matches!(s.screen, Screen::Stage | Screen::Chat) && stage::back(s) {
        tx.focus(stage::menu_key(s), true);
        return true;
    }
    if tx.text_focused() {
        tx.blur();
        return true;
    }
    if s.screen == Screen::Onboarding
        && (matches!(s.first_run, FirstRun::Refreshing | FirstRun::RetryRead)
            || onboarding::back(s))
    {
        return true;
    }
    if s.stack.is_empty() && matches!(s.screen, Screen::Stage | Screen::Onboarding) {
        return false;
    }
    // Local menus and fields got first refusal. Falling through from the
    // primary stage to navigate(Stage) would close the other window's editor.
    if s.screen == Screen::Chat
        && tx.window_key() != Some("conversation")
        && chat::session_row::detached_editor(s)
    {
        return true;
    }
    s.back();
    true
}

fn chat_window(s: &State, cx: &mut Cx<State>) -> El {
    s.window_motion(cx, true);
    if s.phase != Phase::Ready {
        return status(s);
    }
    let body = activation_alert(s, chat::view(s, cx));
    chat::images::overlay(s, cx, chat::images::Host::Detached, body)
}

fn activation_alert(s: &State, body: El) -> El {
    let Some(failure) = s.session_activation.failure else {
        return body;
    };
    let t = &s.theme;
    let message = match failure {
        ActivationFailure::Unavailable => "This conversation is no longer available.",
        ActivationFailure::NotSaved => "Could not remember this conversation for next time.",
    };
    let mut alert = row()
        .key(format!(
            "session-activation-{}",
            s.session_activation.receipt
        ))
        .w_full()
        .flex_wrap()
        .padding(12.)
        .gap(8.)
        .center_y()
        .fill(t.surface)
        .child(
            text(message)
                .key("session-activation-error")
                .role("alert")
                .color(t.danger)
                .wrap()
                .grow(1.)
                .min_w(120.),
        );
    if matches!(failure, ActivationFailure::NotSaved) {
        alert = alert.child(theme::button(
            t,
            "retry-activation",
            "Retry",
            State::remember_session,
        ));
    }
    col()
        .w_full()
        .h_full()
        .child(
            alert.child(theme::button(t, "dismiss-activation", "Dismiss", |s| {
                s.session_activation.failure = None;
            })),
        )
        .child(el().grow(1.).min_h(0.).w_full().child(body))
}

fn status(s: &State) -> El {
    let t = &s.theme;
    let mut page = col()
        .w_full()
        .h_full()
        .center()
        .fill(t.bg)
        .padding(28.)
        .gap(16.);
    match s.phase {
        Phase::Opening => page
            .child(theme::title(t, "Anima"))
            .child(theme::hint(t, "Opening your local profile…").key("opening-profile").role("status")),
        Phase::Failed(error) => {
            page = page
                .child(theme::title(
                    t,
                    if error == OpenError::InUse {
                        "Profile already in use"
                    } else {
                        "Your profile could not be opened"
                    },
                ))
                .child(theme::hint(t, &error.to_string()).key("profile-error").role("alert"));
            page.child(theme::primary(t, "retry-profile", "Retry", State::open))
                .child(theme::button(t, "quit", "Quit", State::quit))
        }
        Phase::Ready if s.first_run == FirstRun::RetryRead => page
            .child(theme::title(t, "Setup saved"))
            .child(theme::hint(t, "Your profile could not be reloaded. Retry to open the stage.").role("alert"))
            .child(theme::primary(t, "retry-setup-refresh", "Retry", State::refresh_setup))
            .child(theme::button(t, "quit", "Quit", State::quit)),
        Phase::Ready => page.child(theme::hint(t, "Opening the stage…").role("status")),
        Phase::RetryClose => page
            .child(theme::title(t, "Your draft has not been saved").role("alert"))
            .child(theme::hint(
                t,
                "Check that the profile is writable. You can retry or keep editing. Stopped sessions won't restart automatically.",
            ))
            .child(theme::primary(t, "retry-close", "Retry save", State::quit))
            .child(theme::button(t, "keep-editing", "Keep editing", State::keep_editing))
            .child(theme::button(
                t,
                "discard-edits",
                "Discard unsaved changes and quit",
                |s| s.app.quit(),
            )),
        _ => page.child(theme::hint(t, "Saving your changes…").role("status")),
    }
}

// Native focus is synchronous even when hidden. A view-level focus listener
// would wait for a frame while the runtime's synthesis alarm keeps running.
pub(crate) fn focus(s: &mut State, focused: bool, _: &mut rune::Tx) {
    s.primary_focused = focused;
    if !focused {
        chat::invalidate_filler(s);
    }
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.window_motion(cx, false);
    if s.phase != Phase::Ready
        || (s.screen == Screen::Onboarding
            && matches!(s.first_run, FirstRun::Refreshing | FirstRun::RetryRead))
    {
        s.launch.character.store(false, Ordering::Relaxed);
        return status(s);
    }
    s.primary_width.set(cx.window_size().0);
    let side = s.side_by_side();
    s.launch.character.store(
        s.stage_visible() && stage::character_visible(s),
        Ordering::Relaxed,
    );
    let body = match s.screen {
        Screen::Stage | Screen::Chat if s.mobile => adaptive::view(s, cx),
        Screen::Stage => stage::view(s, cx),
        Screen::Chat if s.detached.is_some() => stage::view(s, cx),
        Screen::Chat if side => row()
            .w_full()
            .h_full()
            .fill(s.theme.bg)
            .child(el().grow(1.).min_w(0.).h_full().child(stage::view(s, cx)))
            .child(el().w(520.).h_full().child(chat::view(s, cx))),
        Screen::Chat => chat::view(s, cx),
        Screen::Onboarding => onboarding::view(s, cx),
        Screen::Providers => providers::view(s, cx),
        Screen::Settings | Screen::Appearance | Screen::About => settings::view(s, cx),
        Screen::Cards | Screen::Sessions => library::view(s, cx),
        Screen::Memory => memory::view(s, cx),
        Screen::Story => story::view(s, cx),
        Screen::Voice => voice::view(s, cx),
        Screen::Integrations => integrations::view(s, cx),
        Screen::Data => data::view(s, cx),
    };
    let mut body = activation_alert(s, body);
    // This failure belongs to the draft, not the current page or its notices.
    // Attached chat already presents the same failure beside its composer.
    let has_composer = if s.mobile {
        matches!(s.screen, Screen::Stage | Screen::Chat) && !s.chat_card_id.is_empty()
    } else {
        s.screen == Screen::Chat && s.detached.is_none()
    };
    if !has_composer && let Some(message) = s.chat.draft_save_error() {
        let t = s.page_theme();
        body = col()
            .w_full()
            .h_full()
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .padding(12.)
                    .gap(8.)
                    .center_y()
                    .fill(t.surface)
                    .child(
                        text(message)
                            .key("draft-save-error")
                            .role("alert")
                            .color(t.danger)
                            .wrap()
                            .grow(1.)
                            .min_w(120.),
                    )
                    .child(theme::button(
                        t,
                        "retry-draft-save",
                        "Retry save",
                        chat::Chat::retry_draft_save,
                    )),
            )
            .child(el().grow(1.).min_h(0.).w_full().child(body));
    }
    if let Some(message) = &s.notice {
        let t = s.page_theme();
        body = col()
            .w_full()
            .h_full()
            .fill(t.bg)
            .child(
                row()
                    .w_full()
                    .padding(12.)
                    .gap(8.)
                    .center_y()
                    .fill(t.surface)
                    .child(
                        text(message.clone())
                            .key("app-notice")
                            .role("status")
                            .color(t.text)
                            .grow(1.)
                            .min_w(0.)
                            .shrink()
                            .max_lines(2),
                    )
                    .child(theme::button(t, "dismiss-notice", "Dismiss", |s| {
                        s.notice = None
                    })),
            )
            .child(el().grow(1.).min_h(0.).w_full().child(body));
    }
    chat::images::overlay(s, cx, chat::images::Host::Primary, body)
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_runtime::{ProfilePaths, chat::TurnSnapshot, events::ActCue};
    use anima_types::{ChatSendRequest, CueKind};

    fn request(session: &str, question: &str) -> ChatSendRequest {
        ChatSendRequest {
            session_id: session.into(),
            content: question.into(),
            attachments: Vec::new(),
            gen_ui: false,
            persona: None,
            tools_enabled: false,
            trigger_only: false,
            scene_hint: None,
        }
    }

    fn until(ui: &mut rune::Runtime<State>, ready: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            if ready(&ui.state) {
                return;
            }
            assert!(Instant::now() < deadline, "{}", ui.accessibility_json());
            std::thread::yield_now();
        }
    }

    mod filler {
        use super::*;
        use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
        use anima_runtime::providers::ProviderEdit;
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{Ipv4Addr, TcpListener, TcpStream};
        use tokio::sync::Notify;

        mod capture {
            use crate as anima_app;
            include!("../tests/support/capture.rs");
        }

        struct Answer {
            start: Notify,
            seal: Option<Arc<Notify>>,
        }

        #[async_trait::async_trait]
        impl ChatProvider for Answer {
            fn id(&self) -> &str {
                "openai-compatible"
            }

            async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
                Ok(Vec::new())
            }

            async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
                use futures_util::{StreamExt, stream};

                self.start.notified().await;
                let seal = self.seal.clone();
                let text = if seal.is_some() {
                    "The<|ACT:emotion=happy,intensity=0.8|> answer.<|ACT:motion=welcomingwavewithbothhands,intensity=0.6|>"
                } else {
                    "The answer."
                };
                Ok(Box::pin(stream::iter([Ok(ChatChunk::text(text))]).chain(
                    stream::once(async move {
                        if let Some(gate) = seal {
                            gate.notified().await;
                        }
                        Ok(ChatChunk::finish("stop"))
                    }),
                )))
            }
        }

        struct Conversation {
            ui: rune::Runtime<State>,
            answer: Arc<Answer>,
            speech: TcpListener,
            _workers: tokio::runtime::Runtime,
            _root: tempfile::TempDir,
        }

        fn conversation() -> Conversation {
            controlled("legacy", (1100., 860.), true, None)
        }

        fn controlled(
            scene: &'static str,
            size: (f32, f32),
            speech_enabled: bool,
            seal: Option<Arc<Notify>>,
        ) -> Conversation {
            let root = tempfile::tempdir().unwrap();
            let paths = ProfilePaths::preview(root.path()).unwrap();
            let answer = Arc::new(Answer {
                start: Notify::new(),
                seal,
            });
            let provider: Arc<dyn ChatProvider> = answer.clone();
            let speech = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            speech.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}/v1/", speech.local_addr().unwrap());
            let workers = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let profile = workers.block_on(async {
                let profile = Runtime::open_with_providers(
                    paths,
                    [(provider.id().to_owned(), provider)].into(),
                )
                .unwrap();
                let h = profile.handle();
                h.skip_onboarding().await.unwrap();
                let document = serde_json::json!({
                    "name": "Mira",
                    "extensions": {"airi": {"acting": {"pacing": {
                        "enabled": true, "armMaxMs": 900,
                        "fillers": [{"enabled": true, "category": "generic", "text": "Let me think."}]
                    }}}}
                });
                let card = h.create_card("Mira", document.to_string()).await.unwrap();
                h.update::<CardsSettings>(move |c| c.active_card_id = card.id)
                    .await
                    .unwrap();
                h.select_provider("openai-compatible", "controlled")
                    .await
                    .unwrap();
                let family = "openai-compatible-audio-speech";
                h.save_provider(ProviderEdit {
                    id: family.into(),
                    enabled: true,
                    model: "fixture-model".into(),
                    base_url: Some(endpoint),
                    api_key: Some("fixture-key".into()),
                    ..Default::default()
                })
                .await
                .unwrap();
                h.update::<SpeechSettings>(move |s| {
                    s.active_provider = family.into();
                    s.active_model = "fixture-model".into();
                    s.voice = "fixture-voice".into();
                    s.enabled = speech_enabled;
                    s.output_volume = 1.;
                })
                .await
                .unwrap();
                profile
            });
            let mut ui = crate::test_app_with_runtime(scene, size, profile)
                .headless_runtime_with_on_ready(size, rune::Env::default());
            ui.window_focus(true);
            if speech_enabled {
                review(&mut ui, false);
            } else {
                until(&mut ui, |s| {
                    s.ready() && s.chat_name == "Mira" && s.chat.automatic_speech() == Some(false)
                });
            }
            Conversation {
                ui,
                answer,
                speech,
                _workers: workers,
                _root: root,
            }
        }

        fn review(ui: &mut rune::Runtime<State>, armed: bool) {
            use rune::rune_json::Value;

            fn checked(node: &Value) -> Option<bool> {
                if node.get("key").and_then(Value::as_str) == Some("chat-filler") {
                    return Some(node.get("states").and_then(Value::as_array).is_some_and(
                        |states| states.iter().any(|s| s.as_str() == Some("checked")),
                    ));
                }
                node.get("children")?.as_array()?.iter().find_map(checked)
            }

            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                ui.frame(1. / 60.);
                let tree = ui.accessibility_json();
                if let Some(actual) = checked(&tree) {
                    assert_eq!(actual, armed);
                    return;
                }
                assert!(Instant::now() < deadline, "{tree}");
                std::thread::yield_now();
            }
        }

        // Keep synthesis pending: we observe actual requests without returning
        // any device-playable audio, and can distinguish revocation from timeout.
        fn request(ui: &mut rune::Runtime<State>, server: &TcpListener, text: &str) -> TcpStream {
            let deadline = Instant::now() + Duration::from_secs(5);
            let socket = loop {
                match server.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "missing speech for {text}");
                        ui.frame(1. / 60.);
                        std::thread::yield_now();
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            assert!(headers.starts_with("POST /v1/audio/speech "));
            let size = headers
                .to_ascii_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["input"], text);
            reader.into_inner()
        }

        #[test]
        fn assistant_cue_attribution_follows_only_the_admitted_reply() {
            const EMOTION: &str = "Mira · Emotion cue: happy · 80%";
            const MOTION: &str = "Mira · Motion cue: welcomingwavewithbothhands · 60%";
            for (scene, size, speech, capture_name) in [
                ("legacy", (1100., 860.), true, "ci1-desktop"),
                ("phone", (320., 844.), false, "ci1-phone"),
            ] {
                let seal = Arc::new(Notify::new());
                let mut app = controlled(scene, size, speech, Some(seal.clone()));
                let ui = &mut app.ui;
                ui.click("composer");
                ui.key(KeyEvent::from(Key::Text("A question".into())));
                ui.frame(0.);
                ui.click("send");
                until(ui, |s| {
                    s.chat.caption_turn().is_some_and(|t| {
                        !s.session_id.is_empty() && s.cue_message() == Some(t.message_id.as_str())
                    }) && s.chat.automatic_speech().is_some()
                });
                pause_delivery(ui);
                let id = ui.state.cue_message().unwrap().to_owned();
                let article = format!("message-{id}");
                let fork = format!("chat-fork-{id}");
                let mut events = ui.state.runtime_handle().unwrap().subscribe();
                let mut next = || {
                    app._workers.block_on(async {
                        tokio::time::timeout(Duration::from_secs(5), async {
                            loop {
                                let event = events.recv().await.unwrap();
                                if matches!(
                                    event,
                                    AppEvent::Cue { .. } | AppEvent::TurnFinished { .. }
                                ) {
                                    break event;
                                }
                            }
                        })
                        .await
                        .unwrap()
                    })
                };
                app.answer.start.notify_one();
                let emotion = next();
                let motion = next();
                let mut late = emotion.clone();
                let AppEvent::Cue { ordinal, .. } = &mut late else {
                    panic!("missing first cue");
                };
                *ordinal = 99;
                let mut foreign = late.clone();
                if let AppEvent::Cue { cue, .. } = &mut foreign {
                    cue.actor_id = "another-actor".into();
                }
                // The first cue precedes its nonempty snapshot. A high ordinal
                // for another actor must neither replace it nor spend our cursor.
                ui.update(|s, _| {
                    s.apply_events(vec![emotion.clone(), foreign]);
                    chat::refresh(s);
                });
                until(ui, |s| {
                    s.chat
                        .caption_turn()
                        .is_some_and(|t| !t.text.is_empty() && t.outcome.is_none())
                        && s.chat.automatic_speech().is_some()
                });
                let header = |ui: &mut rune::Runtime<State>, expected: &str, folded: bool| {
                    for key in [article.as_str(), "chat-reply-cue"] {
                        ui.update(|_, tx| tx.scroll_into_view(key.to_owned()));
                        ui.frame(1. / 60.);
                        ui.settle_all();
                        ui.frame(0.);
                    }
                    let elements = ui.elements();
                    let find = |key: &str| {
                        elements
                            .iter()
                            .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
                            .unwrap_or_else(|| panic!("missing {key} on {scene}"))
                    };
                    let mut labels = elements.iter().filter(|e| {
                        !e.exiting && !e.flying && e.key.as_deref() == Some("chat-reply-cue")
                    });
                    let cue = labels.next().expect("missing assistant cue");
                    assert!(labels.next().is_none(), "duplicate assistant cue");
                    assert!(cue.path.starts_with(&find(&article).path));
                    assert_eq!(cue.text.as_deref(), Some(expected));
                    assert_eq!(find(&fork).disabled, !folded);
                    let [width, height] = cue.text_size.unwrap();
                    assert!(
                        !cue.text_cut
                            && width <= cue.visible[2] + 1.
                            && height <= cue.visible[3] + 1.
                            && cue.visible[2] >= cue.rect[2] - 0.5
                            && cue.visible[3] >= cue.rect[3] - 0.5,
                        "{scene}: {width} × {height} in {:?}",
                        cue.visible
                    );
                    cue.text_style.as_ref().unwrap().size
                };
                let normal = header(ui, EMOTION, false);
                let replace = |ui: &mut rune::Runtime<State>| {
                    ui.update(|s, _| s.apply_events(vec![motion.clone(), emotion.clone()]));
                };
                // With speech off, deliver while still streaming. With CH1 off,
                // race the durable history read ahead of the second delivery.
                if !speech {
                    replace(ui);
                    header(ui, MOTION, false);
                }
                seal.notify_one();
                let finish = next();
                assert!(matches!(
                    finish,
                    AppEvent::TurnFinished {
                        outcome: TurnOutcome::Complete,
                        ..
                    }
                ));
                let complete = |s: &State| {
                    !s.refresh_busy
                        && s.chat.automatic_speech().is_some()
                        && s.chat.caption_turn().is_some_and(|t| {
                            t.message_id == id && t.outcome == Some(TurnOutcome::Complete)
                        })
                };
                if speech {
                    ui.update(|s, _| chat::refresh(s));
                    until(ui, complete);
                    header(ui, EMOTION, true);
                    replace(ui);
                }
                ui.update(|s, _| s.apply_events(vec![finish, late.clone()]));
                if speech {
                    request(ui, &app.speech, "The answer.")
                        .write_all(
                            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .unwrap();
                }
                until(ui, |s| complete(s) && s.speech.is_none());
                assert_eq!(
                    app.speech.accept().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                ui.set_system_text_scale(1.5);
                ui.frame(0.);
                ui.frame(0.);
                assert!(header(ui, MOTION, true) > normal);
                capture::save(ui, "ANIMA_CI_CAPTURE_DIR", "chat-body", capture_name);
                if speech {
                    ui.click(&format!("chat-copy-{id}"));
                    assert_eq!(ui.take_copy_request().as_deref(), Some("The answer."));
                    ui.click(&format!("reply-{id}"));
                    assert_eq!(ui.state.chat.input.text, "> The answer.\n\n");
                }
                ui.update(|s, _| s.apply_events(vec![AppEvent::CoreResyncRequired]));
                until(ui, complete);
                ui.update(|s, _| s.apply_events(vec![late]));
                ui.frame(0.);
                ui.settle_all();
                ui.frame(0.);
                assert!(ui.find(&article).is_some());
                assert!(ui.find("chat-reply-cue").is_none());
            }
        }

        #[test]
        fn filler_from_first_send_is_revoked_on_blur_without_losing_or_replaying_the_answer() {
            let mut app = conversation();
            let ui = &mut app.ui;
            assert!(ui.state.session_id.is_empty());
            ui.click("composer");
            ui.key(KeyEvent::from(Key::Text("A question".into())));
            ui.frame(0.);
            ui.click("chat-filler");
            review(ui, true);
            ui.click("send");
            until(ui, |s| {
                !s.session_id.is_empty() && s.chat.caption_turn().is_some()
            });
            let mut pending = request(ui, &app.speech, "Let me think.");
            ui.window_focus(false);
            // A minimized window may never render the next frame.
            match pending.read(&mut [0]) {
                Ok(0) => {}
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                other => panic!("blur did not revoke pending synthesis: {other:?}"),
            }
            ui.window_focus(true);
            ui.frame(0.);
            app.answer.start.notify_one();
            let mut answer = request(ui, &app.speech, "The answer.");
            answer
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            until(ui, |s| s.speech.is_none());
            let turn = ui.state.chat.caption_turn().unwrap().clone();
            assert_eq!(turn.outcome, Some(TurnOutcome::Complete));
            ui.update(|s, _| {
                s.apply_events(vec![
                    AppEvent::Turn {
                        session_id: turn.session_id.clone(),
                        message_id: turn.message_id.clone(),
                        revision: 0,
                    },
                    AppEvent::TurnFinished {
                        session_id: turn.session_id.clone(),
                        message_id: turn.message_id.clone(),
                        outcome: TurnOutcome::Complete,
                    },
                ]);
            });
            until(ui, |s| {
                !s.refresh_busy && s.chat.automatic_speech().is_some()
            });
            review(ui, false);
            assert!(ui.state.speech.is_none());
            assert_eq!(
                app.speech.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            let h = ui.state.runtime_handle().unwrap();
            let history = ui
                .state
                .executor
                .block_on(h.history(&turn.session_id))
                .unwrap();
            assert_eq!(
                history
                    .iter()
                    .map(|row| row.content.as_str())
                    .collect::<Vec<_>>(),
                ["A question", "The answer."]
            );
        }

        #[test]
        fn filler_grant_does_not_follow_a_returned_or_detached_composer() {
            let mut app = conversation();
            let ui = &mut app.ui;
            ui.click("chat-filler");
            review(ui, true);
            ui.update(|s, _| {
                s.navigate(Screen::Stage);
                s.navigate(Screen::Chat);
            });
            review(ui, false);
            ui.click("chat-filler");
            review(ui, true);
            ui.set_live_visible(false);
            ui.window_focus(false);
            ui.set_live_visible(true);
            ui.frame(0.);
            assert!(!ui.state.filler_foreground());
            assert!(ui.find("chat-filler").is_none());
            ui.window_focus(true);
            review(ui, false);
            ui.click("chat-filler");
            review(ui, true);
            ui.update(|s, _| s.apply_events(vec![AppEvent::CoreResyncRequired]));
            review(ui, false);
            ui.click("chat-filler");
            review(ui, true);
            ui.update(|s, _| assert!(s.open_detached()));
            ui.frame(0.);
            assert!(ui.shared_window_keys().contains(&"conversation"));
            assert!(!ui.state.filler_foreground());
            assert!(ui.request_close_window("conversation"));
            ui.update(|s, _| s.navigate(Screen::Chat));
            review(ui, false);
        }
    }

    fn painted(ui: &rune::Runtime<State>, key: &str) -> rune::Color {
        ui.elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .and_then(|el| el.effective_fill)
            .unwrap_or_else(|| panic!("unpainted {key}"))
    }

    fn changed(key: &str) -> AppEvent {
        AppEvent::Core(CoreEvent::SettingsChanged { key: key.into() })
    }

    // Freeze only delivery, not the runtime. Tests can now advance durable
    // state before releasing an exact notification or a lagged real receiver.
    fn pause_delivery(ui: &mut rune::Runtime<State>) {
        let relay = ui.state.relay.take().unwrap();
        relay.abort();
        let _ = ui.state.executor.block_on(relay);
        until(ui, |s| !s.refresh_busy && !s.refresh_again.pending());
    }

    fn active_screen_preview() -> rune::Runtime<State> {
        let size = (900., 1100.);
        let mut ui = crate::test_app("onboarding-screen-active", size)
            .headless_runtime(size, rune::Env::new(true, 1.));
        pause_delivery(&mut ui);
        assert!(ui.find("setup-awareness-active").is_some());
        ui
    }

    fn expect_fresh_screen_review(ui: &mut rune::Runtime<State>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            assert!(ui.find("setup-awareness-active").is_none());
            assert!(ui.find("setup-awareness-list").is_none());
            if ui.find("setup-awareness-review").is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "{}", ui.accessibility_json());
            std::thread::yield_now();
        }
    }

    #[test]
    fn hidden_or_reloaded_setup_never_restores_screen_consent() {
        let mut ui = active_screen_preview();
        ui.update(|s, _| s.apply_events(vec![AppEvent::SessionsChanged]));
        until(&mut ui, |s| !s.refresh_busy);
        assert!(ui.find("setup-awareness-active").is_some());
        ui.set_live_visible(false);
        ui.frame(0.);
        ui.set_live_visible(true);
        expect_fresh_screen_review(&mut ui);

        // Hold a genuine successful read while the setup owner changes. It must
        // neither keep the old session alive nor admit another on a failed read.
        let mut ui = active_screen_preview();
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let rows = anima_store::SettingsRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        let h = ui.state.runtime_handle().unwrap();
        let saved = ui
            .state
            .executor
            .block_on(h.settings::<OnboardingSettings>())
            .unwrap();
        ui.state.refresh_again = Reload::ALL;
        let request = ui.state.take_reload().unwrap();
        let prior = ui
            .state
            .executor
            .block_on(Snapshot::load(&h, request, false));
        rows.set(
            OnboardingSettings::KEY,
            &serde_json::json!({"onboarding/v3-completed": []}),
        )
        .unwrap();
        ui.update(|s, _| s.apply_events(vec![changed(OnboardingSettings::KEY)]));
        ui.frame(0.);
        assert!(ui.find("setup-screen-profile-loading").is_some());
        assert!(ui.find("setup-awareness-active").is_none());
        ui.update(|s, _| s.finish_reload(request, prior));
        until(&mut ui, |s| !s.refresh_busy);
        assert!(ui.find("setup-screen-profile-error").is_some());
        assert!(ui.find("setup-awareness-review").is_none());
        rows.set(OnboardingSettings::KEY, &saved).unwrap();
        ui.update(|_, tx| {
            tx.scroll_center_in_instant("setup-scroll", "setup-screen-profile-retry")
        });
        ui.frame(0.);
        ui.click("setup-screen-profile-retry");
        expect_fresh_screen_review(&mut ui);
        assert!(ui.find("app-notice").is_none());
    }

    #[test]
    fn quit_retires_screen_consent_even_if_the_editor_stays_open() {
        let mut ui = active_screen_preview();
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let blocked = paths.support.join("composer_drafts.json");
        std::fs::create_dir(&blocked).unwrap();
        ui.update(|s, _| chat::dictated(s, "Unsent words".into()));
        ui.request_quit(rune::QuitReason::User);
        until(&mut ui, |s| s.phase == Phase::RetryClose);
        std::fs::remove_dir(blocked).unwrap();
        ui.click("keep-editing");
        expect_fresh_screen_review(&mut ui);
        assert_eq!(chat::persist(&ui.state).unwrap().1, "Unsent words");
        ui.request_quit(rune::QuitReason::User);
        until(&mut ui, |s| s.phase == Phase::Closed);
    }

    #[test]
    fn blank_imports_cannot_claim_the_new_composer_or_shadow_a_real_conversation() {
        for (scene, size, row_key, contact_key) in [
            ("legacy", (1100., 900.), "chat-session-", "chat-character-"),
            ("phone", (390., 844.), "mobile-session-", "mobile-contact-"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let profile = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
            let h = profile.handle();
            let valid = " padded ";
            let stage = crate::executor().unwrap().block_on(async {
                h.skip_onboarding().await.unwrap();
                let a = h
                    .create_card("Mira", r#"{"name":"Mira"}"#.into())
                    .await
                    .unwrap();
                let b = h
                    .create_card("June", r#"{"name":"June"}"#.into())
                    .await
                    .unwrap();
                let selected = a.id.clone();
                h.update::<CardsSettings>(move |s| s.active_card_id = selected)
                    .await
                    .unwrap();
                h.set_draft("", "New draft".into()).await.unwrap();
                for (id, title, speaker, at) in [
                    ("", "Wrong speaker", &b.id, 3),
                    ("  ", "Wrong session", &a.id, 2),
                    (valid, "Real conversation", &a.id, 1),
                ] {
                    let header = serde_json::json!({"type":"session", "session":{
                        "id":id, "title":title, "created_at":at, "updated_at":at,
                        "metadata":{"characterId":speaker}
                    }});
                    h.import_session(serde_json::to_vec(&header).unwrap())
                        .await
                        .unwrap();
                }
                a.id
            });
            let mut ui = crate::test_app_with_runtime(scene, size, profile)
                .headless_runtime(size, rune::Env::default());
            until(&mut ui, |s| {
                s.chat.input.text == "New draft" && s.chat.automatic_speech().is_some()
            });
            assert!(ui.state.session_id.is_empty());
            assert_eq!(ui.state.chat_card_id, stage);
            assert!(ui.find("composer").is_some());
            ui.click("composer");
            ui.key(KeyEvent::from(Key::Text("!".into())));
            ui.frame(0.);
            assert!(ui.state.chat.input.text.contains('!'), "{scene}");
            if scene == "phone" {
                ui.click("mobile-contacts-open");
                ui.frame(0.);
            }
            assert!(ui.find(&format!("{row_key}{valid}")).is_some());
            assert!(ui.find(&format!("{row_key}  ")).is_none());
            assert!(
                !ui.accessibility_json()
                    .to_string()
                    .contains("Wrong speaker")
            );
            ui.click(&format!("{contact_key}{stage}"));
            until(&mut ui, |s| {
                s.session_id == valid && !s.activating_session()
            });
            assert_eq!(
                ui.state
                    .executor
                    .block_on(h.active_session())
                    .unwrap()
                    .unwrap()
                    .id,
                valid
            );
        }
    }

    #[test]
    fn superseded_profile_cannot_expose_a_stale_conversation_name() {
        let size = (1100., 900.);
        let mut ui = crate::test_app("legacy", size).headless_runtime(size, rune::Env::default());
        pause_delivery(&mut ui);
        let h = ui.state.runtime_handle().unwrap();
        let id = ui.state.session_id.clone();
        let row = format!("chat-session-{id}");
        assert!(ui.find(&row).is_some());
        assert!(ui.accessibility_json().to_string().contains("Observatory"));
        ui.state
            .executor
            .block_on(h.rename_session(&id, "Stale session"))
            .unwrap();
        ui.state.refresh_again = Reload {
            profile: true,
            ..Reload::default()
        };
        let requested = ui.state.take_reload().unwrap();
        let old = ui
            .state
            .executor
            .block_on(Snapshot::load(&h, requested, false));
        ui.state
            .executor
            .block_on(h.rename_session(&id, "Fresh session"))
            .unwrap();
        ui.update(|s, _| {
            s.reload(requested);
            s.finish_reload(requested, old);
            // Check before the next read can repair an incorrectly applied name.
            assert_eq!(
                s.sessions.iter().find(|r| r.id == id).unwrap().title,
                "Observatory"
            );
        });
        until(&mut ui, |s| !s.refresh_busy && !s.refresh_again.pending());
        let tree = ui.accessibility_json().to_string();
        assert!(ui.find(&row).is_some() && ui.find("chat-title").is_some());
        assert!(tree.contains("Fresh session"));
        assert!(!tree.contains("Stale session") && !tree.contains("Observatory"));
        assert_eq!(ui.state.session_id, id);
    }

    #[test]
    fn activation_denial_retains_the_visible_chat_and_quit_drains_its_retry() {
        let size = (1100., 900.);
        let mut ui = crate::test_app("legacy", size).headless_runtime(size, rune::Env::default());
        let h = ui.state.runtime_handle().unwrap();
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let prior = ui.state.session_id.clone();
        let row = ui
            .state
            .executor
            .block_on(h.create_session("Afternoon walk"))
            .unwrap();
        let id = row.id.clone();
        db.execute_batch(
            "create trigger deny_open before update on settings when new.key = 'settings/chat'
             begin select raise(abort, 'private denial'); end;",
        )
        .unwrap();
        ui.update(|s, _| s.open_created_session(row));
        until(&mut ui, |s| !s.activating_session());
        assert_eq!(ui.state.session_id, id);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Afternoon walk"));
        assert!(tree.contains("Could not remember this conversation for next time."));
        assert!(!tree.contains("private denial"));
        assert_eq!(
            ui.state
                .executor
                .block_on(h.active_session())
                .unwrap()
                .unwrap()
                .id,
            prior
        );
        ui.request_quit(rune::QuitReason::User);
        ui.frame(0.);
        assert!(ui.find("retry-activation").is_some());
        db.execute_batch("drop trigger deny_open;").unwrap();
        ui.click("retry-activation");
        ui.request_quit(rune::QuitReason::User);
        until(&mut ui, |s| s.phase == Phase::Closed);
        let saved: String = db.query_row(
            "select json_extract(value, '$.activeSessionId') from settings where key='settings/chat'",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(saved, id);
    }

    #[test]
    fn quit_after_rapid_opens_remembers_the_last_conversation_not_the_first_writer() {
        let size = (1100., 900.);
        let mut ui = crate::test_app("legacy", size).headless_runtime(size, rune::Env::default());
        let h = ui.state.runtime_handle().unwrap();
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let (first, second, last) = ui.state.executor.block_on(async {
            (
                h.create_session("First").await.unwrap(),
                h.create_session("Intermediate").await.unwrap(),
                h.create_session("Last").await.unwrap(),
            )
        });
        let last_id = last.id.clone();
        ui.update(|s, _| {
            s.open_created_session(first);
            s.open_created_session(second);
            s.open_created_session(last);
        });
        ui.request_quit(rune::QuitReason::User);
        until(&mut ui, |s| s.phase == Phase::Closed);
        let saved: String = db.query_row(
            "select json_extract(value, '$.activeSessionId') from settings where key='settings/chat'",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(saved, last_id);
    }

    #[test]
    fn theme_does_not_rebind_cards_sessions_or_captions_and_unknown_keys_are_ignored() {
        let size = (900., 950.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| {
            stage::capture_ready(s, "stage") && s.stage.caption_editor.ready()
        });
        pause_delivery(&mut ui);
        let h = ui.state.runtime_handle().unwrap();
        let initial = ui.state.stage.caption_settings.docking.clone();
        let (card, session) = ui.state.executor.block_on(async {
            let card = h
                .create_card("June", r#"{"name":"June"}"#.into())
                .await
                .unwrap();
            let session = h.create_session("Other conversation").await.unwrap();
            let id = card.id.clone();
            h.update::<CardsSettings>(move |v| v.active_card_id = id)
                .await
                .unwrap();
            h.update::<CaptionsSettings>(|v| v.docking = "top".into())
                .await
                .unwrap();
            h.update::<ThemeSettings>(|v| v.dark = false).await.unwrap();
            (card, session)
        });
        ui.update(|s, _| s.apply_events(vec![changed(ThemeSettings::KEY)]));
        until(&mut ui, |s| !s.theme.dark);
        assert!(painted(&ui, "stage-backdrop").luminance() > 0.9);
        assert!(!ui.state.cards.iter().any(|row| row.id == card.id));
        assert!(!ui.state.sessions.iter().any(|row| row.id == session.id));
        assert_eq!(ui.state.stage.caption_settings.docking, initial);
        ui.update(|s, _| s.apply_events(vec![changed(CaptionsSettings::KEY)]));
        until(&mut ui, |s| s.stage.caption_settings.docking == "top");
        ui.state
            .executor
            .block_on(h.update::<CaptionsSettings>(|v| v.docking = "bottom".into()))
            .unwrap();
        ui.update(|s, _| {
            s.apply_events(vec![
                changed("42"),
                changed("settings/captions/extra"),
                changed(""),
            ])
        });
        assert!(ui.state.stage.caption_editor.ready() && !ui.state.refresh_busy);
        assert_eq!(ui.state.stage.caption_settings.docking, "top");
        ui.update(|s, _| s.apply_events(vec![changed(CardsSettings::KEY)]));
        until(&mut ui, |s| {
            s.card_id == card.id && s.stage.caption_settings.docking == "bottom"
        });
        assert_eq!(ui.state.card_name, "June");
        assert!(ui.state.sessions.iter().any(|row| row.id == session.id));
    }

    #[test]
    fn superseded_preferences_cannot_undo_a_save_after_back() {
        let size = (960., 1400.);
        let mut ui = crate::test_app("settings", size).headless_runtime(size, rune::Env::default());
        pause_delivery(&mut ui);
        let h = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(h.update::<GeneralSettings>(|g| {
                g.language = "ja".into();
                g.disable_transitions = false;
            }))
            .unwrap();
        ui.update(|s, _| s.navigate(Screen::Appearance));
        ui.frame(0.);
        // Hold the real worker result at the UI handoff. Neither the save nor
        // the subsequent peer update can rely on their notifications arriving first.
        ui.state.refresh_again = Reload::ALL;
        let requested = ui.state.take_reload().unwrap();
        let old = ui
            .state
            .executor
            .block_on(Snapshot::load(&h, requested, false));
        ui.click("appearance-dark");
        ui.frame(0.);
        ui.click("appearance-save");
        ui.key(KeyEvent::from(Key::BrowserBack));
        until(&mut ui, |s| {
            s.screen == Screen::Settings && !settings::saving_preferences(s)
        });
        assert!(painted(&ui, "settings-page").luminance() > 0.9);
        ui.update(|_, tx| tx.scroll_into_view("general-language"));
        ui.frame(0.);
        ui.click("general-language");
        ui.key(KeyEvent::from(Key::Text("ko".into())));
        ui.frame(0.);
        ui.update(|_, tx| tx.scroll_into_view("general-save"));
        ui.frame(0.);
        ui.click("general-save");
        until(&mut ui, |s| !settings::saving_preferences(s));
        let locale = "Requested: ko. Interface: English only.";
        assert!(ui.accessibility_json().to_string().contains(locale));
        ui.update(|s, _| {
            s.finish_reload(requested, old);
            assert!(!s.theme.dark, "a pre-save reply was painted after the save");
            assert!(
                s.reduce_motion,
                "motion came from the superseded Japanese snapshot"
            );
        });
        ui.frame(0.);
        assert!(ui.accessibility_json().to_string().contains(locale));
        until(&mut ui, |s| !s.refresh_busy && !s.reduce_motion);
        assert!(ui.accessibility_json().to_string().contains(locale));
        let light = painted(&ui, "settings-page");
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let rows = anima_store::SettingsRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        rows.set(
            GeneralSettings::KEY,
            &serde_json::json!({"language":false,"disableTransitions":"false"}),
        )
        .unwrap();
        rows.set(ThemeSettings::KEY, &serde_json::json!({"dark":"bad"}))
            .unwrap();
        ui.update(|s, _| {
            s.apply_events(vec![
                changed(GeneralSettings::KEY),
                changed(ThemeSettings::KEY),
            ])
        });
        until(&mut ui, |s| !s.refresh_busy);
        assert!(ui.find("general-load-error").is_some());
        assert!(ui.accessibility_json().to_string().contains(locale));
        assert!(!ui.reduced_motion());
        assert_eq!(painted(&ui, "settings-page"), light);
    }

    #[test]
    fn single_section_recovery_dismisses_only_the_last_preference_warning() {
        let size = (450., 600.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        pause_delivery(&mut ui);
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let rows = anima_store::SettingsRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        for key in [GeneralSettings::KEY, ThemeSettings::KEY] {
            rows.set(key, &serde_json::json!([])).unwrap();
        }
        ui.update(|s, _| {
            s.apply_events(vec![
                changed(ThemeSettings::KEY),
                changed(GeneralSettings::KEY),
            ])
        });
        until(&mut ui, |s| !s.refresh_busy);
        assert!(ui.find("app-notice").is_some());
        rows.set(ThemeSettings::KEY, &serde_json::json!({"dark":false}))
            .unwrap();
        ui.update(|s, _| s.apply_events(vec![changed(ThemeSettings::KEY)]));
        until(&mut ui, |s| !s.theme.dark);
        assert!(
            ui.find("app-notice").is_some(),
            "General is still unavailable"
        );
        rows.set(
            GeneralSettings::KEY,
            &serde_json::json!({"disableTransitions":false}),
        )
        .unwrap();
        ui.update(|s, _| s.apply_events(vec![changed(GeneralSettings::KEY)]));
        until(&mut ui, |s| !s.reduce_motion);
        assert!(ui.find("app-notice").is_none());
    }

    #[test]
    fn lagged_preferences_repair_the_live_composer_stage_and_palette_then_accept_later_general() {
        use anima_core::settings::ChatSendMode;
        let size = (970., 800.);
        let mut ui = crate::test_app("floating", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| s.chat.automatic_speech().is_some());
        pause_delivery(&mut ui);
        let h = ui.state.runtime_handle().unwrap();
        let lagged = h.subscribe();
        let mut witness = h.subscribe();
        ui.state.executor.block_on(async {
            h.update::<ChatSettings>(|v| v.send_mode = ChatSendMode::CtrlEnter).await.unwrap();
            h.update::<ThemeSettings>(|v| v.dark = false).await.unwrap();
            h.update::<CaptionsSettings>(|v| v.docking = "top".into()).await.unwrap();
            h.update::<GeneralSettings>(|v| v.language = "ja".into()).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while !matches!(witness.recv().await.unwrap(), AppEvent::Core(CoreEvent::SettingsChanged { key }) if key == GeneralSettings::KEY) {}
            }).await.unwrap();
            // Overflow the actual 256-entry subscriber with another session's
            // draft events. None of its surviving tail can repair this composer.
            for i in 0..257 {
                h.set_draft("", i.to_string()).await.unwrap();
            }
        });
        assert!(lagged.len() > 256);
        assert!(ui.state.theme.dark);
        ui.state.listen(lagged);
        until(&mut ui, |s| {
            !s.theme.dark
                && s.stage.caption_settings.docking == "top"
                && s.chat.automatic_speech().is_some()
        });
        assert!(painted(&ui, "composer").luminance() > 0.9);
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("keep editing".into())));
        ui.key(KeyEvent::from(Key::Enter));
        ui.frame(0.);
        assert_eq!(chat::persist(&ui.state).unwrap().1, "keep editing\n");
        assert!(
            ui.state
                .executor
                .block_on(h.history(&ui.state.session_id))
                .unwrap()
                .is_empty()
        );
        ui.update(|s, _| s.navigate(Screen::Settings));
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Requested: ja.")
        );
        ui.state
            .executor
            .block_on(h.update::<GeneralSettings>(|v| {
                v.language = "ko".into();
                v.disable_transitions = false;
            }))
            .unwrap();
        until(&mut ui, |s| !s.reduce_motion);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Requested: ko.")
        );
    }

    fn dynamic_appearance(system_reduced: bool) -> (tempfile::TempDir, rune::Runtime<State>) {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let runtime = Runtime::open(paths).unwrap();
        let h = runtime.handle();
        crate::executor().unwrap().block_on(async {
            h.skip_onboarding().await.unwrap();
            h.update::<GeneralSettings>(|g| g.disable_transitions = false)
                .await
                .unwrap();
            h.update::<ThemeSettings>(|t| t.hue_dynamic = true)
                .await
                .unwrap();
        });
        let size = (920., 1200.);
        let mut ui = crate::test_app_with_runtime("appearance", size, runtime)
            .headless_runtime(size, rune::Env::default());
        ui.set_wall_time(std::time::UNIX_EPOCH);
        ui.set_system_reduced_motion(system_reduced);
        ui.frame(0.);
        ui.frame(0.);
        (root, ui)
    }

    #[test]
    fn one_wall_clock_rotates_the_appearance_then_disarms_on_a_live_fixed_palette() {
        let (_root, mut ui) = dynamic_appearance(false);
        let original = painted(&ui, "appearance-save");
        assert_eq!(ui.next_wake(), Some(Duration::from_secs(1)));
        ui.frame(0.25);
        ui.update(|s, _| s.navigate(Screen::Settings));
        ui.frame(0.);
        assert_eq!(painted(&ui, "general-save"), original);
        ui.key(KeyEvent::from(Key::BrowserBack));
        ui.frame(0.);
        assert_eq!(painted(&ui, "appearance-save"), original);
        assert_eq!(ui.next_wake(), Some(Duration::from_millis(750)));
        ui.advance_wall_time(Duration::from_secs(899));
        ui.frame(0.75);
        assert_ne!(painted(&ui, "appearance-save"), original);
        assert_eq!(ui.state.color_sample, Some(900_000));
        let h = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(h.update::<ThemeSettings>(|v| v.hue_dynamic = false))
            .unwrap();
        until(&mut ui, |s| {
            !s.theme_settings.hue_dynamic && s.color_sample.is_none()
        });
        assert_eq!(painted(&ui, "appearance-save"), original);
        assert_eq!(ui.next_wake(), None);
        ui.frame(5.);
        assert_eq!(painted(&ui, "appearance-save"), original);
        assert!(ui.state.color_sample.is_none());
    }

    #[test]
    fn live_reduce_motion_stops_and_restarts_dynamic_color() {
        let (_root, mut ui) = dynamic_appearance(true);
        let original = painted(&ui, "appearance-save");
        assert!(ui.reduced_motion());
        ui.frame(3.);
        assert_eq!(ui.next_wake(), None);
        assert_eq!(ui.state.color_sample, None);
        ui.set_system_reduced_motion(false);
        ui.frame(0.);
        ui.frame(0.);
        assert_eq!(ui.state.color_sample, Some(3000));
        ui.frame(1.);
        assert_eq!(ui.state.color_sample, Some(4000));
        assert_ne!(painted(&ui, "appearance-save"), original);
        ui.set_system_reduced_motion(true);
        ui.frame(0.);
        ui.frame(0.);
        ui.update(|s, _| s.navigate(Screen::Settings));
        ui.frame(0.);
        ui.key(KeyEvent::from(Key::BrowserBack));
        ui.frame(3.);
        assert_eq!(ui.state.color_sample, None);
        assert_eq!(ui.next_wake(), None);
        assert_eq!(painted(&ui, "appearance-save"), original);
    }

    #[test]
    fn a_clock_correction_replaces_the_pending_color_deadline_without_an_early_tick() {
        let (_root, mut ui) = dynamic_appearance(false);
        let original = painted(&ui, "appearance-save");
        assert_eq!(ui.next_wake(), Some(Duration::from_secs(1)));
        // A one-second clock correction moves the scheduled wall deadline
        // from one to two seconds away without changing the saved palette.
        ui.set_wall_time(std::time::UNIX_EPOCH - Duration::from_secs(1));
        ui.notify_clock_change(rune::ClockChangeKind::SystemClockAdjusted);
        assert_eq!(ui.next_wake(), Some(Duration::from_secs(2)));
        ui.frame(1.);
        assert_eq!(painted(&ui, "appearance-save"), original);
        assert_eq!(ui.state.color_sample, Some(0));
        ui.frame(1.);
        assert_eq!(ui.state.color_sample, Some(1000));
        assert_ne!(painted(&ui, "appearance-save"), original);
        assert_eq!(ui.next_wake(), Some(Duration::from_secs(1)));
    }

    #[test]
    fn quitting_disarms_color_and_rejects_late_preferences_and_events() {
        let (_root, mut ui) = dynamic_appearance(false);
        ui.frame(1.);
        let last = ui.state.color_sample;
        assert_eq!(last, Some(1000));
        let h = ui.state.runtime_handle().unwrap();
        let late = ui.state.executor.block_on(async {
            h.update::<GeneralSettings>(|g| g.disable_transitions = true)
                .await
                .unwrap();
            h.update::<ThemeSettings>(|t| t.dark = false).await.unwrap();
            Snapshot::load(&h, Reload::ALL, false).await
        });
        ui.request_quit(rune::QuitReason::User);
        ui.update(|s, _| s.finish_reload(Reload::ALL, late));
        until(&mut ui, |s| s.phase == Phase::Closed);
        assert!(!ui.state.reduce_motion && ui.state.theme.dark);
        assert!(ui.find("appearance-page").is_none());
        ui.frame(3.);
        assert_eq!(ui.state.color_sample, last);
        assert_eq!(ui.next_wake(), None);
        assert!(ui.state.runtime_handle().is_none());
        assert!(
            ui.state
                .executor
                .block_on(h.settings::<GeneralSettings>())
                .is_err()
        );
    }

    #[test]
    fn malformed_general_uses_system_and_reduced_motion_and_quit_rejects_a_late_repair() {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Runtime::open(paths.clone()).unwrap();
        let rows = anima_store::SettingsRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        rows.set(GeneralSettings::KEY, &serde_json::json!([]))
            .unwrap();
        let size = (960., 1300.);
        let mut ui = crate::test_app_with_runtime("settings", size, profile)
            .headless_runtime(size, rune::Env::default());
        ui.frame(0.);
        let assert_defaults = |ui: &rune::Runtime<State>| {
            assert!(ui.reduced_motion());
            assert!(
                ui.accessibility_json()
                    .to_string()
                    .contains("Using system default. Interface: English only.")
            );
            assert!(ui.find("general-load-error").is_some());
        };
        assert_defaults(&ui);
        rows.set(
            GeneralSettings::KEY,
            &serde_json::json!({"language":false,"disableTransitions":"false"}),
        )
        .unwrap();
        ui.update(|s, _| s.apply_events(vec![changed(GeneralSettings::KEY)]));
        until(&mut ui, |s| !s.refresh_busy);
        assert_defaults(&ui);
        rows.set(
            GeneralSettings::KEY,
            &serde_json::json!({"language":"ja","disableTransitions":false}),
        )
        .unwrap();
        let h = ui.state.runtime_handle().unwrap();
        let request = Reload {
            general: true,
            ..Reload::default()
        };
        let late = ui
            .state
            .executor
            .block_on(Snapshot::load(&h, request, false));
        ui.request_quit(rune::QuitReason::User);
        ui.update(|s, _| {
            s.finish_reload(request, late);
            s.apply_events(vec![changed(GeneralSettings::KEY)]);
        });
        until(&mut ui, |s| s.phase == Phase::Closed);
        assert!(ui.state.reduce_motion && settings::preferences_unavailable(&ui.state));
        assert!(!ui.state.refresh_busy && !ui.state.refresh_again.pending());
        assert!(ui.find("settings-page").is_none());
    }

    #[test]
    fn navigation_replaces_pages_immediately_in_both_motion_modes() {
        let size = (900., 900.);
        let mut ui = crate::test_app("settings", size).headless_runtime(size, rune::Env::default());
        let h = ui.state.runtime_handle().unwrap();
        let assert_page = |ui: &rune::Runtime<State>, page: &str, previous: &str| {
            let elements = ui.elements();
            // Rune can retain a removed node until unmount. It must already
            // be inert and unable to paint any part of the previous page.
            for old in elements
                .iter()
                .filter(|e| e.key.as_deref() == Some(previous))
            {
                assert!(
                    old.exiting
                        && old.inert
                        && (old.opacity * old.layer_opacity == 0.
                            || old.visible[2] == 0.
                            || old.visible[3] == 0.),
                    "stale {previous}: {old:?}"
                );
            }
            let el = elements
                .iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(page))
                .unwrap();
            assert!(!el.moving && !el.inert && !el.flying);
            assert_eq!(el.rect, el.target);
            assert_eq!(el.opacity, 1.);
            assert_eq!(el.layer_opacity, 1.);
            assert_eq!(el.scale, 1.);
            assert!(el.visible[2] > 0. && el.visible[3] > 0.);
        };
        for reduced in [true, false] {
            ui.state
                .executor
                .block_on(h.update::<GeneralSettings>(move |g| g.disable_transitions = reduced))
                .unwrap();
            until(&mut ui, |s| s.reduce_motion == reduced);
            assert_eq!(ui.reduced_motion(), reduced);
            let route = "settings-route-area-appearance";
            ui.update(|_, tx| {
                tx.scroll_into_view(route);
                tx.focus(route, true);
            });
            ui.frame(0.);
            assert_eq!(ui.presented_focus_key(), Some(route));
            let start = ui.clock();
            ui.key(KeyEvent::from(Key::Enter));
            ui.frame(0.);
            assert_page(&ui, "appearance-page", "settings-page");
            ui.key(KeyEvent::from(Key::BrowserBack));
            ui.frame(0.);
            assert_page(&ui, "settings-page", "appearance-page");
            assert_eq!(ui.clock(), start);
        }
    }

    #[test]
    fn stale_cancel_rejection_survives_keep_editing() {
        use anima_runtime::downloads::{DownloadState, ModelId, ModelSnapshot};

        let size = (600., 920.);
        let mut ui =
            crate::test_app("local-inference", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| s.studio_ready("local-inference"));
        // A delayed progress observation belongs to no current transfer. The
        // real runtime can only reject Cancel; it never admits a download.
        ui.update(|s, tx| {
            s.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Whisper,
                revision: u64::MAX,
                verified: false,
                state: DownloadState::Downloading { received: 1 },
            });
            tx.scroll_center_in_instant("settings-stage-scroll", "model-whisper-cancel");
        });
        ui.frame(0.);
        ui.click("model-whisper-cancel");
        // The release has run, but no frame has delivered its worker receipt.
        // Run the same recovery boundary as a failed quit, retiring editor reads.
        ui.state.keep_editing();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            if ui.elements().iter().any(|el| {
                !el.exiting
                    && el.key.as_deref() == Some("model-whisper-error")
                    && el
                        .text
                        .as_deref()
                        .is_some_and(|text| text.contains("The download changed."))
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "{}", ui.accessibility_json());
            std::thread::yield_now();
        }
        assert!(ui.find("model-whisper-cancel").is_some());
    }

    #[test]
    fn closing_during_boot_cannot_install_a_late_profile() {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let size = (450., 600.);
        let app = crate::preview_app(root.path().to_owned()).unwrap();
        let handle = app.handle();
        let mut ui = app.headless_runtime_with_on_ready(size, rune::Env::default());
        ui.frame(0.);
        assert!(ui.find("opening-profile").is_some());
        // Deliver a real, already-read snapshot behind the queued on_ready.
        // Quit wins even though neither callback has reached the view yet.
        let profile = Runtime::open(paths.clone()).unwrap();
        let events = profile.handle().subscribe();
        let snapshot = ui
            .state
            .executor
            .block_on(Snapshot::read(&profile.handle()))
            .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        handle.update(move |s, _| {
            s.opened(Ok((profile, events, snapshot)));
            sent.send(()).unwrap();
        });
        ui.request_quit(rune::QuitReason::User);
        assert!(received.try_recv().is_err());
        ui.frame(0.);
        received
            .try_recv()
            .expect("queued startup result was not delivered");
        assert!(ui.state.phase == Phase::Closed);
        assert!(ui.state.primary.is_none() && ui.state.owner.is_none());
        assert!(ui.find("setup-root").is_none() && ui.find("stage-chat").is_none());
        let reopened = Runtime::open(paths).unwrap();
        ui.state.executor.block_on(async {
            let h = reopened.handle();
            assert!(
                h.saved_settings::<OnboardingSettings>()
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(h.cards().await.unwrap().is_empty());
            reopened.shutdown().await.unwrap();
        });
    }

    #[test]
    fn resync_rejects_replays_and_denied_writes_keep_the_draft_and_general_edit() {
        let size = (960., 1200.);
        let mut ui = crate::test_app("floating", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        let wait_for = |ui: &mut rune::Runtime<State>, key: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                ui.frame(1. / 60.);
                if ui.find(key).is_some() {
                    break;
                }
                assert!(Instant::now() < deadline, "missing {key}");
                std::thread::yield_now();
            }
        };
        wait_for(&mut ui, "chat-empty");
        let session = ui.state.session_id.clone();
        let character = ui.state.chat_card_id.clone();
        let receive = |ui: &mut rune::Runtime<State>, revision, text: &str, outcome| {
            ui.update(|s, _| {
                chat::seed_turn(
                    s,
                    TurnSnapshot {
                        session_id: session.clone(),
                        message_id: "msg-dedup-1".into(),
                        character_id: character.clone(),
                        text: text.into(),
                        revision,
                        outcome,
                    },
                )
            });
            ui.frame(1. / 60.);
        };
        receive(&mut ui, 100, "Alpha ", None);
        wait_for(&mut ui, "message-msg-dedup-1");
        assert!(ui.find("stop").is_some());
        receive(&mut ui, 100, "Alpha Alpha", None);
        receive(&mut ui, 99, "STALE", None);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Alpha") && !tree.contains("Alpha Alpha") && !tree.contains("STALE"));
        ui.update(|s, _| s.apply_events(vec![AppEvent::CoreResyncRequired]));
        until(&mut ui, |s| !s.refresh_busy);
        receive(&mut ui, 100, "Alpha Alpha", None);
        assert!(!ui.accessibility_json().to_string().contains("Alpha Alpha"));
        receive(&mut ui, 101, "Alpha Omega.", Some(TurnOutcome::Complete));
        receive(&mut ui, 102, "DUPLICATE-AFTER-FINAL", None);
        // Markdown exposes both a semantic label and its text. Count the
        // mounted message body and its visible prose, not JSON occurrences.
        let nodes = ui.elements();
        let mut bodies = nodes.iter().filter(|node| {
            !node.exiting && !node.flying && node.key.as_deref() == Some("message-content")
        });
        let body = bodies.next().expect("missing terminal reply");
        assert!(bodies.next().is_none(), "replay mounted a second message");
        let mut prose = nodes.iter().filter(|node| {
            !node.exiting
                && !node.flying
                && node
                    .path
                    .strip_prefix(&body.path)
                    .is_some_and(|p| p.starts_with('/'))
                && node.text.as_ref().is_some_and(|text| !text.is_empty())
        });
        let line = prose.next().expect("empty terminal reply");
        assert_eq!(line.text.as_deref(), Some("Alpha Omega."));
        assert!(
            !line.text_cut && line.visible[2] > 0. && line.visible[3] > 0. && line.opacity > 0.
        );
        assert!(prose.next().is_none(), "replay appended text to the reply");
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("DUPLICATE-AFTER-FINAL")
        );
        assert!(ui.find("send").is_some() && ui.find("stop").is_none());

        // Reject only the two attempted mutations, leaving profile reads and
        // draft storage intact. There is no remote allow-actions switch.
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_send BEFORE INSERT ON messages WHEN NEW.role = 'user'
             BEGIN SELECT RAISE(ABORT, 'private admission denial'); END;
             CREATE TRIGGER refuse_preferences BEFORE INSERT ON settings WHEN NEW.key = 'settings/general'
             BEGIN SELECT RAISE(ABORT, 'private preference denial'); END;",
        ).unwrap();
        let h = ui.state.runtime_handle().unwrap();
        let text = "Blocked while read-only";
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text(text.into())));
        ui.frame(1. / 60.);
        ui.click("send");
        wait_for(&mut ui, "chat-draft-error");
        let tree = ui.accessibility_json().to_string();
        assert!(
            tree.contains("Your message was not sent.")
                && !tree.contains("private admission denial")
        );
        assert_eq!(
            chat::persist(&ui.state),
            Some((session.clone(), text.into()))
        );
        assert!(ui.find("send").is_some() && ui.find("stop").is_none());
        assert!(
            ui.state
                .executor
                .block_on(h.history(&session))
                .unwrap()
                .is_empty()
        );
        let motion = |s: &State| {
            s.executor
                .block_on(h.settings::<GeneralSettings>())
                .unwrap()
                .disable_transitions
        };
        let initial = motion(&ui.state);
        ui.update(|s, _| s.navigate(Screen::Settings));
        let press = |ui: &mut rune::Runtime<State>, key: &str| {
            ui.update(|_, tx| tx.scroll_into_view(key));
            ui.frame(0.);
            ui.click(key);
        };
        wait_for(&mut ui, "general-reduce-motion");
        press(&mut ui, "general-reduce-motion");
        press(&mut ui, "general-save");
        wait_for(&mut ui, "general-error");
        assert!(ui.find("general-saved").is_none());
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("private preference denial")
        );
        assert_eq!(motion(&ui.state), initial);
        db.execute_batch("DROP TRIGGER refuse_preferences").unwrap();
        press(&mut ui, "general-save");
        wait_for(&mut ui, "general-saved");
        assert!(ui.find("general-error").is_none());
        assert_eq!(motion(&ui.state), !initial);
        ui.update(|s, _| s.back());
        wait_for(&mut ui, "composer");
        assert_eq!(chat::persist(&ui.state), Some((session, text.into())));
    }

    #[test]
    fn quit_waits_for_provider_save_after_general_is_rejected() {
        let size = (960., 1200.);
        let mut ui = crate::test_app("settings", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        let h = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(h.save_provider(anima_runtime::providers::ProviderEdit {
                id: "openai".into(),
                instance_id: "work".into(),
                label: "Work".into(),
                model: "work-model".into(),
                enabled: false,
                ..Default::default()
            }))
            .unwrap();
        until(&mut ui, |s| !providers::accounts(s).is_empty());
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_general BEFORE INSERT ON settings WHEN NEW.key = 'settings/general'
             BEGIN SELECT RAISE(ABORT, 'private preference denial'); END;",
        )
        .unwrap();
        let press = |ui: &mut rune::Runtime<State>, key: &str| {
            ui.update(|_, tx| tx.scroll_into_view(key));
            ui.frame(0.);
            ui.click(key);
        };
        // Each real submission gets its own parked worker. Release General first,
        // without relying on SQLite lock acquisition order or callback timing.
        let submit = |ui: &mut rune::Runtime<State>, key: &str| {
            let worker = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let active = std::mem::replace(&mut ui.state.executor, worker.handle().clone());
            press(ui, key);
            ui.state.executor = active;
            worker
        };
        press(&mut ui, "general-reduce-motion");
        let general = submit(&mut ui, "general-save");
        press(&mut ui, "settings-route-area-providers");
        press(&mut ui, "provider-edit-openai:work");
        press(&mut ui, "provider-enabled");
        let account = submit(&mut ui, "provider-save");
        assert!(ui.find("provider-saving").is_some());
        ui.request_quit(rune::QuitReason::User);
        until(&mut ui, |s| {
            general.block_on(tokio::task::yield_now());
            !settings::saving_preferences(s)
        });
        ui.frame(1. / 60.);
        assert!(
            ui.elements().iter().any(|row| {
                !row.exiting && row.text.as_deref() == Some("Saving your changes…")
            })
        );
        assert!(!ui.state.executor.block_on(h.providers()).unwrap()[0].enabled);
        until(&mut ui, |s| {
            account.block_on(tokio::task::yield_now());
            s.interactive()
                && providers::accounts(s).iter().any(|row| row.enabled)
                && matches!(
                    s.providers.account_status,
                    providers::AccountStatus::Ready { enabled: 1, .. }
                )
        });
        assert!(ui.find("general-error").is_some());
        assert!(ui.find_by_role("status", "Providers: 1 enabled").is_ok());
        assert!(ui.state.executor.block_on(h.providers()).unwrap()[0].enabled);
        press(&mut ui, "settings-route-area-providers");
        press(&mut ui, "provider-edit-openai:work");
        assert!(ui.find_by_role("button", "Account enabled").is_ok());
    }

    #[test]
    fn quit_after_voice_back_keeps_a_rejected_profile_edit_and_drains_its_retry() {
        let size = (450., 600.);
        let mut ui = crate::test_app("voice-profiles", size)
            .headless_runtime(size, rune::Env::new(true, 1.));
        until(&mut ui, |s| s.studio_ready("voice-profiles"));
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let press = |ui: &mut rune::Runtime<State>, key: &str| {
            ui.update(|_, tx| tx.scroll_into_view(key));
            ui.frame(0.);
            ui.click(key);
        };
        ui.click("voice-back");
        press(&mut ui, "voice-tab-listening");
        press(&mut ui, "voice-listen");
        press(&mut ui, "voice-tab-profiles");
        press(&mut ui, "voice-profile-edit-cafe");
        press(&mut ui, "voice-profile-ust");
        db.execute_batch(
            "CREATE TRIGGER reject_voice BEFORE UPDATE ON settings WHEN NEW.key = 'settings/speech'
             BEGIN SELECT RAISE(ABORT, 'private voice diagnostic'); END;",
        )
        .unwrap();
        press(&mut ui, "voice-profile-save");
        until(&mut ui, |s| {
            s.studio_ready("voice-profiles") && voice::profile_failed(s)
        });
        assert!(ui.find("voice-mic-consent").is_some());
        // The failure is already visible: Quit must stop audio even though it
        // stays on this same editor without entering the drain or leaving Voice.
        ui.request_quit(rune::QuitReason::User);
        ui.frame(0.);
        assert!(ui.find("voice-mic-consent").is_none());
        assert!(ui.find("voice-profile-error").is_some());

        // Hold the actual SQLite writer through Back and Quit. No callback can
        // report either outcome until we release the transaction.
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        press(&mut ui, "voice-profile-save");
        ui.click("voice-back");
        assert_eq!(ui.state.screen, Screen::Stage);
        ui.request_quit(rune::QuitReason::User);
        ui.frame(0.);
        assert!(
            ui.state.runtime_handle().is_some(),
            "abandoned a hidden profile save"
        );
        db.execute_batch("COMMIT").unwrap();
        until(&mut ui, |s| {
            s.interactive() && s.studio_ready("voice-profiles") && voice::profile_failed(s)
        });
        assert!(ui.find("voice-profile-error").is_some());
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("private voice diagnostic")
        );
        ui.request_quit(rune::QuitReason::User);
        ui.frame(0.);
        assert!(ui.find("voice-profile-error").is_some());
        assert!(matches!(
            Runtime::open(paths.clone()),
            Err(OpenError::InUse)
        ));

        db.execute_batch("DROP TRIGGER reject_voice; BEGIN IMMEDIATE;")
            .unwrap();
        press(&mut ui, "voice-profile-save");
        ui.request_quit(rune::QuitReason::User);
        ui.frame(0.);
        assert!(
            ui.state.runtime_handle().is_some(),
            "abandoned a confirmed retry"
        );
        db.execute_batch("COMMIT").unwrap();
        drop(db);
        until(&mut ui, |s| s.phase == Phase::Closed);
        let reopened = Runtime::open(paths).unwrap();
        ui.state.executor.block_on(async {
            let saved = reopened.handle().voice_profiles().await.unwrap();
            assert_eq!(saved.selected_id.as_deref(), Some("cafe"));
            let cafe = saved.profiles.iter().find(|p| p.id == "cafe").unwrap();
            assert!(!cafe.ust.enabled, "the retry discarded the original toggle");
            assert_eq!(cafe.ust.tilde_replacement.as_deref(), Some("meow"));
            reopened.shutdown().await.unwrap();
        });
    }

    // Dropping a host instead of asking it to quit must not run a final flush.
    // Observe ownership release before reopening the same disposable profile.
    fn reopen_after_drop(paths: ProfilePaths) -> Runtime {
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(paths.data.join("anima.lock"))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    assert!(Instant::now() < deadline, "profile still owned");
                    std::thread::yield_now();
                }
                Err(error) => panic!("profile lock: {error}"),
            }
        }
        drop(lock);
        Runtime::open(paths).unwrap()
    }

    #[test]
    fn contacts_reopen_only_resumes_the_unscoped_draft_explicitly_on_the_stage_contact() {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let h = profile.handle();
        let (stage, saved, active) = crate::executor().unwrap().block_on(async {
            h.skip_onboarding().await.unwrap();
            let stage = h
                .create_card("Mira", r#"{"name":"Mira"}"#.into())
                .await
                .unwrap();
            let other = h
                .create_card("June", r#"{"name":"June"}"#.into())
                .await
                .unwrap();
            let speaker = stage.id.clone();
            h.update::<CardsSettings>(move |s| s.active_card_id = speaker)
                .await
                .unwrap();
            let saved = h
                .create_session_with_metadata(
                    "Mira's chat",
                    serde_json::json!({"characterId":stage.id}),
                )
                .await
                .unwrap();
            let active = h
                .create_session_with_metadata(
                    "June's chat",
                    serde_json::json!({"characterId":other.id}),
                )
                .await
                .unwrap();
            h.activate_session(Some(&active.id)).await.unwrap();
            h.set_draft("", "Unsent before choosing a conversation".into())
                .await
                .unwrap();
            h.set_draft(&saved.id, "Saved with Mira".into())
                .await
                .unwrap();
            h.set_draft(&active.id, "Saved with June".into())
                .await
                .unwrap();
            h.flush_drafts().await.unwrap();
            (stage.id, saved.id, active.id)
        });
        drop(h);
        drop(profile);
        let size = (390., 844.);
        let mut ui = crate::test_app_with_runtime("phone", size, reopen_after_drop(paths))
            .headless_runtime(size, rune::Env::new(true, 1.));
        until(&mut ui, |s| s.chat.automatic_speech().is_some());
        assert_eq!(ui.state.session_id, active);
        assert_eq!(ui.state.chat.input.text, "Saved with June");
        ui.click("mobile-contacts-open");
        ui.frame(0.);
        assert!(ui.find(&format!("mobile-session-{active}")).is_some());
        assert!(ui.find("mobile-resume-draft").is_none());
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("Unsent before")
        );
        ui.click(&format!("mobile-contact-{stage}"));
        until(&mut ui, |s| {
            s.session_id == saved && s.chat.automatic_speech().is_some()
        });
        assert_eq!(ui.state.chat.input.text, "Saved with Mira");
        ui.click("mobile-contacts-open");
        ui.frame(0.);
        assert!(ui.find("mobile-resume-draft").is_some());
        ui.click("mobile-resume-draft");
        until(&mut ui, |s| {
            s.session_id.is_empty() && s.chat.automatic_speech().is_some()
        });
        assert_eq!(ui.state.chat_card_id, stage);
        assert_eq!(
            ui.state.chat.input.text,
            "Unsent before choosing a conversation"
        );
    }

    #[test]
    fn background_drain_persists_the_latest_edit_without_a_frame_or_quit() {
        let size = (980., 760.);
        for latest in ["Updated while saving\n  final line  ", ""] {
            let mut ui =
                crate::test_app("legacy", size).headless_runtime(size, rune::Env::default());
            until(&mut ui, |s| {
                s.chat.automatic_speech().is_some() && !chat::pending_saves(s)
            });
            let root = ui.state.temp.take().unwrap();
            let paths = ProfilePaths::preview(root.path()).unwrap();
            let session = ui.state.session_id.clone();
            let handle = ui.state.runtime_handle().unwrap();
            ui.state.executor.block_on(async {
                handle.set_draft("", "Unrelated".into()).await.unwrap();
                handle.set_draft(&session, "Original".into()).await.unwrap();
                handle.flush_drafts().await.unwrap();
            });

            // Hold the profile write gate until the first edit has left the
            // UI queue and its worker is waiting on a real runtime write.
            let (entered, ready) = std::sync::mpsc::channel();
            let (release, resume) = std::sync::mpsc::channel();
            let writer = ui.state.executor.spawn(async move {
                handle
                    .update::<ChatSettings>(move |_| {
                        entered.send(()).unwrap();
                        resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    })
                    .await
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            let idle = Arc::new(tokio::sync::Notify::new());
            let parked = idle.clone();
            let gate = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .on_thread_park(move || parked.notify_one())
                .build()
                .unwrap();
            ui.state.executor = gate.handle().clone();
            ui.state.chat.input.replace_text("Earlier edit");
            chat::poll(&mut ui.state);
            gate.block_on(idle.notified());
            assert!(chat::pending_saves(&ui.state));
            ui.state.chat.input.replace_text(latest);
            ui.state.visible(false);
            // Only the service worker runs now: no Rune callback, frame or Quit.
            release.send(()).unwrap();
            gate.block_on(async {
                writer.await.unwrap().unwrap();
                tokio::time::timeout(Duration::from_secs(5), async {
                    while chat::pending_saves(&ui.state) {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("hidden draft needed a UI callback");
            });
            let saved: serde_json::Value = serde_json::from_slice(
                &std::fs::read(paths.support.join("composer_drafts.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(saved["drafts"][""], "Unrelated");
            assert_eq!(
                saved["drafts"][&session].as_str(),
                (!latest.is_empty()).then_some(latest)
            );

            drop(ui);
            drop(gate);
            let reopened = reopen_after_drop(paths);
            let mut ui = crate::test_app_with_runtime("legacy", size, reopened)
                .headless_runtime(size, rune::Env::default());
            until(&mut ui, |s| {
                s.chat.automatic_speech().is_some() && chat::persist(s).is_some()
            });
            assert_eq!(ui.state.session_id, session);
            assert_eq!(ui.state.chat.input.text, latest);
            let handle = ui.state.runtime_handle().unwrap();
            assert!(
                ui.state
                    .executor
                    .block_on(handle.history(&session))
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn background_flush_failure_keeps_the_composer_and_retries_the_newest_text() {
        let size = (980., 760.);
        let mut ui = crate::test_app("legacy", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| {
            s.chat.automatic_speech().is_some() && !chat::pending_saves(s)
        });
        let root = ui.state.temp.take().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let file = paths.support.join("composer_drafts.json");
        std::fs::create_dir(&file).unwrap();
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("Keep this".into())));
        // Rune queues key events, but visibility changes call the handler
        // synchronously. Hide after the editor accepts the text, not before.
        ui.frame(0.);
        assert_eq!(ui.state.chat.input.text, "Keep this");
        ui.set_live_visible(false);
        until(&mut ui, |s| !chat::pending_saves(s));
        assert!(ui.state.chat.draft_save_error().is_some());
        ui.set_live_visible(true);
        until(&mut ui, |s| {
            !s.refresh_busy && s.chat.automatic_speech().is_some()
        });
        assert_eq!(ui.state.chat.input.text, "Keep this");
        assert!(ui.find("chat-error").is_some());
        assert!(ui.find("chat-retry").is_some());
        ui.state
            .chat
            .input
            .replace_text("Keep the revision instead");
        ui.frame(0.);
        ui.update(|s, _| {
            s.navigate(Screen::Settings);
            s.notice = Some("Another notice".into());
        });
        ui.frame(0.);
        assert!(ui.find("app-notice").is_some());
        assert!(ui.find("draft-save-error").is_some());
        ui.update(|s, _| s.navigate(Screen::Stage));
        ui.frame(0.);
        assert!(ui.find("draft-save-error").is_some());
        std::fs::remove_dir(&file).unwrap();
        ui.click("retry-draft-save");
        until(&mut ui, |s| !chat::pending_saves(s));
        assert!(ui.find("draft-save-error").is_none());
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let session = ui.state.session_id.clone();
        assert_eq!(saved["drafts"][&session], "Keep the revision instead");
        drop(ui);
        let mut ui = crate::test_app_with_runtime("legacy", size, reopen_after_drop(paths))
            .headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| s.chat.automatic_speech().is_some());
        assert_eq!(ui.state.session_id, session);
        assert_eq!(ui.state.chat.input.text, "Keep the revision instead");
    }

    #[test]
    fn closing_a_detach_candidate_during_save_restores_the_attached_draft_and_last_close() {
        let size = (970., 640.);
        let mut ui = crate::test_app("floating", size)
            .headless_runtime_with_on_ready(size, rune::Env::default());
        until(&mut ui, |s| s.primary.is_some());
        let paths = ProfilePaths::preview(ui.state.temp.as_ref().unwrap().path()).unwrap();
        let session = ui.state.session_id.clone();
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("Still attached".into())));
        ui.frame(1. / 60.);
        ui.click("chat-style");
        ui.frame(1. / 60.);
        ui.click("chat-placement");
        ui.frame(1. / 60.);
        assert!(ui.shared_window_keys().contains(&"conversation"));
        // Rune headless doesn't issue native first-frame readiness. Enter the
        // real post-readiness save step, then close before pumping its result.
        ui.update(|s, _| {
            let change = s.changing.take().unwrap();
            s.save_window(change);
        });
        assert!(ui.request_close_window("conversation"));
        until(&mut ui, |s| s.changing.is_none());
        ui.click("chat-style-close");
        ui.frame(1. / 60.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Still attached")
        );
        ui.request_close();
        until(&mut ui, |s| s.phase == Phase::Closed);
        let reopened = Runtime::open(paths).unwrap();
        let h = reopened.handle();
        ui.state.executor.block_on(async {
            assert_eq!(
                h.settings::<ChatWindowSettings>().await.unwrap().placement,
                ChatWindowPlacement::Attached
            );
            assert_eq!(h.draft(&session).await.unwrap(), "Still attached");
            reopened.shutdown().await.unwrap();
        });
    }

    #[test]
    fn folded_stage_rebinds_sessions_and_never_relabels_an_unscoped_reply() {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("caption-stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| s.studio_ready("caption-stage"));
        let handle = ui.state.runtime_handle().unwrap();
        let first = ui.state.chat.caption_turn().unwrap().clone();
        let (second, other) = ui.state.executor.block_on(async {
            let session = handle.create_session("Unscoped").await.unwrap();
            let card = handle
                .create_card("June", r#"{"name":"June"}"#.into())
                .await
                .unwrap();
            (session, card.id)
        });
        let id = second.id.clone();
        let actor = first.character_id.clone();
        let partial = TurnSnapshot {
            session_id: id.clone(),
            message_id: "second".into(),
            character_id: actor.clone(),
            text: "Second conversation only.".into(),
            revision: 1,
            outcome: None,
        };
        ui.update(|s, _| {
            s.open_created_session(second);
            s.navigate(Screen::Stage);
            assert!(!stage::captions::showing(s));
            chat::seed_turn(s, partial.clone());
            chat::seed_turn(
                s,
                TurnSnapshot {
                    message_id: "foreign".into(),
                    text: "Late first reply".into(),
                    ..first
                },
            );
        });
        ui.frame(0.);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Second conversation only."));
        assert!(!tree.contains("Late first reply") && !tree.contains("Good night!"));
        let select =
            |card: String| handle.update::<CardsSettings>(move |c| c.active_card_id = card);
        ui.state.executor.block_on(select(other.clone())).unwrap();
        until(&mut ui, |s| s.card_id == other && s.chat_card_id == other);
        assert!(ui.find("stage-captions").is_none());
        ui.update(|s, _| {
            chat::seed_turn(
                s,
                TurnSnapshot {
                    revision: 2,
                    outcome: Some(TurnOutcome::Complete),
                    ..partial
                },
            );
            s.visible(false);
            s.visible(true);
        });
        until(&mut ui, |s| {
            !s.refresh_busy && stage::capture_ready(s, "stage")
        });
        assert!(ui.find("stage-captions").is_none());
        ui.state.executor.block_on(select(actor.clone())).unwrap();
        until(&mut ui, |s| {
            s.card_id == actor && stage::captions::showing(s)
        });
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Second conversation only.")
        );
        // Retagging changes the speaker without deleting or replacing history.
        ui.state
            .executor
            .block_on(handle.set_session_character(&id, &other))
            .unwrap();
        until(&mut ui, |s| s.chat_card_id == other);
        assert!(ui.find("stage-captions").is_none());
        ui.state.executor.block_on(select(other.clone())).unwrap();
        until(&mut ui, |s| {
            s.card_id == other && stage::capture_ready(s, "stage")
        });
        assert!(ui.find("stage-captions").is_none());
        assert_eq!(ui.state.chat.caption_turn().unwrap().character_id, actor);
    }

    #[test]
    fn reply_poses_follow_consumption_and_retire_with_their_ticket() {
        let size = (450., 600.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        pause_delivery(&mut ui);
        let s = &mut ui.state;
        let handle = s.runtime_handle().unwrap();
        let reply = s
            .executor
            .block_on(handle.send(request(&s.session_id, "A quiet word")))
            .unwrap();
        s.spoken_message = Some(reply.message_id);
        let playing = |s: &mut State| {
            let (sender, progress) = watch::channel((0, 0, MouthPose::default(), 0));
            let (cancel, cancelled) = std::sync::mpsc::channel();
            s.speech = Some(ReplySpeech::Playing {
                route: handle.voice_route().unwrap(),
                cancel: Box::new(move || cancel.send(()).unwrap()),
                progress,
                mode: CaptionMode::Off,
                position: None,
            });
            (sender, cancelled)
        };
        let a = MouthPose {
            level: 0.6,
            vowels: Some([0.6, 0., 0., 0., 0.]),
        };
        let i = MouthPose {
            level: 0.6,
            vowels: Some([0., 0.6, 0., 0., 0.]),
        };
        let (first, cancelled) = playing(s);
        let generation = s.speech_generation();
        assert!(!s.poll_speech(false));
        assert_eq!(s.stage.mouth_pose(), MouthPose::default());
        for (sequence, pose) in [(1, a), (2, i)] {
            first.send((0, 0, pose, sequence)).unwrap();
            assert!(s.poll_speech(false));
            assert_eq!(s.stage.mouth_pose(), pose);
        }
        s.retire_speech();
        cancelled.try_recv().unwrap();
        assert_eq!(s.stage.mouth_pose(), MouthPose::default());
        let (second, _cancelled) = playing(s);
        second.send((0, 0, a, 1)).unwrap();
        assert!(s.poll_speech(false));
        first.send_replace((0, 0, i, 3));
        s.speech_finished(generation, Some(VoiceError::Cancelled));
        s.apply_events(vec![AppEvent::Voice(VoiceEvent::Stopped)]);
        assert!(!s.poll_speech(false));
        assert_eq!(s.stage.mouth_pose(), a);
        s.speech_finished(s.speech_generation(), None);
        assert_eq!(s.stage.mouth_pose(), MouthPose::default());

        // The same card resolves back to its stored no-model selection. A live
        // ticket from the replaced skeleton must not drive the new actor.
        s.stage.prepare_spine_test();
        let (old_pose, cancelled) = playing(s);
        old_pose.send((0, 0, a, 1)).unwrap();
        assert!(s.poll_speech(false));
        assert_eq!(s.stage.mouth_pose(), a);
        stage::refresh(s);
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        cancelled.try_recv().unwrap();
        assert!(old_pose.send((0, 0, i, 2)).is_err());
        assert_eq!(ui.state.stage.mouth_pose(), MouthPose::default());
    }

    #[test]
    fn folded_resync_retires_a_prefix_and_reads_the_actual_failed_turn_without_replaying_it() {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("caption-stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| s.studio_ready("caption-stage"));
        let handle = ui.state.runtime_handle().unwrap();
        let id = ui.state.session_id.clone();
        let reply = ui
            .state
            .executor
            .block_on(handle.send(request(&id, "One question")))
            .unwrap();
        let old_generation = ui.state.speech_generation();
        ui.state.apply_events(vec![
            AppEvent::CoreResyncRequired,
            AppEvent::Turn {
                session_id: id.clone(),
                message_id: reply.message_id.clone(),
                revision: 0,
            },
            AppEvent::TurnFinished {
                session_id: id.clone(),
                message_id: reply.message_id.clone(),
                outcome: TurnOutcome::Complete,
            },
        ]);
        assert!(!stage::captions::showing(&ui.state));
        until(&mut ui, |s| {
            s.chat.caption_turn().is_some_and(|turn| {
                turn.message_id == reply.message_id
                    && turn.outcome == Some(TurnOutcome::MissingProvider)
            })
        });
        ui.update(|s, _| {
            s.speech_finished(old_generation, Some(VoiceError::Failed));
            s.apply_events(vec![AppEvent::Voice(VoiceEvent::Level(MouthPose {
                level: 0.8,
                vowels: None,
            }))]);
        });
        ui.frame(0.);
        assert!(ui.find("stage-captions").is_none());
        assert!(ui.find("app-notice").is_none());
        assert_eq!(ui.state.screen, Screen::Stage);
        let rows = ui.state.executor.block_on(handle.history(&id)).unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.content.as_str())
                .collect::<Vec<_>>(),
            ["One question"]
        );
    }

    fn pending_send() -> (
        rune::Runtime<State>,
        tokio::runtime::Runtime,
        broadcast::Receiver<AppEvent>,
        impl FnOnce(),
    ) {
        let size = (970., 640.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        ui.update(|s, _| s.navigate(Screen::Chat));
        until(&mut ui, |s| s.chat.automatic_speech().is_some());
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("Hold this question".into())));
        until(&mut ui, |s| {
            s.chat.input.text == "Hold this question" && !chat::pending_saves(s)
        });
        let writer = ui.state.runtime_handle().unwrap();
        let events = writer.subscribe();
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let timeout = Duration::from_secs(5);
        let write = ui.state.executor.spawn(async move {
            writer
                .update::<ChatSettings>(move |_| {
                    entered.send(()).unwrap();
                    resume.recv_timeout(timeout).unwrap();
                })
                .await
        });
        ready.recv_timeout(timeout).unwrap();
        // Dispatch Send up to its blocking writer. The writer can now commit
        // independently; the receipt cannot run until we drive this executor.
        let idle = Arc::new(tokio::sync::Notify::new());
        let parked = idle.clone();
        let gate = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .on_thread_park(move || parked.notify_one())
            .build()
            .unwrap();
        let active = std::mem::replace(&mut ui.state.executor, gate.handle().clone());
        ui.click("send");
        ui.frame(0.);
        ui.state.executor = active.clone();
        assert!(ui.find("stop").is_some());
        gate.block_on(idle.notified());
        (ui, gate, events, move || {
            release.send(()).unwrap();
            active.block_on(write).unwrap().unwrap();
        })
    }

    #[test]
    fn stop_before_reservation_rejects_cues_and_speech_before_the_submit_receipt() {
        let (mut ui, gate, mut events, release) = pending_send();
        let handle = ui.state.runtime_handle().unwrap();
        let session_id = ui.state.session_id.clone();
        ui.click("stop");
        ui.frame(0.);
        assert!(!ui.state.chat.accepts_effects());
        assert_eq!(handle.current_turn_id(&session_id), None);
        release();
        until(&mut ui, |s| {
            gate.block_on(tokio::task::yield_now());
            s.chat.automatic_speech().is_some()
        });
        assert!(ui.find("chat-stopped").is_some());
        assert!(ui.find("stage-cue").is_none());
        assert!(ui.state.speech.is_none());
        assert_eq!(ui.state.chat.input.text, "Hold this question");
        assert_eq!(handle.current_turn_id(&session_id), None);
        ui.state.executor.block_on(async {
            assert!(handle.history(&session_id).await.unwrap().is_empty());
            assert_eq!(
                handle.draft(&session_id).await.unwrap(),
                "Hold this question"
            );
        });
        loop {
            match events.try_recv() {
                Ok(
                    AppEvent::Turn { .. } | AppEvent::Cue { .. } | AppEvent::TurnFinished { .. },
                ) => {
                    panic!("a cancelled submission produced a turn event")
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(error) => panic!("lost admission events: {error}"),
            }
        }
    }

    #[test]
    fn stop_after_reservation_rejects_cues_and_speech_before_the_submit_receipt() {
        let (mut ui, gate, mut events, release) = pending_send();
        let session_id = ui.state.session_id.clone();
        let handle = ui.state.runtime_handle().unwrap();
        release();
        let message_id = ui.state.executor.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let AppEvent::Turn {
                        session_id: id,
                        message_id,
                        revision: 0,
                    } = events.recv().await.unwrap()
                        && id == session_id
                    {
                        break message_id;
                    }
                }
            })
            .await
            .unwrap()
        });
        ui.state.stage.prepare_spine_test();
        let [motion]: [ActCue; 1] = anima_runtime::events::CueParser::default()
            .feed("<|ACT:motion=Wave#loop|>", true)
            .try_into()
            .unwrap();
        stage::cue(&mut ui.state, motion);
        ui.state.stop_reply_effects(&session_id, "stale");
        ui.state.stop_reply_effects("other", &message_id);
        assert_eq!(ui.state.stage.pending_motion(), (false, 1));
        ui.click("stop");
        ui.frame(0.);
        assert!(!ui.state.chat.accepts_effects());
        let admission = AppEvent::Turn {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
            revision: 0,
        };
        let cue = AppEvent::Cue {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
            ordinal: 1,
            cue: ActCue {
                actor_id: "default".into(),
                kind: CueKind::Motion,
                tag: "unwanted".into(),
                intensity: 1.,
                duration_ms: Some(60_000),
            },
        };
        let finish = AppEvent::TurnFinished {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
            outcome: TurnOutcome::Complete,
        };
        ui.state
            .apply_events(vec![admission.clone(), cue.clone(), finish.clone()]);
        assert!(
            ui.state.speech.is_none(),
            "Stop must not arm deferred speech"
        );
        until(&mut ui, |s| {
            gate.block_on(tokio::task::yield_now());
            s.chat.automatic_speech().is_some()
                && s.chat.caption_turn().is_some_and(|t| {
                    t.message_id == message_id && t.outcome == Some(TurnOutcome::Cancelled)
                })
        });
        assert_eq!(ui.state.stage.pending_motion(), (true, 0));
        ui.update(|s, _| s.apply_events(vec![admission, cue, finish]));
        ui.frame(0.);
        assert!(ui.find("stage-cue").is_none());
        assert!(ui.state.speech.is_none());
        let history = ui
            .state
            .executor
            .block_on(handle.history(&session_id))
            .unwrap();
        assert_eq!(
            history
                .iter()
                .map(|row| row.content.as_str())
                .collect::<Vec<_>>(),
            ["Hold this question"]
        );
    }

    #[test]
    fn only_fresh_cue_occurrences_can_light_the_selected_stage() {
        const FIRE: &str = "<|ACT:vfx=fire|>";
        const MAGIC: &str = "<|ACT:vfx=magic duration_ms=10|>";
        const MOTION: &str = "<|ACT:motion=fire|>";
        const UNKNOWN: &str = "<|ACT:emotion=not-mapped|>";

        fn deliver(ui: &mut rune::Runtime<State>, event: AppEvent) {
            ui.update(move |s, _| s.apply_events(vec![event]));
            ui.frame(0.);
        }

        fn expect(ui: &rune::Runtime<State>, badge: Option<&str>, aura: bool) {
            let elements = ui.elements();
            let node = |key: &str| elements.iter().find(|e| e.key.as_deref() == Some(key));
            let effect = node("stage-vfx-aura");
            assert_eq!(effect.is_some(), aura);
            if let Some(effect) = effect {
                assert!(!effect.exiting && effect.visible[2] > 0. && effect.visible[3] > 0.);
            }
            assert_eq!(node("stage-cue").map(|e| e.text.as_deref().unwrap()), badge);
        }

        let size = (450., 600.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        pause_delivery(&mut ui);
        let handle = ui.state.runtime_handle().unwrap();
        let session = ui.state.session_id.clone();
        // Hold the real terminal notification until all live deliveries for this ID are done.
        let send = |ui: &rune::Runtime<State>, question: &str| {
            let mut events = handle.subscribe();
            ui.state.executor.block_on(async {
                let reply = handle.send(request(&session, question)).await.unwrap();
                tokio::time::timeout(Duration::from_secs(5), async {
                    let mut admission = None;
                    loop {
                        let event = events.recv().await.unwrap();
                        match &event {
                            AppEvent::Turn {
                                message_id,
                                revision: 0,
                                ..
                            } if message_id == &reply.message_id => admission = Some(event),
                            AppEvent::TurnFinished { message_id, .. }
                                if message_id == &reply.message_id =>
                            {
                                break (reply.message_id, admission.unwrap(), event);
                            }
                            _ => {}
                        }
                    }
                })
                .await
                .unwrap()
            })
        };
        let cue = |session: &str, message: &str, ordinal, marker: &str| {
            let [cue]: [ActCue; 1] = anima_runtime::events::CueParser::default()
                .feed(marker, true)
                .try_into()
                .unwrap();
            AppEvent::Cue {
                session_id: session.into(),
                message_id: message.into(),
                ordinal,
                cue,
            }
        };
        let (message, admission, finish) = send(&ui, "Light up");
        let active = |ordinal, marker: &str| cue(&session, &message, ordinal, marker);
        deliver(&mut ui, admission.clone());
        for foreign in [
            active(90, "<|ACT:actor=other emotion=fire|>"),
            cue("other", &message, 91, "<|ACT:emotion=fire|>"),
            cue(&session, "old", 92, "<|ACT:emotion=fire|>"),
        ] {
            deliver(&mut ui, foreign);
            expect(&ui, None, false);
        }
        deliver(&mut ui, active(1, "<|ACT:emotion=fire|>"));
        expect(&ui, Some("VFX · fire"), true);
        deliver(&mut ui, active(2, MOTION));
        expect(&ui, Some("Motion · fire"), false);
        deliver(&mut ui, active(3, UNKNOWN));
        expect(&ui, None, false);
        deliver(&mut ui, active(4, MAGIC));
        expect(&ui, Some("VFX · magic"), true);
        ui.frame(0.009);
        expect(&ui, Some("VFX · magic"), true);
        ui.frame(0.001);
        expect(&ui, None, false);

        deliver(&mut ui, active(4, FIRE));
        expect(&ui, None, false);
        deliver(&mut ui, admission);
        deliver(&mut ui, active(3, FIRE));
        expect(&ui, None, false);
        deliver(&mut ui, active(5, MAGIC));
        expect(&ui, Some("VFX · magic"), true);
        ui.frame(0.010);
        expect(&ui, None, false);
        deliver(&mut ui, finish);
        deliver(&mut ui, active(6, FIRE));
        expect(&ui, None, false);

        let (next, admission, _) = send(&ui, "Again");
        deliver(&mut ui, admission);
        deliver(&mut ui, cue(&session, &next, 1, FIRE));
        expect(&ui, Some("VFX · fire"), true);
        // Even a non-aura cue spends its own occurrence, not the next one.
        for (ordinal, marker, badge) in [(2, MOTION, Some("Motion · fire")), (3, UNKNOWN, None)] {
            deliver(&mut ui, cue(&session, &next, ordinal, marker));
            expect(&ui, badge, false);
            deliver(&mut ui, cue(&session, &next, ordinal, FIRE));
            expect(&ui, badge, false);
        }
    }

    #[test]
    fn a_delayed_same_character_session_or_old_message_cannot_replace_the_selected_cue() {
        let size = (450., 600.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        let first = ui.state.session_id.clone();
        let handle = ui.state.runtime_handle().unwrap();
        let second = ui
            .state
            .executor
            .block_on(handle.create_session_with_metadata(
                "Same character",
                serde_json::json!({"characterId": ui.state.card_id}),
            ))
            .unwrap();
        let selected = second.id.clone();
        ui.update(|s, _| {
            s.open_created_session(second);
            s.navigate(Screen::Stage);
        });
        let current = ui
            .state
            .executor
            .block_on(handle.send(request(&selected, "Wave")))
            .unwrap()
            .message_id;
        let turn = |session: &str, message: &str| AppEvent::Turn {
            session_id: session.into(),
            message_id: message.into(),
            revision: 0,
        };
        let cue = |session: &str, message: &str, ordinal, tag: &str| AppEvent::Cue {
            session_id: session.into(),
            message_id: message.into(),
            ordinal,
            cue: ActCue {
                actor_id: "default".into(),
                kind: CueKind::Motion,
                tag: tag.into(),
                intensity: 0.7,
                duration_ms: Some(60_000),
            },
        };
        ui.update(|s, _| {
            s.apply_events(vec![
                turn(&selected, &current),
                cue(&selected, &current, 1, "wave"),
                turn(&first, "other"),
                cue(&first, "other", 2, "dance"),
                turn(&selected, "previous"),
                cue(&selected, "previous", 3, "nod"),
            ])
        });
        ui.frame(0.);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Motion · wave"), "{tree}");
        assert!(!tree.contains("Motion · dance") && !tree.contains("Motion · nod"));

        until(&mut ui, |s| {
            s.chat
                .caption_turn()
                .is_some_and(|t| t.message_id == current && t.outcome.is_some())
        });
        // A whole admission/effect pair can queue while the companion is
        // hidden. The ID is current at delivery, but its effects are spent.
        ui.state.visible(false);
        let hidden = ui
            .state
            .executor
            .block_on(handle.send(request(&selected, "While hidden")))
            .unwrap()
            .message_id;
        ui.state.visible(true);
        ui.state.apply_events(vec![
            turn(&selected, &hidden),
            cue(&selected, &hidden, 1, "hidden"),
            AppEvent::TurnFinished {
                session_id: selected.clone(),
                message_id: hidden.clone(),
                outcome: TurnOutcome::Complete,
            },
        ]);
        until(&mut ui, |s| {
            s.chat
                .caption_turn()
                .is_some_and(|t| t.message_id == hidden && t.outcome.is_some())
        });
        assert!(ui.find("stage-cue").is_none());
        assert!(ui.state.speech.is_none());

        ui.state.choose_session(first.clone());
        let away = ui
            .state
            .executor
            .block_on(handle.send(request(&selected, "While away")))
            .unwrap()
            .message_id;
        ui.state.choose_session(selected.clone());
        ui.state.apply_events(vec![
            turn(&selected, &away),
            cue(&selected, &away, 1, "away"),
        ]);
        until(&mut ui, |s| {
            s.chat
                .caption_turn()
                .is_some_and(|t| t.message_id == away && t.outcome.is_some())
        });
        assert!(ui.find("stage-cue").is_none());

        let stopped = ui
            .state
            .executor
            .block_on(handle.send(request(&selected, "Stop this")))
            .unwrap()
            .message_id;
        voice::stop(&mut ui.state);
        ui.state.apply_events(vec![
            turn(&selected, &stopped),
            cue(&selected, &stopped, 1, "stopped"),
        ]);
        until(&mut ui, |s| {
            s.chat
                .caption_turn()
                .is_some_and(|t| t.message_id == stopped && t.outcome.is_some())
        });
        assert!(ui.find("stage-cue").is_none());

        let fresh = ui
            .state
            .executor
            .block_on(handle.send(request(&selected, "Fresh turn")))
            .unwrap()
            .message_id;
        ui.update(|s, _| {
            s.apply_events(vec![
                turn(&selected, &fresh),
                AppEvent::TurnFinished {
                    session_id: selected.clone(),
                    message_id: stopped,
                    outcome: TurnOutcome::Cancelled,
                },
                cue(&selected, &fresh, 1, "fresh"),
            ])
        });
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Motion · fresh")
        );
    }
}
