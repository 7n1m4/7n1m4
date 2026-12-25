// SPDX-License-Identifier: MIT

//! Bounded writes and process ownership for external ACP and MCP programs.

use std::io::{self, Write};
use std::process::{Child, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);

/// The sole owner of a spawned child, including during fallible pipe setup.
pub struct PeerChild(Child);

impl PeerChild {
    /// Take the child's pipes. The caller directs stderr to the null device.
    pub fn attach(child: Child) -> io::Result<(Self, ChildStdout, Arc<Writer>)> {
        let mut owner = Self(child);
        let mut stdin = owner
            .0
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let stdout = owner
            .0
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?;
        // One cancellation plus up to eight pending permission denials must fit.
        let (sender, commands) = mpsc::sync_channel::<Option<WriteCommand>>(16);
        let writer = Arc::new(Writer {
            sender,
            failed: AtomicBool::new(false),
            stop: OnceLock::new(),
        });
        let queue = Arc::downgrade(&writer);
        std::thread::Builder::new()
            .name("peer-stdin".into())
            .spawn(move || {
                while let Ok(Some(command)) = commands.recv() {
                    if queue.upgrade().is_none_or(|writer| writer.closed()) {
                        break;
                    }
                    if stdin
                        .write_all(command.line.as_bytes())
                        .and_then(|()| stdin.flush())
                        .is_err()
                    {
                        if let Some(writer) = queue.upgrade() {
                            writer.close();
                        }
                        break;
                    }
                    if let Some(done) = command.done {
                        let _ = done.send(());
                    }
                }
            })?;
        Ok((owner, stdout, writer))
    }

    /// The OS process identifier of the owned child.
    pub fn id(&self) -> u32 {
        self.0.id()
    }

    /// Wait for natural termination when the caller expects the peer to exit.
    pub fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.0.wait()
    }
}

impl Drop for PeerChild {
    fn drop(&mut self) {
        // Never depend on a successful pipe write to stop the child.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct WriteCommand {
    line: String,
    done: Option<mpsc::Sender<()>>,
}

/// One ordered, bounded queue for all writes, including reader-initiated replies.
pub struct Writer {
    sender: SyncSender<Option<WriteCommand>>,
    failed: AtomicBool,
    stop: OnceLock<Arc<AtomicBool>>,
}

impl Writer {
    /// Register the owning runtime's one-way stop signal before initialization.
    pub fn set_stop(&self, stop: Arc<AtomicBool>) {
        let _ = self.stop.set(stop);
    }

    /// Fail queued and future writes. No pipe I/O or reader lock is needed.
    pub fn close(&self) {
        self.failed.store(true, Ordering::Release);
        // A reader blocked on inherited stdout may still hold a sender. Wake
        // the idle writer; a full queue already guarantees it observes failure.
        let _ = self.sender.try_send(None);
    }

    /// Whether the child must be retired rather than reused after a partial write.
    pub fn closed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
            || self
                .stop
                .get()
                .is_some_and(|stop| stop.load(Ordering::Acquire))
    }

    fn enqueue(&self, command: WriteCommand) -> Result<(), RecvTimeoutError> {
        if self.closed() {
            return Err(RecvTimeoutError::Disconnected);
        }
        self.sender.try_send(Some(command)).map_err(|_| {
            // Dropping a reply would strand a waiting peer. Fail the transport instead.
            self.close();
            RecvTimeoutError::Disconnected
        })
    }

    /// Queue a reader response or best-effort cancellation without waiting for stdin.
    pub fn notify(&self, line: String) {
        let _ = self.enqueue(WriteCommand { line, done: None });
    }

    /// Wait for a write acknowledgement, never for an unbounded pipe operation.
    /// An interrupted write may have emitted a prefix, so this stream is not reusable.
    pub fn write(
        &self,
        line: String,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), RecvTimeoutError> {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(RecvTimeoutError::Disconnected);
        }
        let (tx, rx) = mpsc::channel();
        self.enqueue(WriteCommand {
            line,
            done: Some(tx),
        })?;
        let result = self.receive(&rx, timeout, cancel);
        if result.is_err() {
            self.close();
        }
        result
    }

    /// Bound a reply wait by the remaining request budget and the owner's stop signal.
    pub fn receive<T>(
        &self,
        rx: &Receiver<T>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<T, RecvTimeoutError> {
        let started = Instant::now();
        loop {
            if self.closed() {
                return Err(RecvTimeoutError::Disconnected);
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            match rx.recv_timeout(remaining.min(POLL)) {
                Err(RecvTimeoutError::Timeout) if remaining > POLL => {
                    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                        return Err(RecvTimeoutError::Disconnected);
                    }
                }
                result => return result,
            }
        }
    }
}

/// Reader completion is independent of descendant processes holding stdout.
pub struct Reader {
    thread: JoinHandle<()>,
    // Clients are shared across threads, but only the consuming owner waits.
    done: Mutex<Receiver<()>>,
}

impl Reader {
    /// Start the client's protocol-specific reader on the child's stdout.
    pub fn spawn(name: &str, read: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let (done, completion) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                read();
                let _ = done.send(());
            })?;
        Ok(Self {
            thread,
            done: Mutex::new(completion),
        })
    }

    /// Wait at most `timeout` for EOF. A detached reader owns only pipe state,
    /// never the child process or a runtime operation permit.
    pub fn finish(self, timeout: Duration) -> io::Result<()> {
        let done = self
            .done
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(done.recv_timeout(timeout), Err(RecvTimeoutError::Timeout)) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.thread
            .join()
            .map_err(|_| io::Error::other("peer reader panicked"))
    }
}
