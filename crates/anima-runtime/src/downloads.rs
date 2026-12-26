// SPDX-License-Identifier: MIT
//! Explicit, catalog-pinned model downloads owned by the open profile.
//! A verified cache entry is neither an engine selection nor an inference result.

mod cache;
mod catalog;
mod transfer;

pub(crate) use cache::verify_file;
pub use catalog::{ModelId, ModelInfo};

use crate::{Operation, RuntimeError, RuntimeHandle};
use cache::{Stage, Stamp};
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::watch;
use tokio::task::spawn_blocking;

/// Failure safe for a view. Never forward a path, signed redirect or IO diagnostic.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DownloadError {
    /// Insufficient memory to process the model.
    #[error("Not enough memory for this model.")]
    Memory,
    /// Fetch refused, interrupted or timed out.
    #[error("The model download was interrupted. Check the connection and retry.")]
    Network,
    /// Size or digest did not match the reviewed artifact.
    #[error("The file did not match the published model. Download it again.")]
    Integrity,
    /// The private cache was unsafe, unreadable or unwritable.
    #[error("Check available space and access to the profile cache.")]
    Storage,
    /// The operation stopped before publication.
    #[error("Model operation cancelled.")]
    Cancelled,
    /// Another operation already owns this entry.
    #[error("This model is already being updated.")]
    Busy,
    /// The reviewed model or operation has changed.
    #[error("This model changed. Review its current status first.")]
    Stale,
    /// The profile is closing or closed.
    #[error("The profile is closed.")]
    Closed,
    /// An operation worker stopped unexpectedly.
    #[error("The model operation stopped unexpectedly. Retry.")]
    Worker,
    /// No verified managed file is present.
    #[error("Download the model before using it.")]
    Missing,
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::OutOfMemory => Self::Memory,
            _ => Self::Storage,
        }
    }
}

impl From<RuntimeError> for DownloadError {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Closed => Self::Closed,
            RuntimeError::Worker => Self::Worker,
            RuntimeError::Store => Self::Storage,
        }
    }
}

/// Activity or latest outcome for one managed file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadState {
    /// First local integrity check for this profile session.
    Checking,
    /// No transfer in progress. See [`ModelSnapshot::verified`] for availability.
    Idle,
    /// Bytes written to staging, not yet published, even at the full file size.
    Downloading {
        /// Bytes received out of [`ModelInfo::bytes`].
        received: u64,
    },
    /// Waiting for the stopped transfer to release staging.
    Cancelling,
    /// Removing just the reviewed managed copy.
    Deleting,
    /// Failed operation. A previous verified copy can still be available.
    Failed(DownloadError),
    /// Cancellation completed without publishing a new file.
    Cancelled,
}

/// Authoritative, path-free model status. Receivers never retain a runtime permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelSnapshot {
    /// Selected catalog entry.
    pub id: ModelId,
    /// Identity for this action or receipt, unchanged across its byte updates.
    pub revision: u64,
    /// A published copy passed verification, independently of the latest attempt.
    pub verified: bool,
    /// Current check, transfer or terminal outcome.
    pub state: DownloadState,
}

