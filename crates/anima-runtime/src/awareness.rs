// SPDX-License-Identifier: MIT
//! Explicit, short-lived previews of compositor-reported active applications.
//!
//! One connection supplies both the immutable picker and its authorized preview.
//! No source identity, grant or observation enters settings or the event stream.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;

use crate::RuntimeHandle;

mod policy;
#[cfg(target_os = "linux")]
mod wayland;

pub use policy::{Exclusions, InvalidExclusions};

#[cfg(any(target_os = "linux", test))]
const MAX_LABEL_BYTES: usize = 128;
#[cfg(any(target_os = "linux", test))]
const MAX_SOURCES: usize = 288;
const PREVIEW_LIMIT: Duration = Duration::from_secs(5 * 60);

// Linux's Instant stops during system suspend. Consent must not, even when
// the first code to run after resume is a view reading a previous result.
#[cfg(target_os = "linux")]
type Moment = Duration;
#[cfg(not(target_os = "linux"))]
type Moment = std::time::Instant;

fn now() -> Moment {
    #[cfg(target_os = "linux")]
    {
        use rustix::time::{clock_gettime, ClockId};
        Duration::try_from(clock_gettime(ClockId::Boottime)).expect("nonnegative boot time")
    }
    #[cfg(not(target_os = "linux"))]
    {
        Moment::now()
    }
}

/// What the compositor can identify for this preview.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceKind {
    /// Eligible active applications on one output.
    Display,
    /// One unambiguous application window.
    Window,
}

/// Display-only picker row. A label is never an address or a grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScreenSource {
    /// How narrowly this choice limits observations.
    pub kind: SourceKind,
    /// A safe product name or display connector, never a window title.
    pub label: String,
}

/// A choice in exactly one immutable picker. Only explicit Start authorizes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScreenChoice {
    revision: u64,
    index: usize,
}

/// User-safe outcomes without transport errors or unfiltered metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ScreenError {
    /// Access was explicitly refused.
    #[error("Screen metadata access was denied.")]
    Denied,
    /// The platform or compositor lacks the required protocol.
    #[error("This desktop does not support screen awareness.")]
    Unsupported,
    /// No usable connection or worker was available.
    #[error("Screen awareness is unavailable.")]
    Unavailable,
    /// Discovery, the picker or the authorized preview expired.
    #[error("Screen awareness timed out. List sources again.")]
    Timeout,
    /// The source or its identity could no longer be verified.
    #[error("The screen source was lost. List sources again.")]
    Lost,
    /// Another picker or preview is open in the profile.
    #[error("A screen session is already open.")]
    Busy,
    /// The profile is closing or closed.
    #[error("The profile is closed.")]
    Closed,
    /// The choice cannot authorize this picker.
    #[error("This screen choice is no longer valid.")]
    Stale,
}

/// Latest local preview state. No history is kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScreenSnapshot {
    /// Discovering eligible sources after an explicit request.
    Listing,
    /// An immutable picker; no preview has been authorized.
    Sources(Arc<[ScreenSource]>),
    /// Discovery succeeded but no eligible, unambiguous sources were found.
    Empty,
    /// Authorized, without a current eligible observation.
    Waiting,
    /// A safe product name reported active within the authorized scope.
    Active(String),
    /// Discovery or observation ended without a usable result.
    Failed(ScreenError),
    /// The user or runtime disconnected and cleared this preview.
    Stopped,
}

impl ScreenSnapshot {
    /// Whether another preview would require a new request.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Empty | Self::Failed(_) | Self::Stopped)
    }
}

/// Coalescing invalidations only. A stalled view cannot hold a watch read lock
/// across expiry or cancellation, or consume a queued observation after Stop.
pub struct ScreenChanges(watch::Receiver<()>);

impl ScreenChanges {
    /// Wait for a change, then reread the lease. The final change closes the stream.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.0.changed().await
    }
}

/// The sole user-facing owner of one picker and preview. Drop revokes it.
#[must_use = "dropping the screen session disconnects it"]
pub struct ScreenSession(Arc<Observer>);

