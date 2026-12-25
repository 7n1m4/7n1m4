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
        CardsSettings, ControlStripSettings, GeneralSettings, OnboardingSettings, SpeechSettings,
        ThemeSettings,
    },
};
use anima_runtime::{
    AppEvent, OpenError, Runtime, RuntimeHandle,
    chat::TurnOutcome,
    settings::{ChatWindowMode, ChatWindowPlacement, ChatWindowSettings},
    voice::VoiceEvent,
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
use tokio::sync::broadcast;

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
    first_run: bool,
    hidden: bool,
    system_reduced_motion: std::cell::Cell<bool>,
    next_color: f64,
    activation: u64,
    selecting_chat: bool,
    cue_message: Option<String>,
    speech_generation: u64,
    spoken_message: Option<String>,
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
            first_run: false,
            hidden: false,
            system_reduced_motion: std::cell::Cell::new(false),
            next_color: 0.,
            activation: 0,
            selecting_chat: false,
            cue_message: None,
            speech_generation: 0,
            spoken_message: None,
            #[cfg(feature = "ui-test")]
            temp: None,
            #[cfg(feature = "ui-test")]
            scene: None,
        }
    }

    pub(crate) fn open_window(&mut self, window: WindowHandle) {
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
            app.update(move |s, _| {
                if s.phase != Phase::Opening {
                    return;
                }
                match opened {
                    Err(error) => s.phase = Phase::Failed(error),
                    Ok((profile, events, snapshot)) => {
                        s.attach(profile, events);
                        s.apply(snapshot, true);
                        stage::refresh(s);
                        if s.screen == Screen::Chat && s.free_chat() {
                            s.open_detached();
                        }
                    }
                }
            });
        });
    }

    fn attach(&mut self, profile: Runtime, mut events: broadcast::Receiver<AppEvent>) {
        self.owner = Some(Arc::new(profile));
        self.phase = Phase::Ready;
        let app = self.app.clone();
        self.relay = Some(self.executor.spawn(async move {
            loop {
                let first = match events.recv().await {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => AppEvent::CoreResyncRequired,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let mut pending = vec![first];
                while pending.len() < 256 {
                    match events.try_recv() {
                        Ok(event) => pending.push(event),
                        Err(broadcast::error::TryRecvError::Lagged(_)) => {
                            pending.push(AppEvent::CoreResyncRequired)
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

    pub(crate) fn cancel_pending_speech(&mut self) {
        self.speech_generation = self.speech_generation.wrapping_add(1);
    }

    fn speak_completed(&mut self, session_id: String, message_id: String) {
        if self.spoken_message.as_deref() == Some(message_id.as_str()) {
            return;
        }
        self.cancel_pending_speech();
        let generation = self.speech_generation;
        self.spoken_message = Some(message_id.clone());
        let Some(h) = self.runtime_handle() else {
            return;
        };
        let route = h.voice_route();
        self.task(
            move |h| async move {
                if !h.settings::<SpeechSettings>().await.ok()?.enabled {
                    return None;
                }
                let turn = h.turn(&session_id).await.ok()??;
                (turn.message_id == message_id
                    && turn.outcome == Some(TurnOutcome::Complete)
                    && !turn.text.is_empty())
                .then_some(turn)
            },
            move |s, turn| {
                let Some(turn) = turn else { return };
                if s.phase != Phase::Ready
                    || s.hidden
                    || s.speech_generation != generation
                    || s.session_id != turn.session_id
                {
                    return;
                }
                // Register synchronously with the queue so a subsequent Stop
                // cannot run between validating this result and admitting it.
                let ticket = {
                    let _entered = s.executor.enter();
                    route.and_then(|route| route.speak_intent(turn.text, Default::default()))
                };
                s.task(
                    move |_| async move { ticket?.wait().await },
                    move |s, result| {
                        if s.speech_generation == generation
                            && result.is_err_and(|error| {
                                !matches!(error, anima_runtime::voice::VoiceError::Cancelled)
                            })
                        {
                            s.notice =
                                Some("Voice output is unavailable. Check Voice settings.".into());
                        }
                    },
                );
            },
        );
    }

    fn apply_events(&mut self, events: Vec<AppEvent>) {
        let mut full = false;
        let mut transcript = false;
        let mut actor = false;
        let mut integrations = false;
        let mut providers = false;
        let mut story_cards = false;
        let mut memory_changed = false;
        let mut meter = None;
        for event in events {
            match event {
                AppEvent::CoreResyncRequired => {
                    full = true;
                    transcript = true;
                    actor = true;
                    integrations = true;
                    providers = true;
                    story_cards = true;
                    memory_changed = true;
                    self.cue_message = None;
                    meter = Some(0.);
                }
                AppEvent::Core(CoreEvent::SettingsChanged { key }) => {
                    full = true;
                    transcript |= matches!(key.as_str(), "settings/speech" | "settings/chat");
                    integrations |=
                        matches!(key.as_str(), "settings/mcp" | "settings/discord" | "acp");
                    actor |= matches!(
                        key.as_str(),
                        "settings/cards"
                            | "settings/positioning"
                            | "settings/stage-model"
                            | "settings/stage-window"
                            | "settings/live2d"
                            | "settings/mmd"
                            | "settings/spine"
                            | "settings/control-strip"
                            | "settings/captions"
                    );
                }
                AppEvent::Core(CoreEvent::MessageAppended { session_id, .. })
                | AppEvent::DraftChanged { session_id } => {
                    transcript |= session_id == self.session_id
                }
                AppEvent::Turn {
                    session_id,
                    message_id,
                    ..
                } => {
                    if session_id == self.session_id {
                        transcript = true;
                        if self
                            .spoken_message
                            .as_ref()
                            .is_some_and(|last| *last != message_id)
                        {
                            self.cancel_pending_speech();
                        }
                        // The producer invalidates the current turn immediately
                        // before publishing any cues parsed from its delta.
                        self.cue_message = Some(message_id);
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
                AppEvent::Cue {
                    session_id,
                    message_id,
                    cue,
                } => {
                    if session_id == self.session_id
                        && self.cue_message.as_ref() == Some(&message_id)
                        && !self.card_id.is_empty()
                        && self.chat_card_id == self.card_id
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
                    if self.cue_message.as_ref() == Some(&message_id) {
                        self.cue_message = None;
                    }
                    if self.hidden {
                        continue;
                    }
                    if outcome == TurnOutcome::Complete {
                        self.speak_completed(session_id, message_id);
                    } else {
                        self.cancel_pending_speech();
                        if let Some(h) = self.runtime_handle() {
                            let _ = h.stop_speech();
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
        if let Some(value) = meter {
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
        if actor {
            stage::refresh(self);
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
        if self.refresh_busy {
            self.refresh_again = true;
            return;
        }
        self.refresh_busy = true;
        self.task(
            |h| async move { Snapshot::read(&h).await },
            |s, result| {
                if !s.interactive() {
                    return;
                }
                s.refresh_busy = false;
                if std::mem::take(&mut s.refresh_again) {
                    s.refresh();
                    return;
                }
                match result {
                    Ok(snapshot) => s.apply(snapshot, false),
                    Err(_) => {
                        s.notice = Some(
                            "Could not refresh the profile. Your last view is still here.".into(),
                        )
                    }
                }
            },
        );
    }

    fn apply(&mut self, snapshot: Snapshot, initial: bool) {
        let previous_card = std::mem::replace(&mut self.card_id, snapshot.card);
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
        let leaving = self.first_run && !first_run;
        self.first_run = first_run;
        if initial {
            self.window = snapshot.window;
            self.screen = if first_run {
                Screen::Onboarding
            } else if snapshot.open_chat && !self.mobile {
                Screen::Chat
            } else {
                Screen::Stage
            };
            if first_run {
                onboarding::restore(self, snapshot.setup.draft);
            }
        } else if leaving {
            self.stack.clear();
            self.show(Screen::Stage);
        }
        if initial
            || (!self.session_id.is_empty()
                && !self.sessions.iter().any(|r| r.id == self.session_id))
        {
            let selected = snapshot.session.map(|r| r.id).unwrap_or_default();
            self.choose_session(selected);
        } else {
            self.bind_speaker();
        }
        if !initial && self.card_id != previous_card {
            stage::refresh(self);
        }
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

    fn bind_speaker(&mut self) {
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
        if self.chat_card_id != card {
            self.cue_message = None;
            card.clone_into(&mut self.chat_card_id);
        }
    }

    fn choose_session(&mut self, id: String) {
        if self.session_id != id {
            self.cancel_pending_speech();
            self.cue_message = None;
        }
        chat::switch_session(self, id);
        self.bind_speaker();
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
        if !self.interactive() {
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
        if !self.interactive() {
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
            self.app.open();
        }
        self.screen = target;
        self.more = false;
        self.notice = None;
        stage::pause(
            self,
            self.hidden || !matches!(target, Screen::Stage | Screen::Chat),
        );
        match target {
            Screen::Chat => {
                chat::refresh(self);
                if self.free_chat() {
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
        if self.more {
            self.more = false;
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
            .on_key(key)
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
            self.app.open();
        }
        self.resize_primary();
        self.notice = Some("Could not open a separate chat. Your draft is still here.".into());
    }

    fn close_detached(&mut self) {
        if let Some(window) = self.detached.take() {
            if std::mem::take(&mut self.primary_closed) {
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
            !visible || !matches!(self.screen, Screen::Stage | Screen::Chat),
        );
        if !self.ready() {
            return;
        }
        if visible {
            self.refresh();
            chat::refresh(self);
            match self.screen {
                Screen::Integrations => integrations::refresh(self),
                Screen::Settings | Screen::Providers => providers::refresh(self),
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
            return true;
        }
        if self.phase != Phase::Ready && self.phase != Phase::RetryClose {
            return false;
        }
        self.leave();
        voice::stop(self);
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
        // A confirmed export can still be flushing a native document after
        // its runtime read permit ended, even if the user left the Data page.
        if chat::pending_saves(self) || self.data.committing() || self.changing.is_some() {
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
        let screen = match scene {
            "floating" | "legacy" | "missing-provider" => Screen::Chat,
            "settings" => Screen::Settings,
            "providers" => Screen::Providers,
            "onboarding" => Screen::Onboarding,
            "about" => Screen::About,
            "appearance" => Screen::Appearance,
            "cards" => Screen::Cards,
            "sessions" => Screen::Sessions,
            "memory" => Screen::Memory,
            "data" => Screen::Data,
            "voice" => Screen::Voice,
            "story" => Screen::Story,
            "integrations" => Screen::Integrations,
            "stage" | "model-ready" | "model-error" | "phone" | "tablet" | "contacts"
            | "drawer" => Screen::Stage,
            _ => panic!("unknown scene {scene}"),
        };
        if scene == "legacy" {
            self.window.mode = ChatWindowMode::Legacy;
        }
        self.show(screen);
        stage::seed(self, scene);
        chat::seed(self, scene);
        adaptive::seed(self, scene);
    }
}

pub(crate) fn poll(s: &mut State, now: f64, _: &mut Tx) -> bool {
    if s.phase == Phase::Draining {
        s.drain();
        return s.phase != Phase::Draining;
    }
    if s.phase != Phase::Ready {
        return false;
    }
    let mut changed = chat::poll(s) | stage::poll(s) | s.advance_window();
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
    if s.more {
        s.more = false;
        return true;
    }
    if tx.text_focused() {
        tx.blur();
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
        Phase::RetryClose => page
            .child(theme::title(t, "Your draft has not been saved").role("alert"))
            .child(theme::hint(
                t,
                "Check that the profile is writable. You can retry or keep editing. Stopped sessions won't restart automatically.",
            ))
            .child(theme::primary(t, "retry-close", "Retry save", State::quit))
            .child(theme::button(t, "keep-editing", "Keep editing", |s| {
                // Work that finished while Closing was intentionally not
                // applied. Retire those reads before restarting both snapshots.
                s.task_epoch = s.task_epoch.wrapping_add(1);
                s.refresh_busy = false;
                s.refresh_again = false;
                s.cue_message = None;
                s.phase = Phase::Ready;
                chat::recover_after_close(s);
                s.visible(true);
                stage::refresh(s);
                if s.screen == Screen::Story {
                    story::cards_changed(s);
                }
            }))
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
    if s.phase != Phase::Ready {
        s.launch.character.store(false, Ordering::Relaxed);
        return status(s);
    }
    if s.theme_settings.hue_dynamic && !s.theme.reduced_motion && !cx.system_reduced_motion() {
        cx.wake_at_unix(cx.unix_ms() + 1000);
    }
    let (width, _) = cx.window_size();
    let side = s.screen == Screen::Chat
        && s.window.mode == ChatWindowMode::Floating
        && width >= 840.
        && !s.mobile;
    let stage_visible = s.mobile || s.screen == Screen::Stage || side || s.detached.is_some();
    s.launch.character.store(
        stage_visible && stage::character_visible(s),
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
    use anima_runtime::{ProfilePaths, events::ActCue};
    use anima_types::CueKind;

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
        let turn = |session: &str, message: &str| AppEvent::Turn {
            session_id: session.into(),
            message_id: message.into(),
            revision: 1,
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
            s.open_created_session(second);
            s.navigate(Screen::Stage);
            s.apply_events(vec![
                turn(&selected, "current"),
                cue(&selected, "current", "wave"),
                turn(&first, "other"),
                cue(&first, "other", "dance"),
                cue(&selected, "previous", "nod"),
            ]);
        });
        ui.frame(0.);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Motion · wave"), "{tree}");
        assert!(!tree.contains("Motion · dance") && !tree.contains("Motion · nod"));
    }
}
