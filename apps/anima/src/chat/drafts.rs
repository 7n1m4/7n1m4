// SPDX-License-Identifier: MIT
//! One writer for the shared composer, including while Rune is suspended.

use super::{Chat, State, poll, refresh};
use anima_runtime::RuntimeHandle;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Default)]
pub(super) struct Saves {
    queue: Arc<Mutex<Queue>>,
    changed: bool,
    flush: bool,
    after_admission: bool,
}

#[derive(Default)]
struct Queue {
    edits: BTreeMap<String, String>,
    flush: bool,
    running: bool,
    failed: bool,
}

impl Saves {
    fn pending(&self) -> MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn error(&self) -> Option<&'static str> {
        self.pending()
            .failed
            .then_some("Your draft could not be saved. Keep this window open and try again.")
    }
}

impl Chat {
    pub(crate) fn restore_parked_draft(&mut self, text: String) {
        // Initial session selection parks the untouched, unscoped composer.
        // Only an explicit Resume opens it; no saved conversation inherits it.
        if !text.is_empty()
            && let Some(draft) = self.drafts.get_mut("")
            && !draft.restored
            && draft.version == 0
            && draft.input.text.is_empty()
        {
            draft.input.replace_text(text.clone());
            draft.observed = text;
            draft.restored = true;
        }
    }

    pub(crate) fn draft_save_error(&self) -> Option<&'static str> {
        self.saves.error()
    }

    pub(crate) fn retry_draft_save(s: &mut State) {
        if s.chat.saves.error().is_some() {
            s.chat.saves.flush = true;
            poll(s);
        }
    }

    pub(super) fn queue_save(&mut self, session: String, text: String) {
        self.saves.pending().edits.insert(session, text);
        self.saves.changed = true;
    }
}

fn pending_admission(s: &State) -> bool {
    s.chat.submitting.is_some()
        || s.chat
            .drafts
            .values()
            .any(|draft| draft.submitting.is_some())
}

pub(crate) fn pending_saves(s: &State) -> bool {
    // Admission can still clear a sent draft, even after a failed write.
    let pending = s.chat.saves.pending();
    pending_admission(s)
        || pending.running
        || (!pending.failed
            && (pending.flush || !pending.edits.is_empty() || s.chat.input.text != s.chat.observed))
}

pub(crate) fn flush_on_hide(s: &mut State) {
    s.chat.add.close();
    s.chat.send_key_return = None;
    // Save the current editor now. If Send is unresolved, also flush its
    // disposition when known, without delaying this save until that receipt.
    s.chat.saves.after_admission = pending_admission(s);
    s.chat.saves.flush = true;
    poll(s);
}

pub(crate) fn unsaved(s: &State) -> Vec<(String, String)> {
    // Close has drained the writer. The runtime retains any failed flush;
    // only edits that never reached it need to be submitted again.
    s.chat
        .saves
        .pending()
        .edits
        .iter()
        .map(|(id, text)| {
            let latest = if id == &s.chat.session {
                &s.chat.input.text
            } else {
                s.chat
                    .drafts
                    .get(id)
                    .map_or(text, |draft| &draft.input.text)
            };
            (id.clone(), latest.clone())
        })
        .collect()
}

pub(super) fn retry_saves(s: &mut State) {
    if s.chat.saves.error().is_some() {
        Chat::retry_draft_save(s);
    } else {
        s.chat.error = None;
        poll(s);
        refresh(s);
    }
}

pub(super) fn dispatch(s: &mut State) -> bool {
    if !s.ready() {
        return false;
    }
    if s.chat.saves.after_admission && !pending_admission(s) {
        s.chat.saves.after_admission = false;
        s.chat.saves.flush = true;
    }
    let saves = &mut s.chat.saves;
    if !saves.changed && !saves.flush {
        return false;
    }
    saves.changed = false;
    let flush = std::mem::take(&mut saves.flush);
    {
        let mut pending = saves.pending();
        if flush {
            pending.failed = false;
            pending.flush = true;
        }
        if pending.running || pending.failed {
            return false;
        }
        pending.running = true;
    }
    let queue = Arc::clone(&saves.queue);
    // The receipt observes any further typing and repaints the result. Neither
    // already queued edits nor the flush depend on another UI transaction.
    s.task(
        move |runtime| drain(runtime, queue),
        |s, ()| {
            poll(s);
        },
    );
    true
}

async fn drain(runtime: RuntimeHandle, queue: Arc<Mutex<Queue>>) {
    // Claim work and retire the writer under the same short lock used to
    // enqueue. Never hold it while waiting for the runtime or storage.
    let pending = || {
        queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let mut flush_due = false;
    loop {
        let edit = {
            let mut q = pending();
            // Claim the request before starting I/O. A flush still in the queue
            // on failure must therefore belong to a newer hide or retry.
            flush_due |= std::mem::take(&mut q.flush);
            if let Some(edit) = q.edits.pop_first() {
                Some(edit)
            } else if std::mem::take(&mut flush_due) {
                None
            } else {
                q.running = false;
                return;
            }
        };
        let result = match &edit {
            Some((session, text)) => runtime.set_draft(session, text.clone()).await,
            None => runtime.flush_drafts().await,
        };
        if result.is_err() {
            let mut q = pending();
            if let Some((session, text)) = edit {
                q.edits.entry(session).or_insert(text);
            }
            if !q.flush {
                q.failed = true;
                q.running = false;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_runtime::{ProfilePaths, Runtime};
    use std::{future::poll_fn, task::Poll};

    #[test]
    fn a_new_hide_during_a_failed_flush_saves_the_revision_without_a_ui_retry() {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let file = paths.support.join("composer_drafts.json");
        let profile = Runtime::open(paths).unwrap();
        let handle = profile.handle();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        executor.block_on(async {
            std::fs::create_dir(&file).unwrap();
            handle.set_draft("", "First edit".into()).await.unwrap();
            let queue = Arc::new(Mutex::new(Queue {
                running: true,
                flush: true,
                ..Queue::default()
            }));
            let mut worker = std::pin::pin!(drain(handle, queue.clone()));
            // Hold the sole blocking thread so the first poll cannot complete
            // synchronously. The next barrier will run after the failed write,
            // but before the worker gets to process its receipt.
            let (release, wait) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                wait.recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            });
            poll_fn(|cx| {
                assert!(worker.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            release.send(()).unwrap();
            blocker.await.unwrap();
            tokio::task::spawn_blocking(|| ()).await.unwrap();
            std::fs::remove_dir(&file).unwrap();
            {
                let mut pending = queue.lock().unwrap();
                pending.edits.insert(String::new(), "Last edit".into());
                pending.flush = true;
            }
            worker.await;
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(saved["drafts"][""], "Last edit");
        });
    }
}
