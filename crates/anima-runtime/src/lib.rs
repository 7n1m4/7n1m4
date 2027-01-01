// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! In-process, profile-scoped services for the native Anima application.
//!
//! Operations are strongly typed direct calls over one [`RuntimeHandle`]. The
//! legacy gateway remains a separate consumer while the migration is in flight;
//! this crate deliberately does not implement a local transport or dispatcher.

pub mod awareness;
pub mod cards;
pub mod chat;
pub mod composer;
pub mod device;
pub mod display;
pub mod downloads;
pub mod drafts;
pub mod engines;
pub mod events;
pub mod factorio;
pub mod integrations;
pub mod login;
pub mod memory;
pub mod models;
pub mod onboarding;
pub mod profile;
pub mod provider_tools;
pub mod providers;
pub mod scenes;
pub mod sessions;
pub mod settings;
pub mod stickers;
pub mod story;
pub mod transfer;
pub mod vision;
pub mod voice;

pub use profile::{OpenError, ProfilePaths};

use anima_core::{CoreEvent, EventLogService};
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, Weak};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

/// Events emitted by the local runtime; payloads contain no provider secrets.
#[derive(Clone, Debug)]
pub enum AppEvent {
    /// A durable or otherwise authoritative core value changed.
    Core(CoreEvent),
    /// A core event receiver lagged; consumers must reread authoritative state.
    CoreResyncRequired,
    /// A chat turn's active snapshot changed.
    Turn {
        /// Session containing the turn.
        session_id: String,
        /// Stable assistant message identifier.
        message_id: String,
        /// Monotonic revision within the turn.
        revision: u64,
    },
    /// The producer sealed the turn, independently of any open chat views.
    TurnFinished {
        /// Selected conversation at acceptance.
        session_id: String,
        /// Stable identifier of the answer.
        message_id: String,
        /// Final result, after racing Stop against provider completion.
        outcome: chat::TurnOutcome,
    },
    /// A complete acting cue was parsed from a turn.
    Cue {
        /// Session containing the turn.
        session_id: String,
        /// Stable assistant message identifier.
        message_id: String,
        /// One-based occurrence in this assistant message, including identical cues in one delta.
        ordinal: u64,
        /// Parsed cue with no raw marker text.
        cue: events::ActCue,
    },
    /// A playback meter or terminal from the shared audio output.
    Voice(voice::VoiceEvent),
    /// Character-card documents changed.
    CardsChanged,
    /// Local likes or bookmarks changed independently of card documents.
    CardFlagsChanged,
    /// Scene library or selection changed.
    ScenesChanged,
    /// The profile's sticker library changed; reread metadata before using cached images.
    StickersChanged,
    /// The session list changed.
    SessionsChanged,
    /// Memory data changed.
    MemoryChanged,
    /// A saved story advanced or was edited for this character.
    StoryChanged {
        /// Character whose scoped story changed.
        character_id: String,
    },
    /// A session's local draft changed.
    DraftChanged {
        /// Session owning the edited draft; empty denotes the pre-session draft.
        session_id: String,
    },
}

/// Runtime-level failure that is safe to expose to a view.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum RuntimeError {
    /// The runtime has closed or is closing and no longer accepts operations.
    #[error("runtime is closed")]
    Closed,
    /// A blocking worker or synchronization primitive failed.
    #[error("runtime worker failed")]
    Worker,
    /// A local storage or domain operation failed.
    #[error("local operation failed")]
    Store,
}

impl From<anyhow::Error> for RuntimeError {
    fn from(_: anyhow::Error) -> Self {
        Self::Store
    }
}

#[derive(Default)]
struct Lifecycle {
    services: Option<Arc<Services>>,
    core_events: Option<JoinHandle<()>>,
    closing: bool,
    active: usize,
}

/// One owner of the services, profile lock and core event relay.
struct RuntimeOwner {
    lifecycle: Mutex<Lifecycle>,
    idle: Condvar,
}

impl RuntimeOwner {
    fn lifecycle(&self) -> std::sync::MutexGuard<'_, Lifecycle> {
        self.lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn close_admission(&self) -> Result<Option<Arc<Services>>, RuntimeError> {
        let mut life = self.lifecycle();
        let Some(services) = life.services.clone() else {
            return Ok(None);
        };
        if life.closing {
            return Err(RuntimeError::Closed);
        }
        // Fence even a transfer that has finished syncing but has not published.
        services.downloads.stop();
        services.awareness.stop();
        life.closing = true;
        drop(life);
        services.turns.cancel_all();
        services.voice.invalidate_routes();
        services.engines.stop();
        services.story.stop();
        services.integrations.stop();
        Ok(Some(services))
    }
}

impl Drop for RuntimeOwner {
    fn drop(&mut self) {
        if let Some(task) = self.lifecycle().core_events.take() {
            task.abort();
        }
    }
}

