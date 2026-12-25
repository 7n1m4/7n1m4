// SPDX-License-Identifier: MIT
//! Shared session drafts with debounced, atomic profile-local persistence.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const FILE_NAME: &str = "composer_drafts.json";
const VERSION: u32 = 1;
const DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftFile {
    version: u32,
    drafts: BTreeMap<String, String>,
}

#[derive(serde::Serialize)]
struct SavedDrafts<'a> {
    version: u32,
    drafts: &'a BTreeMap<String, String>,
}

struct State {
    drafts: BTreeMap<String, String>,
    edits: HashSet<String>,
    generation: u64,
}

/// Profile-local drafts shared by every view attached to one runtime.
pub(crate) struct DraftStore {
    path: PathBuf,
    state: Mutex<State>,
}

impl DraftStore {
    pub(crate) fn open(support: &Path) -> Result<Self, crate::RuntimeError> {
        let path = support.join(FILE_NAME);
        let drafts = match std::fs::read(&path) {
            Ok(bytes) => decode(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => return Err(crate::RuntimeError::Store),
        };

        Ok(Self {
            path,
            state: Mutex::new(State {
                drafts,
                edits: HashSet::new(),
                generation: 0,
            }),
        })
    }

    fn get(&self, session_id: &str) -> Result<String, crate::RuntimeError> {
        let state = self.state.lock().map_err(|_| crate::RuntimeError::Store)?;
        Ok(state.drafts.get(session_id).cloned().unwrap_or_default())
    }

    fn set(&self, session_id: &str, text: String) -> Result<Option<u64>, crate::RuntimeError> {
        let mut state = self.state.lock().map_err(|_| crate::RuntimeError::Store)?;
        match state.drafts.get(session_id) {
            Some(current) if current == &text && !text.is_empty() => return Ok(None),
            None if text.is_empty() => return Ok(None),
            _ => {}
        }

        if text.is_empty() {
            state.drafts.remove(session_id);
        } else {
            state.drafts.insert(session_id.to_owned(), text);
        }
        state.edits.insert(session_id.to_owned());
        state.generation = state.generation.wrapping_add(1);
        Ok(Some(state.generation))
    }

    fn flush_generation(&self, generation: u64) -> Result<(), crate::RuntimeError> {
        let state = self.state.lock().map_err(|_| crate::RuntimeError::Store)?;
        if state.generation != generation || state.edits.is_empty() {
            return Ok(());
        }
        self.flush_locked(state)
    }

    pub(crate) fn flush(&self) -> Result<(), crate::RuntimeError> {
        let state = self.state.lock().map_err(|_| crate::RuntimeError::Store)?;
        if state.edits.is_empty() {
            return Ok(());
        }
        self.flush_locked(state)
    }

    fn flush_locked(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
    ) -> Result<(), crate::RuntimeError> {
        // Revalidate the destination immediately before replacement. A file
        // changed to malformed or newer data after startup is not ours to erase,
        // and neither is the *absence* of one that this store already read: the
        // new file is exactly this store's in-memory view, so drafts loaded at
        // startup and never edited survive a vanished or replaced file.
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                decode(&bytes)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(crate::RuntimeError::Store),
        }
        let drafts = state.drafts.clone();

        let bytes = serde_json::to_vec(&SavedDrafts {
            version: VERSION,
            drafts: &drafts,
        })
        .map_err(|_| crate::RuntimeError::Store)?;
        crate::atomic_write(&self.path, &bytes).map_err(|_| crate::RuntimeError::Store)?;

        state.drafts = drafts;
        state.edits.clear();
        Ok(())
    }
}

fn decode(bytes: &[u8]) -> Result<BTreeMap<String, String>, crate::RuntimeError> {
    let parsed: DraftFile =
        serde_json::from_slice(bytes).map_err(|_| crate::RuntimeError::Store)?;
    if parsed.version != VERSION {
        return Err(crate::RuntimeError::Store);
    }
    Ok(parsed.drafts)
}

#[cfg(test)]
mod tests {
    use super::DraftStore;

    #[test]
    fn superseded_generation_cannot_flush_or_revive_a_cleared_draft() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(super::FILE_NAME);
        let store = DraftStore::open(directory.path()).unwrap();
        let first = store.set("a", "alpha".into()).unwrap().unwrap();
        let second = store.set("b", "beta".into()).unwrap().unwrap();
        store.flush_generation(first).unwrap();
        assert!(
            !file.exists(),
            "an older edit must not shorten the debounce"
        );
        store.flush_generation(second).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["drafts"], serde_json::json!({"a":"alpha","b":"beta"}));

        let clear = store.set("a", String::new()).unwrap().unwrap();
        store.flush_generation(second).unwrap();
        let before_clear: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(before_clear["drafts"]["a"], "alpha");
        store.flush_generation(clear).unwrap();
        store.flush_generation(first).unwrap();
        let reopened = DraftStore::open(directory.path()).unwrap();
        assert_eq!(reopened.get("a").unwrap(), "");
        assert_eq!(reopened.get("b").unwrap(), "beta");
        let cleared: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(cleared["drafts"], serde_json::json!({"b":"beta"}));
    }
}

impl crate::RuntimeHandle {
    /// Returns the shared session draft, or empty text when no entry exists.
    /// The empty session ID addresses text entered before creating a session.
    pub async fn draft(&self, session_id: &str) -> Result<String, crate::RuntimeError> {
        let session_id = session_id.to_owned();
        self.read(move |services| services.drafts.get(&session_id))
            .await
    }

    /// Updates the shared draft and schedules its durable write after 200 ms
    /// without another edit. Empty text clears only this session's entry.
    ///
    /// Call [`Self::flush_drafts`] at session changes, pause, or successful send
    /// when durability is required before continuing. A background write error
    /// retains the edit for that explicit flush to retry and report.
    pub async fn set_draft(
        &self,
        session_id: &str,
        text: String,
    ) -> Result<(), crate::RuntimeError> {
        let session_id = session_id.to_owned();
        let generation = self
            .write(move |services| -> Result<_, crate::RuntimeError> {
                let generation = services.drafts.set(&session_id, text)?;
                if generation.is_some() {
                    services.publish(crate::AppEvent::DraftChanged { session_id });
                }
                Ok(generation)
            })
            .await?;
        let Some(generation) = generation else {
            return Ok(());
        };

        // RuntimeHandle contains only a Weak reference. A sleeping debounce
        // never keeps the profile or a counted runtime operation alive.
        let handle = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DEBOUNCE).await;
            let _ = handle
                .write(move |services| services.drafts.flush_generation(generation))
                .await;
        });
        Ok(())
    }

    /// Durably saves pending edits, retaining them if any I/O or format check
    /// fails so the caller can recover the destination and retry.
    pub async fn flush_drafts(&self) -> Result<(), crate::RuntimeError> {
        self.write(|services| services.drafts.flush()).await
    }
}