impl ScreenSession {
    /// Subscribe before reading the initial snapshot to avoid missing a change.
    pub fn subscribe(&self) -> ScreenChanges {
        ScreenChanges(match &self.0.state().changes {
            Some(changes) => changes.subscribe(),
            None => watch::channel(()).1,
        })
    }

    /// Read the current state, including expiry, without contacting the desktop.
    pub fn snapshot(&self) -> ScreenSnapshot {
        self.0.state().snapshot.clone()
    }

    /// Select a row without granting permission or extending its lifetime.
    pub fn choice(&self, index: usize) -> Option<ScreenChoice> {
        let state = self.0.state();
        let ScreenSnapshot::Sources(rows) = &state.snapshot else {
            return None;
        };
        rows.get(index).map(|_| ScreenChoice {
            revision: self.0.revision,
            index,
        })
    }

    /// Authorize one current choice, once, for at most five minutes. Success
    /// means waiting for a fresh observation, not that an application is active.
    pub fn authorize(&self, choice: ScreenChoice) -> Result<(), ScreenError> {
        let deadline = now() + PREVIEW_LIMIT;
        let mut state = self.0.state();
        if choice.revision != self.0.revision {
            return Err(ScreenError::Stale);
        }
        let rows = match &state.snapshot {
            ScreenSnapshot::Sources(rows) => rows,
            ScreenSnapshot::Failed(error) => return Err(*error),
            _ => return Err(ScreenError::Stale),
        };
        state.selected = Some((choice.index, rows[choice.index].clone()));
        state.deadline = deadline;
        state.publish(ScreenSnapshot::Waiting);
        Ok(())
    }

    /// Synchronously revoke consent and erase the current picker or observation.
    pub fn stop(&self) {
        self.0.stop();
    }
}

impl Drop for ScreenSession {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Observer {
    revision: u64,
    state: Mutex<State>,
}

struct State {
    snapshot: ScreenSnapshot,
    selected: Option<(usize, ScreenSource)>,
    deadline: Moment,
    changes: Option<watch::Sender<()>>,
}

impl State {
    fn publish(&mut self, next: ScreenSnapshot) {
        let Some(changes) = &self.changes else {
            return; // Terminal outcomes cannot be replaced by late work or Drop.
        };
        if self.snapshot == next {
            return;
        }
        self.snapshot = next;
        changes.send_replace(());
        if self.snapshot.is_terminal() {
            self.selected = None;
            self.changes = None;
        }
    }
}

impl Observer {
    // Both the desktop worker's cancellation checks and all UI operations pass
    // through this fence. A stalled UI cannot leave a picker or grant armed.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.snapshot.is_terminal() && now() >= state.deadline {
            state.publish(ScreenSnapshot::Failed(ScreenError::Timeout));
        }
        state
    }

    fn stop(&self) {
        self.state().publish(ScreenSnapshot::Stopped);
    }
}

#[cfg(any(target_os = "linux", test))]
impl Observer {
    fn new() -> Result<Arc<Self>, ScreenError> {
        use std::sync::atomic::{AtomicU64, Ordering};

        // Choices can outlive their profile. Never recycle even a closed or
        // expired picker's identity when the same labels appear on reopening.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let revision = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| ScreenError::Unavailable)?;
        Ok(Arc::new(Self {
            revision,
            state: Mutex::new(State {
                snapshot: ScreenSnapshot::Listing,
                selected: None,
                deadline: now() + Duration::from_secs(10),
                changes: Some(watch::channel(()).0),
            }),
        }))
    }

    fn cancelled(&self) -> bool {
        self.state().snapshot.is_terminal()
    }

    fn list(&self, sources: Vec<ScreenSource>) -> bool {
        let deadline = now() + Duration::from_secs(60);
        let mut state = self.state();
        if state.snapshot != ScreenSnapshot::Listing {
            return false;
        }
        if sources.is_empty() {
            state.publish(ScreenSnapshot::Empty);
            return false;
        }
        if sources.len() > MAX_SOURCES || sources.iter().any(|row| !valid_label(&row.label)) {
            state.publish(ScreenSnapshot::Failed(ScreenError::Unavailable));
            return false;
        }
        state.deadline = deadline;
        state.publish(ScreenSnapshot::Sources(sources.into()));
        true
    }