/// One open profile and its in-process application services.
pub struct Runtime {
    owner: Arc<RuntimeOwner>,
}

impl Runtime {
    /// Open a profile using no implicitly discovered credentials or providers.
    ///
    /// Call this on a blocking worker. The caller must await [`Self::shutdown`]
    /// before closing the last UI surface so outstanding drafts can be flushed.
    pub fn open(paths: ProfilePaths) -> Result<Self, OpenError> {
        Self::open_with_providers(paths, std::collections::HashMap::new())
    }

    /// Open a profile with an explicitly supplied in-process provider registry.
    ///
    /// Credentials are accepted only through these injected provider clients;
    /// the runtime never probes a process environment or another profile.
    pub fn open_with_providers(
        paths: ProfilePaths,
        providers: std::collections::HashMap<String, Arc<dyn anima_llm::ChatProvider>>,
    ) -> Result<Self, OpenError> {
        Self::open_services(paths, providers, login::LoginRegistration::default())
    }

    /// Open a profile with launch-at-login support supplied by the native host.
    /// Opening the profile does not register it for launch or change OS settings.
    pub fn open_with_login(
        paths: ProfilePaths,
        login: login::LoginRegistration,
    ) -> Result<Self, OpenError> {
        Self::open_services(paths, std::collections::HashMap::new(), login)
    }

    fn open_services(
        paths: ProfilePaths,
        providers: std::collections::HashMap<String, Arc<dyn anima_llm::ChatProvider>>,
        login: login::LoginRegistration,
    ) -> Result<Self, OpenError> {
        // Unified builds can include two rustls providers. Outbound clients
        // need one process default; preserve the host's choice or a racing install.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let (guard, db) = profile::open(&paths)?;
        let drafts = drafts::DraftStore::open(&paths.support).map_err(|_| OpenError::Storage)?;
        let scenes = scenes::SceneLibrary::open(&paths.support).map_err(|_| OpenError::Storage)?;
        let core = anima_core::AppCore::new(db);
        {
            let mut registry = core
                .providers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            registry.extend(providers);
        }
        let (events, _) = broadcast::channel(256);
        let owner = Arc::new(RuntimeOwner {
            lifecycle: Mutex::new(Lifecycle::default()),
            idle: Condvar::new(),
        });
        owner.lifecycle().services = Some(Arc::new(Services {
            core,
            paths,
            login,
            downloads: downloads::Downloads::default(),
            awareness: awareness::Sessions::default(),
            #[cfg(feature = "whisper-local")]
            handle: RuntimeHandle {
                owner: Arc::downgrade(&owner),
            },
            drafts,
            scenes: Mutex::new(scenes),
            sticker_clock: Default::default(),
            turns: chat::Turns::default(),
            voice: voice::Voice::default(),
            engines: engines::Engines::default(),
            story: story::StoryOperations::default(),
            provider_tools: provider_tools::ProviderTools::default(),
            integrations: integrations::Integrations::default(),
            events,
            event_log: EventLogService::new(),
            write_gate: Mutex::new(()),
            _guard: guard,
        }));
        Ok(Self { owner })
    }

    /// Obtain a cloneable typed reference to the same profile-owned services.
    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            owner: Arc::downgrade(&self.owner),
        }
    }

    /// Cancel active turns, wait for accepted operations, flush drafts, then
    /// release profile ownership. A flush failure reopens admission so the
    /// caller can retain the surface and retry instead of losing text.
    pub async fn shutdown(&self) -> Result<(), ShutdownError> {
        let Some(services) = self.owner.close_admission()? else {
            return Ok(());
        };
        let owner = Arc::clone(&self.owner);
        tokio::task::spawn_blocking(move || {
            let mut life = owner.lifecycle();
            while life.active != 0 {
                life = owner
                    .idle
                    .wait(life)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(life);
            if let Err(error) = services.drafts.flush() {
                services.turns.reopen_admission();
                services.story.reopen();
                services.awareness.reopen();
                let interrupted = services.downloads.reopen();
                owner.lifecycle().closing = false;
                let handle = RuntimeHandle {
                    owner: Arc::downgrade(&owner),
                };
                downloads::resume_checks(&handle, interrupted);
                return Err(error);
            }
            if let Some(task) = owner.lifecycle().core_events.take() {
                task.abort();
            }
            // Drop the database and event sender on this worker even when the
            // host keeps the closed Runtime around. The profile guard is last.
            owner.lifecycle().services.take();
            drop(services);
            Ok(())
        })
        .await
        .map_err(|_| RuntimeError::Worker)??;
        Ok(())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.owner.close_admission();
    }
}

