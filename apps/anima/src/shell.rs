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
        CaptionsSettings, CardsSettings, ChatSettings, ControlStripSettings, GeneralSettings,
        OnboardingSettings, SettingsSection, SpeechSettings, StageModelSettings, ThemeSettings,
    },
};
use anima_runtime::{
    AppEvent, OpenError, Runtime, RuntimeHandle,
    chat::TurnOutcome,
    settings::{ChatWindowMode, ChatWindowPlacement, ChatWindowSettings},
    voice::{CaptionMode, VoiceError, VoiceEvent, VoiceRoute},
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

type OpenedProfile = (Runtime, broadcast::Receiver<AppEvent>, Snapshot);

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

pub(crate) struct Snapshot {
    theme: ThemeSettings,
    general: GeneralSettings,
    setup: OnboardingSettings,
    window: ChatWindowSettings,
    open_chat: bool,
    card: String,
    session: Option<StoredSession>,
    sessions: Vec<StoredSession>,
    cards: Vec<StoredCard>,
}
impl Snapshot {
    pub(crate) async fn read(h: &RuntimeHandle) -> Result<Self, OpenError> {
        let (theme, general, setup, window, strip, cards, session, sessions, library) = tokio::join!(
            h.settings::<ThemeSettings>(),
            h.settings::<GeneralSettings>(),
            h.settings::<OnboardingSettings>(),
            h.settings::<ChatWindowSettings>(),
            h.settings::<ControlStripSettings>(),
            h.settings::<CardsSettings>(),
            h.active_session(),
            h.sessions(),
            h.cards()
        );
        let mut window = window.map_err(|_| OpenError::Storage)?;
        if window.mode == ChatWindowMode::Fullscreen && !window.fullscreen_enabled {
            window.mode = ChatWindowMode::Floating;
        }
        Ok(Self {
            theme: theme.map_err(|_| OpenError::Storage)?,
            general: general.map_err(|_| OpenError::Storage)?,
            setup: setup.map_err(|_| OpenError::Storage)?,
            window,
            open_chat: strip.map_err(|_| OpenError::Storage)?.chat_open,
            card: cards.map_err(|_| OpenError::Storage)?.active_card_id,
            session: session.map_err(|_| OpenError::Storage)?,
            sessions: sessions.map_err(|_| OpenError::Storage)?,
            cards: library.map_err(|_| OpenError::Storage)?,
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

/// The ticket belongs to the runtime. This window retains only an exact stop
/// handle and the latest consumed position, never a second reply or audio queue.
enum ReplySpeech {
    Pending(VoiceRoute),
    Playing {
        route: VoiceRoute,
        cancel: Box<dyn Fn() + Send + Sync>,
        progress: watch::Receiver<(usize, usize, f32)>,
        mode: CaptionMode,
        position: Option<(usize, usize)>,
    },
}

/// One shared state across the primary companion and optional chat window.
pub struct State {
    pub screen: Screen,
    pub(crate) theme: theme::Theme,
    pub(crate) theme_settings: ThemeSettings,
    pub(crate) chat: chat::Chat,
    pub(crate) stage: stage::Stage,
    pub(crate) setup: onboarding::Setup,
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
    refresh_again: bool,
    task_epoch: u64,
    first_run: FirstRun,
    hidden: bool,
    primary_width: std::cell::Cell<f32>,
    system_reduced_motion: std::cell::Cell<bool>,
    next_color: f64,
    activation: u64,
    selecting_chat: bool,
    cue_message: Option<String>,
    speech_generation: u64,
    spoken_message: Option<String>,
    speech: Option<ReplySpeech>,
    #[cfg(feature = "ui-test")]
    temp: Option<tempfile::TempDir>,
    #[cfg(feature = "ui-test")]
    scene: Option<String>,
}

impl Drop for State {
    fn drop(&mut self) {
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
            refresh_again: false,
            task_epoch: 0,
            first_run: FirstRun::Inactive,
            hidden: false,
            primary_width: std::cell::Cell::new(0.),
            system_reduced_motion: std::cell::Cell::new(false),
            next_color: 0.,
            activation: 0,
            selecting_chat: false,
            cue_message: None,
            speech_generation: 0,
            spoken_message: None,
            speech: None,
            #[cfg(feature = "ui-test")]
            temp: None,
            #[cfg(feature = "ui-test")]
            scene: None,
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
                let profile =
                    tokio::task::spawn_blocking(move || Runtime::open(location.resolve()?))
                        .await
                        .map_err(|_| OpenError::Storage)??;
                let h = profile.handle();
                let mut events = h.subscribe();
                launch.subscribed();
                let snapshot = loop {
                    let snapshot = Snapshot::read(&h).await?;
                    if matches!(
                        events.try_recv(),
                        Err(broadcast::error::TryRecvError::Empty)
                    ) {
                        break snapshot;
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
                stage::refresh(self);
                if self.screen == Screen::Chat && self.free_chat() {
                    self.open_detached();
                }
            }
        }
    }

    fn attach(&mut self, profile: Runtime, mut events: broadcast::Receiver<AppEvent>) {
        self.owner = Some(Arc::new(profile));
        self.phase = Phase::Ready;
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
                    if s.phase == Phase::Ready {
                        s.apply_events(pending);
                    }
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
        let Some(handle) = self.runtime_handle() else {
            return;
        };
        let app = self.app.clone();
        let epoch = self.task_epoch;
        self.executor.spawn(async move {
            let result = run(handle).await;
            app.update(move |s, _| {
                if s.ready() && s.task_epoch == epoch {
                    apply(s, result)
                }
            });
        });
    }

    pub(crate) fn window_hidden(&self) -> bool {
        self.hidden || self.primary_closed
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

    pub(crate) fn cancel_pending_speech(&mut self) {
        self.retire_speech();
        // Even an intact Turn(0) + TurnFinished pair can have queued while
        // hidden, or before A → B → A. Retire effects, not the chat snapshot.
        self.spoken_message = self
            .runtime_handle()
            .and_then(|h| h.current_turn_id(&self.session_id));
    }

    fn retire_speech(&mut self) {
        self.speech_generation = self.speech_generation.wrapping_add(1);
        if let Some(message) = self.cue_message.take() {
            self.spoken_message = Some(message);
        }
        if let Some(ReplySpeech::Playing { cancel, .. }) = self.speech.take() {
            cancel();
            self.stage.captions.stop();
            stage::spoken_level(self, 0.);
        }
    }

    fn owns_reply(&self, message: &str) -> bool {
        self.interactive()
            && !self.window_hidden()
            && matches!(self.screen, Screen::Stage | Screen::Chat)
            && stage::accepts_reply(self)
            && self.chat.accepts_effects()
            && !self.card_id.is_empty()
            && !self.card_name.trim().is_empty()
            && self.chat_card_id == self.card_id
            && self
                .runtime_handle()
                .is_some_and(|h| h.is_current_turn(&self.session_id, message, &self.card_id))
    }

    fn begin_reply(&mut self, message: String) {
        if self.cue_message.as_ref() == Some(&message)
            || self.spoken_message.as_ref() == Some(&message)
            || !self.owns_reply(&message)
        {
            return;
        }
        self.retire_speech();
        self.cue_message = Some(message);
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
        if self.cue_message.as_deref() == Some(message) {
            self.prepare_speech(message.to_owned());
        }
    }

    /// Wait for both independent reads: a session can change speaker without
    /// changing ID, and a terminal notification does not carry reply text.
    pub(crate) fn admit_completed_speech(&mut self) {
        if !matches!(self.speech, Some(ReplySpeech::Pending(_))) || self.refresh_busy {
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
        let (sender, progress) = watch::channel((0, 0, 0.));
        let app = self.app.clone();
        let ticket = {
            // Admission is synchronous: a subsequent Stop owns the exact
            // canceller before the executor can deliver anything to Rune.
            let _entered = self.executor.enter();
            route.speak_captioned(
                turn.text.clone(),
                Default::default(),
                mode,
                move |index, chunk, level| {
                    sender.send_replace((index, chunk, level));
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
            stage::spoken_level(self, 0.);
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
        let (index, chunk, level) = {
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
        stage::spoken_level(self, level);
        true
    }

    fn apply_events(&mut self, events: Vec<AppEvent>) {
        let mut full = false;
        let mut transcript = false;
        let mut actor = false;
        let mut captions = false;
        let mut speech = false;
        let mut strip = false;
        let mut stickers = false;
        let mut integrations = false;
        let mut providers = false;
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
                    full = true;
                    transcript = true;
                    actor = true;
                    speech = true;
                    integrations = true;
                    providers = true;
                    story_cards = true;
                    memory_changed = true;
                    stickers = true;
                    stage::interrupt(self);
                    chat::invalidate_caption(self);
                    meter = Some(0.);
                }
                AppEvent::Core(CoreEvent::SettingsChanged { key }) => {
                    full = true;
                    speech |= key == SpeechSettings::KEY;
                    transcript |= matches!(key.as_str(), SpeechSettings::KEY | ChatSettings::KEY);
                    integrations |=
                        matches!(key.as_str(), "settings/mcp" | "settings/discord" | "acp");
                    captions |= key == CaptionsSettings::KEY;
                    strip |= key == ControlStripSettings::KEY;
                    story_cards |= key == CardsSettings::KEY;
                    actor |= matches!(
                        key.as_str(),
                        CardsSettings::KEY
                            | "settings/positioning"
                            | StageModelSettings::KEY
                            | "settings/stage-window"
                            | "settings/live2d"
                            | "settings/mmd"
                            | "settings/spine"
                    );
                }
                AppEvent::Core(CoreEvent::MessageAppended { session_id, .. })
                | AppEvent::DraftChanged { session_id } => {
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
                    full = true;
                    transcript = true;
                    memory_changed = true;
                }
                AppEvent::Core(CoreEvent::ProvidersChanged) => providers = true,
                AppEvent::CardsChanged => {
                    full = true;
                    actor = true;
                    story_cards = true;
                }
                AppEvent::ScenesChanged => actor = true,
                AppEvent::StickersChanged => stickers = true,
                AppEvent::Cue {
                    session_id,
                    message_id,
                    cue,
                } => {
                    if session_id == self.session_id
                        && self.cue_message.as_ref() == Some(&message_id)
                        && self.owns_reply(&message_id)
                    {
                        stage::cue(self, cue);
                    }
                }
                AppEvent::TurnFinished {
                    session_id,
                    message_id,
                    outcome,
                } => {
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
                    if self.cue_message.as_ref() == Some(&message_id) {
                        if outcome == TurnOutcome::Complete {
                            self.cue_message = None;
                            self.prepare_speech(message_id);
                            full = true;
                        } else {
                            self.retire_speech();
                        }
                    }
                }
                AppEvent::Voice(VoiceEvent::Level(level)) => meter = Some(level),
                AppEvent::Voice(VoiceEvent::Stopped | VoiceEvent::Error(_)) => meter = Some(0.),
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
        if full {
            self.refresh();
        }
        if story_cards && self.screen == Screen::Story {
            story::cards_changed(self);
        }
        if integrations && self.screen == Screen::Integrations {
            integrations::refresh(self);
        }
        if providers && matches!(self.screen, Screen::Settings | Screen::Providers) {
            providers::refresh(self);
        }
        if speech && self.screen == Screen::Voice && !self.window_hidden() {
            voice::speech_changed(self);
        }
        if stickers {
            stage::stickers::invalidate(self);
        }
        if actor {
            stage::refresh(self);
        } else {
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

    /// Re-read the profile snapshot. App tests drive this to prove that a late
    /// refresh cannot clobber an in-progress draft.
    pub fn refresh(&mut self) {
        if !self.interactive() {
            return;
        }
        // A draft save and a starter commit can publish separate invalidations.
        // Never apply a snapshot that read the gate before the commit and the
        // library after it. The receipt (or the next poll) re-reads both.
        if self.refresh_busy || onboarding::committing(self) {
            self.refresh_again = true;
            return;
        }
        self.refresh_again = false;
        self.refresh_busy = true;
        self.task(
            |h| async move { Snapshot::read(&h).await },
            |s, result| {
                if !s.interactive() {
                    return;
                }
                s.refresh_busy = false;
                if s.refresh_again || onboarding::committing(s) {
                    s.refresh();
                    return;
                }
                match result {
                    Ok(snapshot) => s.apply(snapshot, false),
                    Err(_) if s.first_run == FirstRun::Refreshing => {
                        s.first_run = FirstRun::RetryRead;
                    }
                    Err(_) => {
                        s.cancel_pending_speech();
                        s.notice = Some(
                            "Could not refresh the profile. Your last view is still here.".into(),
                        )
                    }
                }
            },
        );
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

    fn apply(&mut self, snapshot: Snapshot, initial: bool) {
        let previous_card = std::mem::replace(&mut self.card_id, snapshot.card);
        library::apply_snapshot(self, &snapshot.cards, &snapshot.sessions);
        self.cards = snapshot.cards;
        self.sessions = snapshot.sessions;
        self.card_name = self.name(&self.card_id);
        if initial
            || self.theme_settings.hue != snapshot.theme.hue
            || self.theme_settings.dark != snapshot.theme.dark
            || self.theme_settings.hue_dynamic != snapshot.theme.hue_dynamic
            || self.theme_settings.chroma_multiplier != snapshot.theme.chroma_multiplier
            || self.theme.reduced_motion != snapshot.general.disable_transitions
        {
            self.theme_settings = snapshot.theme;
            self.theme =
                theme::Theme::new(&self.theme_settings, snapshot.general.disable_transitions);
        }
        let first_run = !snapshot.setup.completed && !snapshot.setup.skipped;
        if initial {
            self.window = snapshot.window;
            self.screen = if first_run {
                self.first_run = FirstRun::Required;
                Screen::Onboarding
            } else if snapshot.open_chat && !self.mobile {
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
            self.choose_session(selected);
        } else {
            self.bind_speaker(previous_card != self.card_id);
        }
        if !initial && self.card_id != previous_card {
            stage::refresh(self);
        }
        self.admit_completed_speech();
        settings::apply_snapshot(self, snapshot.general);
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

    fn bind_speaker(&mut self, scope_changed: bool) {
        // Match runtime admission: only unscoped conversations inherit the stage.
        let card = self
            .sessions
            .iter()
            .find(|row| row.id == self.session_id)
            .and_then(|row| row.metadata.get("characterId"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(&self.card_id);
        self.chat_name = self.name(card);
        if scope_changed || self.chat_card_id != card {
            card.clone_into(&mut self.chat_card_id);
            stage::interrupt(self);
            stage::stickers::scope_changed(self);
            stage::captions::refresh(self);
        }
    }

    fn choose_session(&mut self, id: String) {
        let changed = self.session_id != id;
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
        self.refresh();
        self.open_session(id);
    }

    pub fn open_session(&mut self, id: String) {
        if !self.interactive() || self.setup_blocks_navigation() {
            return;
        }
        self.selecting_chat = false;
        self.activation = self.activation.wrapping_add(1);
        let generation = self.activation;
        self.choose_session(id.clone());
        self.navigate(Screen::Chat);
        self.task(
            move |h| async move {
                h.activate_session((!id.is_empty()).then_some(id.as_str()))
                    .await
            },
            move |s, result| {
                if s.activation == generation && result.is_err() {
                    s.notice = Some("Could not remember the selected conversation.".into());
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
        if let Some(row) = self
            .sessions
            .iter()
            .find(|row| row.metadata.get("characterId").and_then(|v| v.as_str()) == Some(&card_id))
        {
            self.open_session(row.id.clone());
            return;
        }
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
            Screen::Settings => settings::leave(self),
            Screen::Cards | Screen::Sessions => library::leave(self),
            Screen::Voice => voice::stop(self),
            Screen::Story => story::stop(self),
            Screen::Memory => memory::leave(self),
            Screen::Data => self.data.cancel(),
            _ => {}
        }
        self.more = false;
    }

    fn show(&mut self, target: Screen) {
        if self.screen != target {
            self.leave();
        }
        if target != Screen::Chat && std::mem::take(&mut self.primary_closed) {
            // A detached chat cannot display a settings or library route.
            self.cancel_pending_speech();
            self.app.open();
        }
        self.screen = target;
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
                settings::activate(self, target);
                if target == Screen::Settings {
                    providers::refresh(self);
                }
            }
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
            self.stack.clear();
        } else if self.screen != target {
            self.stack.push(self.screen);
        }
        if target == Screen::Stage {
            self.cancel_window_change();
            self.close_detached();
        }
        self.show(target);
        if matches!(target, Screen::Chat | Screen::Stage) && !self.mobile {
            let open = target == Screen::Chat;
            self.task(
                move |h| async move {
                    h.update::<ControlStripSettings>(move |s| s.chat_open = open)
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
        if matches!(self.screen, Screen::Stage | Screen::Chat) && stage::back(self) {
            return;
        }
        if self.mobile && adaptive::back(self) {
            return;
        }
        if let Some(target) = self.stack.pop() {
            self.show(target);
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
            .poll(|s, _, _| chat::poll(s))
            .on_key(|s, event, tx| s.screen == Screen::Chat && key(s, event, tx))
            .on_ready(move |_| app.wake())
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
            self.refresh();
            chat::refresh(self);
            stage::stickers::invalidate(self);
            stage::refresh(self);
            match self.screen {
                Screen::Integrations => integrations::refresh(self),
                Screen::Settings | Screen::Providers => providers::refresh(self),
                Screen::Voice if self.interactive() => voice::refresh(self),
                _ => {}
            }
        } else {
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
            self.primary_closed = true;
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
        // A failed save can keep Voice open, but never keep Live, capture or
        // microphone consent alive across the user's request to quit.
        voice::stop(self);
        if self.interactive() && self.recover_failed_profile() {
            return false;
        }
        self.leave();
        stage::pause(self, true);
        if self
            .changing
            .as_ref()
            .is_some_and(|c| !c.saving || c.opening.is_some())
        {
            self.cancel_window_change();
        }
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
            || onboarding::committing(self)
            || self.data.committing()
            || self.library.committing()
            || settings::committing(self)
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
        if self.recover_failed_profile() {
            return;
        }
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
    fn recover_failed_profile(&mut self) -> bool {
        let user = self.settings.profile_failed();
        if !user {
            if !voice::profile_failed(self) {
                return false;
            }
            voice::recover_profiles(self);
        }
        if self.phase == Phase::Draining {
            self.keep_editing();
        }
        if user {
            if !self.settings.editing_profile() {
                settings::open_stage(self, settings::StagePage::Profile);
            }
        } else if self.screen != Screen::Voice {
            self.navigate(Screen::Voice);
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
        self.refresh_again = false;
        self.cue_message = None;
        self.phase = Phase::Ready;
        chat::recover_after_close(self);
        stage::stickers::recover_after_close(self);
        self.visible(true);
        if self.screen == Screen::Story {
            story::cards_changed(self);
        }
    }

    #[cfg(feature = "ui-test")]
    pub(super) fn fixture(
        &mut self,
        scene: &str,
        temp: Option<tempfile::TempDir>,
        profile: Runtime,
        snapshot: Snapshot,
        events: broadcast::Receiver<AppEvent>,
    ) {
        self.temp = temp;
        self.attach(profile, events);
        self.apply(snapshot, true);
        self.present_scene(scene);
    }
    #[cfg(feature = "ui-test")]
    pub(super) fn present_scene(&mut self, scene: &str) {
        if self.scene.as_deref() == Some(scene) {
            return;
        }
        self.scene = Some(scene.to_owned());
        use settings::StagePage;
        let page = match scene {
            "caption-settings" => Some(StagePage::Captions),
            "strip-settings" => Some(StagePage::Controls),
            "model-customizer" => Some(StagePage::Models),
            "stickers" => Some(StagePage::Stickers),
            "user-profile" => Some(StagePage::Profile),
            _ => None,
        };
        if let Some(page) = page {
            stage::seed(self, scene);
            settings::open_stage(self, page);
            return;
        }
        let screen = match scene {
            "floating" | "legacy" | "missing-provider" | "chat-markdown" => Screen::Chat,
            "settings" | "settings-search" => Screen::Settings,
            "providers" => Screen::Providers,
            name if crate::stage_fixtures::setup_step(name).is_some() => Screen::Onboarding,
            "about" | "about-notices" => Screen::About,
            "appearance" => Screen::Appearance,
            "cards" => Screen::Cards,
            "sessions" => Screen::Sessions,
            "memory" => Screen::Memory,
            "data" => Screen::Data,
            "voice" => Screen::Voice,
            "voice-profiles" => {
                voice::open_profiles(self);
                Screen::Voice
            }
            "story" | "story-rooftop" => Screen::Story,
            "integrations" => Screen::Integrations,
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
            "sticker-stage" => stage::stickers::seed_stage(self),
            "about-notices" => settings::open_notices(self),
            "settings-search" => self.settings.set_search("dating sim"),
            _ => {}
        }
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn studio_ready(&self, scene: &str) -> bool {
        if self.scene.as_deref() != Some(scene) || !self.interactive() {
            return false;
        }
        if let Some(step) = crate::stage_fixtures::setup_step(scene) {
            return self.screen == Screen::Onboarding
                && self.first_run == FirstRun::Required
                && self.setup.capture_ready(step);
        }
        match scene {
            "settings-search" => self.screen == Screen::Settings && self.settings.search_ready(),
            "story-rooftop" => self.screen == Screen::Story && self.story.capture_ready(),
            "chat-markdown" => self.screen == Screen::Chat && chat::markdown_ready(self),
            "caption-stage" => stage::capture_ready(self, scene) && stage::captions::showing(self),
            "sticker-stage" => {
                stage::capture_ready(self, scene) && self.stage.stickers.ready(scene)
            }
            "voice-profiles" => voice::profiles_ready(self),
            "about-notices" => settings::notices_ready(self),
            _ => settings::studio_ready(self),
        }
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.phase == Phase::Draining {
        s.drain();
        return s.phase != Phase::Draining;
    }
    if s.phase != Phase::Ready {
        return false;
    }
    if s.refresh_again && !s.refresh_busy && !onboarding::committing(s) {
        s.refresh();
    }
    let mut changed = chat::poll(s)
        | stage::poll(s)
        | s.stage.stickers.expire(tx)
        | s.poll_speech(false)
        | s.advance_window();
    if s.screen == Screen::Integrations {
        changed |= integrations::poll(s);
    }
    if s.theme_settings.hue_dynamic
        && !s.theme.reduced_motion
        && !s.system_reduced_motion.get()
        && !s.hidden
        && now >= s.next_color
        && s.screen != Screen::Appearance
    {
        s.theme = theme::Theme::at_millis(&s.theme_settings, false, (now * 1000.) as u64);
        s.next_color = now + 1.;
        changed = true;
    }
    changed
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.phase != Phase::Ready {
        return false;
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
    s.back();
    true
}

fn chat_window(s: &State, cx: &mut Cx<State>) -> El {
    if s.phase != Phase::Ready {
        return status(s);
    }
    chat::view(s, cx)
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

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.system_reduced_motion.set(cx.system_reduced_motion());
    cx.reduced_motion(s.theme.reduced_motion || cx.system_reduced_motion());
    if s.phase != Phase::Ready
        || (s.screen == Screen::Onboarding
            && matches!(s.first_run, FirstRun::Refreshing | FirstRun::RetryRead))
    {
        s.launch.character.store(false, Ordering::Relaxed);
        return status(s);
    }
    if s.theme_settings.hue_dynamic && !s.theme.reduced_motion && !cx.system_reduced_motion() {
        cx.wake_at_unix(cx.unix_ms() + 1000);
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
    if let Some(message) = &s.notice {
        col()
            .w_full()
            .h_full()
            .fill(s.theme.bg)
            .child(
                row()
                    .w_full()
                    .padding(12.)
                    .gap(8.)
                    .center_y()
                    .fill(s.theme.surface)
                    .child(
                        text(message.clone())
                            .key("app-notice")
                            .role("status")
                            .color(s.theme.text)
                            .grow(1.)
                            .min_w(0.)
                            .shrink()
                            .max_lines(2),
                    )
                    .child(theme::button(&s.theme, "dismiss-notice", "Dismiss", |s| {
                        s.notice = None
                    })),
            )
            .child(el().grow(1.).min_h(0.).w_full().child(body))
    } else {
        body
    }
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
            s.apply_events(vec![AppEvent::Voice(VoiceEvent::Level(0.8))]);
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

    #[test]
    fn stop_before_reservation_rejects_cues_and_speech_before_the_submit_receipt() {
        let size = (970., 640.);
        let mut ui = crate::test_app("stage", size).headless_runtime(size, rune::Env::default());
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        ui.update(|s, _| s.navigate(Screen::Chat));
        until(&mut ui, |s| s.chat.automatic_speech().is_some());
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("Hold this question".into())));
        ui.frame(0.);
        let handle = ui.state.runtime_handle().unwrap();
        let mut events = handle.subscribe();
        let session_id = ui.state.session_id.clone();
        let writer = handle.clone();
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let timeout = Duration::from_secs(5);
        let write = ui.state.executor.spawn(async move {
            writer
                .update::<anima_core::settings::ChatSettings>(move |_| {
                    entered.send(()).unwrap();
                    resume.recv_timeout(timeout).unwrap();
                })
                .await
        });
        ready.recv_timeout(timeout).unwrap();
        ui.click("send");
        ui.frame(0.);
        assert!(ui.find("stop").is_some());
        ui.click("stop");
        assert_eq!(handle.current_turn_id(&session_id), None);
        release.send(()).unwrap();
        // Do not pump Rune until the real reservation is observable. Its
        // queued receipt must not be what prevents the cue or deferred speech.
        let message_id = ui.state.executor.block_on(async {
            write.await.unwrap().unwrap();
            tokio::time::timeout(timeout, async {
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
        let admission = AppEvent::Turn {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
            revision: 0,
        };
        let cue = AppEvent::Cue {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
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
            s.chat.automatic_speech().is_some()
                && s.chat
                    .caption_turn()
                    .is_some_and(|t| t.message_id == message_id && t.outcome.is_some())
        });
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
        let cue = |session: &str, message: &str, tag: &str| AppEvent::Cue {
            session_id: session.into(),
            message_id: message.into(),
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
                cue(&selected, &current, "wave"),
                turn(&first, "other"),
                cue(&first, "other", "dance"),
                turn(&selected, "previous"),
                cue(&selected, "previous", "nod"),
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
            cue(&selected, &hidden, "hidden"),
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
        ui.state
            .apply_events(vec![turn(&selected, &away), cue(&selected, &away, "away")]);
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
            cue(&selected, &stopped, "stopped"),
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
                cue(&selected, &fresh, "fresh"),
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