    fn authorized(&self) -> Option<usize> {
        self.state().selected.as_ref().map(|(index, _)| *index)
    }

    fn focus(&self, product: Option<&'static str>) {
        let mut state = self.state();
        let Some((_, source)) = &state.selected else {
            return;
        };
        let next = match product {
            None => ScreenSnapshot::Waiting,
            Some(name)
                if valid_label(name)
                    && (source.kind == SourceKind::Display || name == source.label) =>
            {
                ScreenSnapshot::Active(name.into())
            }
            Some(_) => ScreenSnapshot::Failed(ScreenError::Lost),
        };
        state.publish(next);
    }

    fn fail(&self, error: ScreenError) {
        self.state().publish(ScreenSnapshot::Failed(error));
    }
}

#[cfg(any(target_os = "linux", test))]
fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL_BYTES && !label.chars().any(char::is_control)
}

#[derive(Default)]
pub(super) struct Sessions(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    closing: bool,
    current: Option<Request>,
}

struct Request {
    observer: Arc<Observer>,
    #[cfg(any(target_os = "linux", test))]
    pending: Option<Observe>,
}

impl Sessions {
    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn stop(&self) {
        let mut registry = self.registry();
        registry.closing = true;
        if let Some(request) = registry.current.take() {
            request.observer.stop();
        }
    }

    pub(super) fn reopen(&self) {
        // A failed draft flush permits a new request, never reinstates the old one.
        self.registry().closing = false;
    }
}

impl RuntimeHandle {
    /// Explicitly request a picker, not an active preview. Discovery is limited
    /// to ten seconds and the returned list expires after sixty seconds. No
    /// screen worker or compositor connection exists just by opening a profile.
    pub fn list_screen_sources(
        &self,
        exclusions: Exclusions,
    ) -> Result<ScreenSession, ScreenError> {
        #[cfg(target_os = "linux")]
        {
            self.start_screen_session(move |observer| wayland::run(observer, exclusions))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = exclusions;
            Err(ScreenError::Unsupported)
        }
    }

    #[cfg(any(target_os = "linux", test))]
    fn start_screen_session(
        &self,
        observe: impl FnOnce(&Observer) -> Result<(), ScreenError> + Send + 'static,
    ) -> Result<ScreenSession, ScreenError> {
        let permit = self.acquire().map_err(|_| ScreenError::Closed)?;
        let mut registry = permit.awareness.registry();
        if registry.closing {
            return Err(ScreenError::Closed);
        }
        if let Some(request) = &registry.current {
            if !request.observer.cancelled() {
                return Err(ScreenError::Busy);
            }
        }
        let observer = Observer::new()?;
        let previous = registry.current.replace(Request {
            observer: Arc::clone(&observer),
            pending: Some(Box::new(observe)),
        });
        drop(registry);
        if previous.is_none() {
            // A dedicated blocking worker cannot starve the host executor or
            // sit behind the shutdown task waiting for this operation permit.
            let worker = Worker {
                permit,
                drained: false,
            };
            std::thread::Builder::new()
                .name("anima-screen".into())
                .spawn(move || worker.run())
                .map_err(|_| ScreenError::Unavailable)?;
        }
        Ok(ScreenSession(observer))
    }
}

#[cfg(any(target_os = "linux", test))]
type Observe = Box<dyn FnOnce(&Observer) -> Result<(), ScreenError> + Send>;

// A quick Stop → List can arrive while the previous connection is tearing
// down. Keep at most one pending request and never open two connections.
#[cfg(any(target_os = "linux", test))]
struct Worker {
    permit: crate::Operation,
    drained: bool,
}