fn revision() -> u64 {
    // A delayed action cannot target another profile, even after close/reopen.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

struct Slot {
    updates: watch::Sender<ModelSnapshot>,
    // Even an unverified regular file can be explicitly repaired, but only if
    // it hasn't changed between the review and the replacement.
    file: Option<Stamp>,
    active: Option<watch::Sender<bool>>,
    committed: bool,
}

impl Slot {
    fn snapshot(&self) -> ModelSnapshot {
        *self.updates.borrow()
    }

    fn announce(&self, state: DownloadState, verified: bool) {
        self.updates.send_replace(ModelSnapshot {
            revision: revision(),
            verified,
            state,
            ..self.snapshot()
        });
    }
}

#[derive(Default)]
struct Registry {
    closing: bool,
    slots: HashMap<ModelId, Slot>,
}

#[derive(Default)]
pub(super) struct Downloads(Mutex<Registry>);

impl Downloads {
    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn stop(&self) {
        let mut registry = self.lock();
        registry.closing = true;
        for slot in registry.slots.values() {
            if let Some(cancel) = &slot.active {
                if !slot.committed {
                    cancel.send_replace(true);
                }
            }
        }
    }

    pub(super) fn reopen(&self) -> Vec<ModelId> {
        let mut registry = self.lock();
        registry.closing = false;
        registry
            .slots
            .iter()
            .filter_map(|(id, slot)| {
                (slot.snapshot().state == DownloadState::Checking).then_some(*id)
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Inspect,
    Download,
    Delete,
    Verify,
}

// The counted operation travels with the job through network, blocking IO and
// cleanup. Dropping a UI future or its observer never abandons a live writer.
struct Job {
    permit: Operation,
    id: ModelId,
    info: &'static ModelInfo,
    action: Action,
    cancel: watch::Receiver<bool>,
    previous: Option<Stamp>,
    done: bool,
}

impl Job {
    fn begin(
        permit: Operation,
        id: ModelId,
        info: &'static ModelInfo,
        expected: u64,
        action: Action,
    ) -> Result<Self, DownloadError> {
        let mut registry = permit.downloads.lock();
        if registry.closing {
            return Err(DownloadError::Closed);
        }
        let slot = registry.slots.get_mut(&id).ok_or(DownloadError::Stale)?;
        let snapshot = slot.snapshot();
        if snapshot.revision != expected {
            return Err(DownloadError::Stale);
        }
        if slot.active.is_some() || snapshot.state == DownloadState::Checking {
            return Err(DownloadError::Busy);
        }
        let previous = slot.file;
        if !snapshot.verified && action != Action::Download {
            return Err(DownloadError::Missing);
        }
        let (sender, cancel) = watch::channel(false);
        slot.active = Some(sender);
        slot.committed = false;
        match action {
            Action::Download => slot.announce(
                DownloadState::Downloading { received: 0 },
                snapshot.verified,
            ),
            Action::Delete => slot.announce(DownloadState::Deleting, snapshot.verified),
            // A successful Use check must preserve the reviewed UI receipt.
            Action::Verify => {}
            Action::Inspect => unreachable!("inspection starts on first subscription"),
        }
        drop(registry);
        Ok(Self {
            permit,
            id,
            info,
            action,
            cancel,
            previous,
            done: false,
        })
    }

    fn cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    fn check_cancelled(&self) -> Result<(), DownloadError> {
        if self.cancelled() {
            Err(DownloadError::Cancelled)
        } else {
            Ok(())
        }
    }

    // Cancel, quit, rename and unlink have one linearization point. No network,
    // hashing or sync happens under this lock. A won commit drains before close.
    fn commit(
        &self,
        change: impl FnOnce() -> Result<(), DownloadError>,
    ) -> Result<(), DownloadError> {
        let mut registry = self.permit.downloads.lock();
        self.check_cancelled()?;
        let slot = registry
            .slots
            .get_mut(&self.id)
            .ok_or(DownloadError::Stale)?;
        change()?;
        slot.committed = true;
        Ok(())
    }

    fn progress(&self, received: u64) {
        let registry = self.permit.downloads.lock();
        if !self.cancelled() {
            let slot = &registry.slots[&self.id];
            slot.updates.send_replace(ModelSnapshot {
                state: DownloadState::Downloading { received },
                ..slot.snapshot()
            });
        }
    }

    fn complete(self, result: Result<Option<Stamp>, DownloadError>) -> Result<(), DownloadError> {
        self.finish(result, Ok(()))
    }

    fn finish(
        mut self,
        result: Result<Option<Stamp>, DownloadError>,
        durability: io::Result<()>,
    ) -> Result<(), DownloadError> {
        let present = result.unwrap_or_else(|_| cache::current(&self.permit.paths, self.info));
        let mut registry = self.permit.downloads.lock();
        let slot = registry.slots.get_mut(&self.id).expect("admitted model");
        let result = self.check_cancelled().and(result);
        // A failed or cancelled replacement can retain the last good file, never
        // a receipt for a different inode or a file removed behind our back.
        let verified = present.is_some()
            && (result.is_ok()
                || (self.action != Action::Verify
                    && present == self.previous
                    && slot.snapshot().verified));
        slot.active = None;
        slot.file = present;
        let result = result.and(durability.map_err(DownloadError::from));
        match result {
            Ok(()) if self.action == Action::Verify => {}
            Ok(()) => slot.announce(DownloadState::Idle, verified),
            // A failed Quit must resume local checks, not automatically start
            // another transfer. Keep the same watch channel through recovery.
            Err(DownloadError::Cancelled)
                if matches!(self.action, Action::Inspect | Action::Verify) =>
            {
                slot.announce(DownloadState::Checking, false);
            }
            Err(DownloadError::Cancelled) => slot.announce(DownloadState::Cancelled, verified),
            Err(error) => slot.announce(DownloadState::Failed(error), verified),
        }
        self.done = true;
        result
    }

    fn inspect(self) -> Result<(), DownloadError> {
        let first = self.action == Action::Inspect;
        let result = cache::inspect(
            &self.permit.paths,
            self.info,
            first,
            || self.cancelled(),
            None,
        );
        let result = match result {
            Err(DownloadError::Missing) if first => Ok(None),
            Ok(stamp) if !first && Some(stamp) != self.previous => Err(DownloadError::Stale),
            other => other.map(Some),
        };
        self.complete(result)
    }

    fn delete(self) {
        let result = cache::delete(&self, self.previous.expect("reviewed copy"));
        let _ = self.complete(result.map(|()| None));
    }

    fn prepare(self) -> Option<(File, Writer)> {
        let result = self.check_cancelled().and_then(|()| Stage::create(&self));
        match result {
            Ok((stage, file)) => Some((file, Writer { stage, job: self })),
            Err(error) => {
                let _ = self.complete(Err(error));
                None
            }
        }
    }

    async fn download(self) {
        let Ok(Some((file, writer))) = spawn_blocking(move || self.prepare()).await else {
            return;
        };
        let mut output = tokio::fs::File::from_std(file);
        let mut cancel = writer.job.cancel.clone();
        let result = transfer::download(writer.job.info, &mut output, &mut cancel, |bytes| {
            writer.job.progress(bytes)
        })
        .await;
        let file = output.into_std().await;
        let _ = spawn_blocking(move || writer.install(file, result)).await;
    }
}

// Drop staging before releasing the counted permit even on executor teardown.
struct Writer {
    stage: Stage,
    job: Job,
}

impl Writer {
    fn install(self, file: File, transfer: Result<(), DownloadError>) {
        let sealed = transfer.and_then(|()| self.stage.seal(&self.job, file));
        let result = sealed.and_then(|sealed| sealed.publish(&self.job));
        match result {
            Ok((installed, durability)) => {
                let _ = self.job.finish(Ok(Some(installed)), durability);
            }
            Err(error) => {
                let _ = self.job.complete(Err(error));
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if !self.done {
            // A terminated worker must not leave a permanent busy slot.
            if let Some(slot) = self.permit.downloads.lock().slots.get_mut(&self.id) {
                slot.active = None;
                slot.file = None;
                slot.announce(DownloadState::Failed(DownloadError::Worker), false);
            }
        }
    }
}

fn subscription(
    permit: Operation,
    id: ModelId,
    info: &'static ModelInfo,
) -> Result<(watch::Receiver<ModelSnapshot>, Option<Job>), DownloadError> {
    let mut registry = permit.downloads.lock();
    if registry.closing {
        return Err(DownloadError::Closed);
    }
    let slot = registry.slots.entry(id).or_insert_with(|| Slot {
        updates: watch::Sender::new(ModelSnapshot {
            id,
            revision: revision(),
            verified: false,
            state: DownloadState::Checking,
        }),
        file: None,
        active: None,
        committed: false,
    });
    let receiver = slot.updates.subscribe();
    if slot.active.is_some() || slot.snapshot().state != DownloadState::Checking {
        return Ok((receiver, None));
    }
    let (sender, cancel) = watch::channel(false);
    slot.active = Some(sender);
    drop(registry);
    let job = Job {
        permit,
        id,
        info,
        action: Action::Inspect,
        cancel,
        previous: None,
        done: false,
    };
    Ok((receiver, Some(job)))
}

fn observe(
    permit: Operation,
    id: ModelId,
) -> Result<watch::Receiver<ModelSnapshot>, DownloadError> {
    let (receiver, check) = subscription(permit, id, id.info())?;
    if let Some(job) = check {
        spawn_blocking(move || job.inspect());
    }
    Ok(receiver)
}

pub(super) fn resume_checks(handle: &RuntimeHandle, interrupted: Vec<ModelId>) {
    for id in interrupted {
        if let Ok(permit) = handle.acquire() {
            let _ = observe(permit, id);
        }
    }
}

impl RuntimeHandle {
    /// Observe this profile's latest model receipt. First subscription checks disk
    /// locally; reattaching neither starts a download nor cancels a live one.
    pub async fn watch_model(
        &self,
        id: ModelId,
    ) -> Result<watch::Receiver<ModelSnapshot>, DownloadError> {
        observe(self.acquire()?, id)
    }

    /// Admit one explicit download or replacement of the reviewed catalog entry.
    /// The returned admission is not a success receipt: observe [`Self::watch_model`].
    pub async fn start_model_download(
        &self,
        id: ModelId,
        revision: u64,
    ) -> Result<(), DownloadError> {
        let job = Job::begin(self.acquire()?, id, id.info(), revision, Action::Download)?;
        tokio::spawn(job.download());
        Ok(())
    }

    /// Stop only the displayed transfer, even if a retry has since started.
    pub fn cancel_model_download(&self, id: ModelId, revision: u64) -> Result<(), DownloadError> {
        let permit = self.acquire()?;
        let registry = permit.downloads.lock();
        let slot = registry.slots.get(&id).ok_or(DownloadError::Stale)?;
        let snapshot = slot.snapshot();
        if snapshot.revision != revision
            || slot.committed
            || !matches!(snapshot.state, DownloadState::Downloading { .. })
        {
            return Err(DownloadError::Stale);
        }
        slot.active
            .as_ref()
            .ok_or(DownloadError::Stale)?
            .send_replace(true);
        slot.updates.send_replace(ModelSnapshot {
            state: DownloadState::Cancelling,
            ..snapshot
        });
        Ok(())
    }

    /// Admit removal of the confirmed managed copy. Never removes a selected
    /// local file, directory, symlink, or a replacement with a different receipt.
    pub async fn delete_model(&self, id: ModelId, revision: u64) -> Result<(), DownloadError> {
        let job = Job::begin(self.acquire()?, id, id.info(), revision, Action::Delete)?;
        spawn_blocking(move || job.delete());
        Ok(())
    }

    /// Recheck the reviewed copy before explicit use. No engine or settings change.
    pub async fn verify_model(&self, id: ModelId, revision: u64) -> Result<(), DownloadError> {
        let job = Job::begin(self.acquire()?, id, id.info(), revision, Action::Verify)?;
        spawn_blocking(move || job.inspect())
            .await
            .map_err(|_| DownloadError::Worker)?
    }
}

#[cfg(feature = "whisper-local")]
pub(crate) fn verified_whisper_bytes(
    paths: &crate::ProfilePaths,
) -> Result<Vec<u8>, DownloadError> {
    cache::verified_bytes(paths, ModelId::Whisper.info())
}

#[cfg(test)]
pub(crate) const FIXTURE: ModelInfo = ModelInfo {
    name: "Three bytes",
    source: "Local fixture",
    license: "MIT",
    attribution: "Anima",
    format: "Binary",
    bytes: 3,
    filename: "fixture.bin",
    url: "",
    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProfilePaths, Runtime};
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};

    const ID: ModelId = ModelId::Whisper;

    fn seed_file(path: &Path, bytes: &[u8]) {
        let mut dirs = fs::DirBuilder::new();
        let mut file = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            dirs.mode(0o700);
            file.mode(0o600);
        }
        dirs.recursive(true).create(path.parent().unwrap()).unwrap();
        file.create_new(true)
            .write(true)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    struct Profile {
        runtime: Runtime,
        handle: RuntimeHandle,
        paths: ProfilePaths,
        target: PathBuf,
        part: PathBuf,
        _directory: tempfile::TempDir,
    }

    impl Profile {
        fn open() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let paths = ProfilePaths::preview(directory.path()).unwrap();
            let target = paths
                .managed_model_path(ID)
                .with_file_name(FIXTURE.filename);
            let part = target.with_file_name(".fixture.bin.part");
            let runtime = Runtime::open(paths.clone()).unwrap();
            let handle = runtime.handle();
            Self {
                runtime,
                handle,
                paths,
                target,
                part,
                _directory: directory,
            }
        }

        fn seed(&self) {
            seed_file(&self.target, b"abc");
        }

        fn inspect(&self) -> watch::Receiver<ModelSnapshot> {
            let (receiver, job) =
                subscription(self.handle.acquire().unwrap(), ID, &FIXTURE).unwrap();
            let _ = job.unwrap().inspect();
            receiver
        }

        fn begin(&self, receiver: &watch::Receiver<ModelSnapshot>, action: Action) -> Job {
            let revision = receiver.borrow().revision;
            Job::begin(
                self.handle.acquire().unwrap(),
                ID,
                &FIXTURE,
                revision,
                action,
            )
            .unwrap()
        }

        fn stage(&self, receiver: &watch::Receiver<ModelSnapshot>, bytes: &[u8]) -> (File, Writer) {
            let (mut file, writer) = self.begin(receiver, Action::Download).prepare().unwrap();
            file.write_all(bytes).unwrap();
            writer.job.progress(bytes.len() as u64);
            (file, writer)
        }
    }

    #[tokio::test]
    async fn install_reopen_and_same_size_tamper_recheck_the_bytes_used_by_whisper() {
        let profile = Profile::open();
        let updates = profile.inspect();
        assert!(!updates.borrow().verified);
        let (file, writer) = profile.stage(&updates, b"abc");
        assert!(!profile.target.exists());
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE),
            Err(DownloadError::Missing)
        );
        let progress = *updates.borrow();
        assert_eq!(progress.state, DownloadState::Downloading { received: 3 });
        assert!(!progress.verified);
        drop(updates);
        writer.install(file, Ok(()));
        let attached = profile.handle.watch_model(ID).await.unwrap();
        let installed = *attached.borrow();
        assert!(installed.verified);
        assert_eq!(installed.state, DownloadState::Idle);
        assert!(installed.revision > progress.revision);
        assert!(!profile.part.exists());
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE).unwrap(),
            b"abc"
        );
        profile.begin(&attached, Action::Verify).inspect().unwrap();
        assert_eq!(*attached.borrow(), installed);
        profile.runtime.shutdown().await.unwrap();
        let reopened = Runtime::open(profile.paths.clone()).unwrap();
        let (again, job) =
            subscription(reopened.handle().acquire().unwrap(), ID, &FIXTURE).unwrap();
        job.unwrap().inspect().unwrap();
        assert!(again.borrow().verified);
        assert_eq!(
            reopened.handle().delete_model(ID, installed.revision).await,
            Err(DownloadError::Stale)
        );
        fs::write(&profile.target, b"xyz").unwrap();
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE),
            Err(DownloadError::Integrity)
        );
        let revision = again.borrow().revision;
        let verify = Job::begin(
            reopened.handle().acquire().unwrap(),
            ID,
            &FIXTURE,
            revision,
            Action::Verify,
        )
        .unwrap();
        assert_eq!(verify.inspect(), Err(DownloadError::Integrity));
        assert!(!again.borrow().verified);
        assert_eq!(
            again.borrow().state,
            DownloadState::Failed(DownloadError::Integrity)
        );
        assert_eq!(fs::read(&profile.target).unwrap(), b"xyz");
        reopened.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_or_corrupt_replacement_keeps_previous_bytes() {
        let profile = Profile::open();
        profile.seed();
        let updates = profile.inspect();
        let original = cache::current(&profile.paths, &FIXTURE).unwrap();
        let (file, Writer { stage, job }) = profile.stage(&updates, b"abc");
        let sealed = stage.seal(&job, file).unwrap();
        let active = updates.borrow().revision;
        assert_eq!(
            profile.handle.start_model_download(ID, active).await,
            Err(DownloadError::Busy)
        );
        profile.handle.cancel_model_download(ID, active).unwrap();
        assert_eq!(updates.borrow().state, DownloadState::Cancelling);
        assert!(matches!(
            sealed.publish(&job),
            Err(DownloadError::Cancelled)
        ));
        assert_eq!(
            job.complete(Err(DownloadError::Cancelled)),
            Err(DownloadError::Cancelled)
        );
        assert_eq!(updates.borrow().state, DownloadState::Cancelled);
        assert!(updates.borrow().verified);
        assert!(!profile.part.exists());
        for (bytes, result, failure) in [
            (
                &b"ab"[..],
                Err(DownloadError::Network),
                DownloadError::Network,
            ),
            (b"xyz", Ok(()), DownloadError::Integrity),
            (b"abcd", Ok(()), DownloadError::Integrity),
        ] {
            let (file, writer) = profile.stage(&updates, bytes);
            assert_eq!(
                profile.handle.cancel_model_download(ID, active),
                Err(DownloadError::Stale)
            );
            writer.install(file, result);
            assert_eq!(updates.borrow().state, DownloadState::Failed(failure));
            assert!(updates.borrow().verified);
            assert!(cache::current(&profile.paths, &FIXTURE) == Some(original));
            assert_eq!(fs::read(&profile.target).unwrap(), b"abc");
            assert!(!profile.part.exists());
        }
        profile.begin(&updates, Action::Delete).delete();
        assert_eq!(updates.borrow().state, DownloadState::Idle);
        assert!(!updates.borrow().verified);
        assert!(!profile.target.exists());
        profile.runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stale_delete_and_replace_never_touch_changed_files() {
        let profile = Profile::open();
        profile.seed();
        let updates = profile.inspect();
        let delete = profile.begin(&updates, Action::Delete);
        let first = profile.target.with_extension("first");
        fs::rename(&profile.target, &first).unwrap();
        seed_file(&profile.target, b"xxx");
        delete.delete();
        assert_eq!(
            updates.borrow().state,
            DownloadState::Failed(DownloadError::Stale)
        );
        assert!(!updates.borrow().verified);
        assert_eq!(fs::read(&profile.target).unwrap(), b"xxx");
        fs::rename(&profile.target, profile.target.with_extension("second")).unwrap();
        seed_file(&profile.target, b"yyy");
        assert!(profile
            .begin(&updates, Action::Download)
            .prepare()
            .is_none());
        assert_eq!(
            updates.borrow().state,
            DownloadState::Failed(DownloadError::Stale)
        );
        assert_eq!(fs::read(&profile.target).unwrap(), b"yyy");
        let (file, Writer { stage, job }) = profile.stage(&updates, b"abc");
        let sealed = stage.seal(&job, file).unwrap();
        fs::rename(&profile.part, profile.part.with_extension("swapped")).unwrap();
        seed_file(&profile.part, b"zzz");
        assert!(matches!(sealed.publish(&job), Err(DownloadError::Stale)));
        let _ = job.complete(Err(DownloadError::Stale));
        assert_eq!(fs::read(&profile.part).unwrap(), b"zzz");
        assert_eq!(fs::read(&profile.target).unwrap(), b"yyy");
        let (file, writer) = profile.stage(&updates, b"abc");
        writer.install(file, Ok(()));
        assert!(updates.borrow().verified);
        assert_eq!(fs::read(&profile.target).unwrap(), b"abc");
        assert_eq!(fs::read(first).unwrap(), b"abc");
        profile.runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn directory_sync_failure_reports_storage_but_keeps_the_checked_install() {
        let profile = Profile::open();
        profile.seed();
        let updates = profile.inspect();
        let (file, Writer { stage, job }) = profile.stage(&updates, b"abc");
        let (installed, durable) = stage.seal(&job, file).unwrap().publish(&job).unwrap();
        durable.unwrap();
        let active = updates.borrow().revision;
        assert_eq!(
            profile.handle.cancel_model_download(ID, active),
            Err(DownloadError::Stale)
        );
        assert_eq!(
            job.finish(Ok(Some(installed)), Err(io::ErrorKind::Other.into())),
            Err(DownloadError::Storage)
        );
        assert_eq!(
            updates.borrow().state,
            DownloadState::Failed(DownloadError::Storage)
        );
        assert!(updates.borrow().verified);
        profile.begin(&updates, Action::Verify).inspect().unwrap();
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE).unwrap(),
            b"abc"
        );
        profile.runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_fences_finishing_job_and_releases_profile() {
        let profile = Profile::open();
        let updates = profile.inspect();
        let (file, Writer { stage, job }) = profile.stage(&updates, b"abc");
        let sealed = stage.seal(&job, file).unwrap();
        // Poll shutdown through its synchronous admission fence before publish.
        let (closed, ()) = tokio::join!(biased; profile.runtime.shutdown(), async move {
            assert!(matches!(sealed.publish(&job), Err(DownloadError::Cancelled)));
            let _ = job.complete(Err(DownloadError::Cancelled));
        });
        closed.unwrap();
        assert!(!profile.part.exists() && !profile.target.exists());
        assert_eq!(updates.borrow().state, DownloadState::Cancelled);
        assert!(updates.has_changed().is_err());
        let revision = updates.borrow().revision;
        assert_eq!(
            profile.handle.start_model_download(ID, revision).await,
            Err(DownloadError::Closed)
        );
        let reopened = Runtime::open(profile.paths.clone()).unwrap();
        reopened.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_quit_restarts_interrupted_disk_check_on_the_same_observer() {
        let profile = Profile::open();
        let draft = profile.paths.support.join("composer_drafts.json");
        fs::write(&draft, b"unreadable").unwrap();
        profile
            .handle
            .set_draft("session", "keep".into())
            .await
            .unwrap();
        let target = profile.paths.managed_model_path(ID);
        seed_file(&target, b"invalid");
        let (mut updates, job) =
            subscription(profile.handle.acquire().unwrap(), ID, ID.info()).unwrap();
        let (closed, interrupted) =
            tokio::join!(biased; profile.runtime.shutdown(), async move { job.unwrap().inspect() });
        assert!(closed.is_err());
        assert_eq!(interrupted, Err(DownloadError::Cancelled));
        let observed = *tokio::time::timeout(
            std::time::Duration::from_secs(5),
            updates.wait_for(|s| s.state != DownloadState::Checking),
        )
        .await
        .expect("interrupted observer must resume")
        .unwrap();
        assert_eq!(
            observed.state,
            DownloadState::Failed(DownloadError::Integrity)
        );
        assert!(!observed.verified);
        assert_eq!(fs::read(&target).unwrap(), b"invalid");
        fs::remove_file(draft).unwrap();
        profile.runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn first_watch_removes_only_its_orphan_and_isolates_shared_cache_roots() {
        let profile = Profile::open();
        profile.seed();
        seed_file(&profile.part, b"unfinished");
        let unrelated = profile.part.with_file_name("other.part");
        fs::write(&unrelated, b"mine").unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut paths = ProfilePaths::preview(other.path()).unwrap();
        paths.cache.clone_from(&profile.paths.cache);
        let second = Runtime::open(paths).unwrap();
        let (foreign, job) =
            subscription(second.handle().acquire().unwrap(), ID, &FIXTURE).unwrap();
        job.unwrap().inspect().unwrap();
        assert!(!foreign.borrow().verified);
        assert!(profile.part.exists());
        assert!(profile.inspect().borrow().verified);
        assert!(!profile.part.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"mine");
        second.shutdown().await.unwrap();
        profile.runtime.shutdown().await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn linked_staging_target_and_redirected_root_are_not_managed_files() {
        use std::os::unix::fs::symlink;
        let profile = Profile::open();
        profile.seed();
        let external = profile.paths.support.join("local.bin");
        seed_file(&external, b"abc");
        symlink(&external, &profile.part).unwrap();
        let updates = profile.inspect();
        assert_eq!(
            updates.borrow().state,
            DownloadState::Failed(DownloadError::Storage)
        );
        assert!(profile
            .begin(&updates, Action::Download)
            .prepare()
            .is_none());
        assert!(profile.part.is_symlink());
        fs::remove_file(&profile.part).unwrap();
        fs::remove_file(&profile.target).unwrap();
        fs::hard_link(&external, &profile.target).unwrap();
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE),
            Err(DownloadError::Storage)
        );
        assert!(profile
            .begin(&updates, Action::Download)
            .prepare()
            .is_none());
        fs::remove_file(&profile.target).unwrap();
        symlink(&external, &profile.target).unwrap();
        assert_eq!(
            cache::verified_bytes(&profile.paths, &FIXTURE),
            Err(DownloadError::Storage)
        );
        let moved = profile.paths.cache.with_file_name("moved");
        fs::rename(&profile.paths.cache, &moved).unwrap();
        symlink(&moved, &profile.paths.cache).unwrap();
        assert!(profile
            .begin(&updates, Action::Download)
            .prepare()
            .is_none());
        assert_eq!(
            updates.borrow().state,
            DownloadState::Failed(DownloadError::Storage)
        );
        assert_eq!(fs::read(external).unwrap(), b"abc");
        profile.runtime.shutdown().await.unwrap();
    }
}