/// Error returned while draining and closing a runtime.
#[derive(Debug, thiserror::Error)]
pub enum ShutdownError {
    /// Draft persistence or worker shutdown failed; keep the surface open and retry.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Weak, cloneable access to services owned by one [`Runtime`].
#[derive(Clone)]
pub struct RuntimeHandle {
    owner: Weak<RuntimeOwner>,
}

impl RuntimeHandle {
    /// The selected profile's disposable asset cache, never its private data root.
    pub fn cache_directory(&self) -> Result<std::path::PathBuf, RuntimeError> {
        Ok(self.acquire()?.paths.cache.clone())
    }

    /// Subscribe to state invalidations and typed runtime events.
    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        if let Ok(permit) = self.acquire() {
            permit.events.subscribe()
        } else {
            let (_, receiver) = broadcast::channel(1);
            receiver
        }
    }

    /// Run a read-only service closure on a blocking worker and retain runtime
    /// lifetime until it finishes.
    pub(crate) async fn read<T, E, F>(&self, operation: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<RuntimeError> + Send + 'static,
        F: FnOnce(&Services) -> Result<T, E> + Send + 'static,
    {
        let permit = self.acquire().map_err(E::from)?;
        tokio::task::spawn_blocking(move || operation(&permit))
            .await
            .map_err(|_| E::from(RuntimeError::Worker))?
    }

    /// Run a serialized write closure on a blocking worker and retain runtime
    /// lifetime until it finishes.
    pub(crate) async fn write<T, E, F>(&self, operation: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<RuntimeError> + Send + 'static,
        F: FnOnce(&Services) -> Result<T, E> + Send + 'static,
    {
        let permit = self.acquire().map_err(E::from)?;
        tokio::task::spawn_blocking(move || {
            let _gate = permit
                .write_gate
                .lock()
                .map_err(|_| E::from(RuntimeError::Worker))?;
            operation(&permit)
        })
        .await
        .map_err(|_| E::from(RuntimeError::Worker))?
    }

    /// Acquire a counted operation permit; chat turns keep it for their full
    /// asynchronous lifetime.
    pub(crate) fn acquire(&self) -> Result<Operation, RuntimeError> {
        let owner = self.owner.upgrade().ok_or(RuntimeError::Closed)?;
        let mut life = owner.lifecycle();
        if life.closing {
            return Err(RuntimeError::Closed);
        }
        let services = life.services.clone().ok_or(RuntimeError::Closed)?;
        // A profile may be opened or provisioned before the host executor
        // takes over. Never leave subscribers attached to a dead worker.
        if life
            .core_events
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
        {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                // Register before granting the operation. A commit can complete
                // before the executor polls the relay for the first time.
                let source = services.core.subscribe();
                life.core_events =
                    Some(runtime.spawn(events::relay_core_events(source, services.events.clone())));
            }
        }
        life.active += 1;
        drop(life);
        Ok(Operation {
            services,
            _permit: OperationPermit { owner },
        })
    }
}

/// Counted runtime operation that keeps services alive until completion.
pub(crate) struct Operation {
    services: Arc<Services>,
    // Release this operation's service reference before waking the last-close worker.
    _permit: OperationPermit,
}

impl Deref for Operation {
    type Target = Services;

    fn deref(&self) -> &Self::Target {
        &self.services
    }
}

struct OperationPermit {
    owner: Arc<RuntimeOwner>,
}

impl Drop for OperationPermit {
    fn drop(&mut self) {
        let mut life = self.owner.lifecycle();
        life.active -= 1;
        if life.active == 0 {
            self.owner.idle.notify_all();
        }
    }
}

/// Shared service state for domain modules in this crate.
pub(crate) struct Services {
    pub(crate) core: anima_core::AppCore,
    pub(crate) paths: ProfilePaths,
    pub(crate) login: login::LoginRegistration,
    downloads: downloads::Downloads,
    awareness: awareness::Sessions,
    // A lazy native loader must acquire its own counted read on its worker.
    #[cfg(feature = "whisper-local")]
    pub(crate) handle: RuntimeHandle,
    pub(crate) drafts: drafts::DraftStore,
    pub(crate) scenes: Mutex<scenes::SceneLibrary>,
    sticker_clock: Mutex<stickers::StickerClock>,
    pub(crate) turns: chat::Turns,
    pub(crate) voice: voice::Voice,
    pub(crate) engines: engines::Engines,
    pub(crate) story: story::StoryOperations,
    pub(crate) provider_tools: provider_tools::ProviderTools,
    pub(crate) integrations: integrations::Integrations,
    pub(crate) events: broadcast::Sender<AppEvent>,
    pub(crate) event_log: EventLogService,
    write_gate: Mutex<()>,
    // Field order keeps both locks owned until all profile resources are gone.
    _guard: profile::ProfileGuard,
}

impl Services {
    /// Publish an invalidation without making zero subscribers an error.
    pub(crate) fn publish(&self, event: AppEvent) {
        let _ = self.events.send(event);
    }
}

/// Atomically replace one local file using a private sibling temporary file.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}