#[cfg(any(target_os = "linux", test))]
impl Worker {
    fn run(mut self) {
        loop {
            let (observer, observe) = {
                let mut registry = self.permit.awareness.registry();
                let pending = registry.current.as_mut().and_then(|request| {
                    request
                        .pending
                        .take()
                        .map(|observe| (Arc::clone(&request.observer), observe))
                });
                let Some(pending) = pending else {
                    registry.current = None;
                    self.drained = true;
                    return;
                };
                pending
            };
            if !observer.cancelled() {
                // A normal return is only expected after revocation or Empty.
                let result = observe(&observer);
                observer.fail(result.err().unwrap_or(ScreenError::Lost));
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl Drop for Worker {
    fn drop(&mut self) {
        // Thread creation failed or the worker unwound. Do not strand a picker
        // or a relist queued during teardown without a live worker.
        if !self.drained {
            if let Some(request) = self.permit.awareness.registry().current.take() {
                request.observer.fail(ScreenError::Unavailable);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OpenError, ProfilePaths, Runtime};
    use futures_util::FutureExt;
    use std::sync::mpsc;
    use tokio::sync::oneshot;

    fn window() -> ScreenSource {
        ScreenSource {
            kind: SourceKind::Window,
            label: "Firefox".into(),
        }
    }

    fn picker() -> ScreenSession {
        let lease = ScreenSession(Observer::new().unwrap());
        assert!(lease.0.list(vec![window()]));
        lease
    }

    #[test]
    fn choosing_never_grants_and_only_a_matching_observation_activates() {
        let lease = picker();
        let choice = lease.choice(0).unwrap();
        assert_eq!(lease.choice(1), None);
        assert_eq!(lease.0.authorized(), None);
        lease.0.focus(Some("Firefox"));
        assert_eq!(
            lease.snapshot(),
            ScreenSnapshot::Sources(vec![window()].into())
        );
        lease.authorize(choice).unwrap();
        assert_eq!(lease.0.authorized(), Some(0));
        assert_eq!(lease.snapshot(), ScreenSnapshot::Waiting);
        assert_eq!(lease.authorize(choice), Err(ScreenError::Stale));
        lease.0.focus(Some("Firefox"));
        assert_eq!(lease.snapshot(), ScreenSnapshot::Active("Firefox".into()));
        lease.0.focus(None);
        assert_eq!(lease.snapshot(), ScreenSnapshot::Waiting);
        lease.0.focus(Some("Chromium"));
        assert_eq!(lease.snapshot(), ScreenSnapshot::Failed(ScreenError::Lost));
        assert_eq!(lease.0.authorized(), None);
    }

    #[test]
    fn stop_erases_and_old_choices_cannot_authorize_a_new_listing() {
        let first = picker();
        let mut updates = first.subscribe();
        let old = first.choice(0).unwrap();
        first.authorize(old).unwrap();
        first.0.focus(Some("Firefox"));
        first.stop();
        first.0.focus(Some("Firefox"));
        first.0.fail(ScreenError::Denied);
        assert!(updates.changed().now_or_never().unwrap().is_ok());
        assert_eq!(first.snapshot(), ScreenSnapshot::Stopped);
        assert!(updates.changed().now_or_never().unwrap().is_err());
        assert_eq!(first.0.authorized(), None);

        let second = picker();
        assert_eq!(second.authorize(old), Err(ScreenError::Stale));
        assert_eq!(second.0.authorized(), None);
        second.authorize(second.choice(0).unwrap()).unwrap();
        let observer = Arc::clone(&second.0);
        drop(second);
        assert!(observer.cancelled());
        assert_eq!(observer.authorized(), None);
    }

    #[test]
    fn empty_denied_and_lost_are_distinct_terminal_results() {
        let empty = ScreenSession(Observer::new().unwrap());
        assert!(!empty.0.list(Vec::new()));
        empty.0.fail(ScreenError::Lost);
        assert_eq!(empty.snapshot(), ScreenSnapshot::Empty);
        let denied = ScreenSession(Observer::new().unwrap());
        denied.0.fail(ScreenError::Denied);
        assert!(!denied.0.list(vec![window()]));
        assert_eq!(
            denied.snapshot(),
            ScreenSnapshot::Failed(ScreenError::Denied)
        );
        let lost = picker();
        let choice = lost.choice(0).unwrap();
        lost.0.fail(ScreenError::Lost);
        assert_eq!(lost.authorize(choice), Err(ScreenError::Lost));
        assert_eq!(lost.snapshot(), ScreenSnapshot::Failed(ScreenError::Lost));
    }

    #[test]
    fn expired_picker_and_grant_reject_late_results() {
        let timed_out = ScreenSnapshot::Failed(ScreenError::Timeout);
        let discovery = ScreenSession(Observer::new().unwrap());
        // Moving just this lease's deadline back simulates a suspend jump
        // without sleeping or changing any other test's clock.
        discovery.0.state().deadline -= Duration::from_secs(10);
        assert!(!discovery.0.list(vec![window()]));
        assert_eq!(discovery.snapshot(), timed_out);

        let listed = picker();
        let selected = listed.choice(0).unwrap();
        listed.0.state().deadline -= Duration::from_secs(60);
        assert_eq!(listed.authorize(selected), Err(ScreenError::Timeout));
        assert_eq!(listed.choice(0), None);
        assert_eq!(listed.snapshot(), timed_out);

        let active = picker();
        active.authorize(active.choice(0).unwrap()).unwrap();
        active.0.focus(Some("Firefox"));
        let mut updates = active.subscribe();
        active.0.state().deadline -= Duration::from_secs(300);
        // The worker notices expiry even if the UI never polls the watch.
        assert!(active.0.cancelled());
        active.0.focus(Some("Firefox"));
        assert_eq!(active.0.authorized(), None);
        assert!(updates.changed().now_or_never().unwrap().is_ok());
        assert_eq!(active.snapshot(), timed_out);

        // Conversely the first view read after resume must not render stale
        // names even before the worker has had a chance to check cancellation.
        let resumed = picker();
        resumed.authorize(resumed.choice(0).unwrap()).unwrap();
        resumed.0.focus(Some("Firefox"));
        assert_eq!(resumed.snapshot(), ScreenSnapshot::Active("Firefox".into()));
        resumed.0.state().deadline -= Duration::from_secs(300);
        assert_eq!(resumed.snapshot(), timed_out);
        assert_eq!(resumed.0.authorized(), None);
    }

    #[tokio::test]
    async fn relisting_never_overlaps_or_connects_a_superseded_picker() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let (entered, started) = oneshot::channel();
        let (release, resume) = mpsc::channel();
        let first = handle
            .start_screen_session(move |_| {
                entered.send(()).unwrap();
                resume.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.await.unwrap();
        assert!(matches!(
            handle.start_screen_session(|_| Ok(())),
            Err(ScreenError::Busy)
        ));
        first.stop();
        let (stale, called) = oneshot::channel();
        let queued = handle
            .start_screen_session(move |_| {
                stale.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        queued.0.state().deadline -= Duration::from_secs(10);
        let current = handle
            .start_screen_session(|observer| {
                observer.list(Vec::new());
                Ok(())
            })
            .unwrap();
        assert_eq!(current.snapshot(), ScreenSnapshot::Listing);
        assert_eq!(
            queued.snapshot(),
            ScreenSnapshot::Failed(ScreenError::Timeout)
        );
        assert!(called.now_or_never().unwrap().is_err());
        let mut changes = current.subscribe();
        release.send(()).unwrap();
        changes.changed().await.unwrap();
        assert_eq!(current.snapshot(), ScreenSnapshot::Empty);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_cancels_in_flight_discovery_before_releasing_the_profile() {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let (entered, started) = oneshot::channel();
        let (release, resume) = mpsc::channel();
        let (report, result) = oneshot::channel();
        let lease = handle
            .start_screen_session(move |observer| {
                entered.send(()).unwrap();
                resume.recv().unwrap();
                report
                    .send((observer.cancelled(), observer.list(vec![window()])))
                    .unwrap();
                Ok(())
            })
            .unwrap();
        started.await.unwrap();
        let mut shutdown = std::pin::pin!(runtime.shutdown());
        assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
        assert_eq!(lease.snapshot(), ScreenSnapshot::Stopped);
        assert!(matches!(
            Runtime::open(paths.clone()),
            Err(OpenError::InUse)
        ));
        assert!(matches!(
            handle.start_screen_session(|_| Ok(())),
            Err(ScreenError::Closed)
        ));
        release.send(()).unwrap();
        assert_eq!(result.await.unwrap(), (true, false));
        shutdown.await.unwrap();
        assert_eq!(lease.snapshot(), ScreenSnapshot::Stopped);
        let reopened = Runtime::open(paths).unwrap();
        reopened.shutdown().await.unwrap();
    }
}
