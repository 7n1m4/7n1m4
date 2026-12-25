// SPDX-License-Identifier: MIT
//! Durable display assets imported from single-document picker grants.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::{profile, RuntimeError, RuntimeHandle};

/// Card file reference resolved against the current profile, never a provider URI.
pub const MODEL_ASSET_PREFIX: &str = "model-asset:";

/// One user choice. Leaving its stage cancels work that has not committed yet.
#[derive(Clone, Default)]
pub struct ModelImport(Arc<AtomicBool>);

impl ModelImport {
    /// Abandon an uncommitted document without changing the current selection.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn check(&self) -> Result<(), ModelImportError> {
        if self.0.load(Ordering::Acquire) {
            Err(ModelImportError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// User-safe failure while importing a model or portrait from a document provider.
#[derive(Debug, thiserror::Error)]
pub enum ModelImportError {
    /// The originating user action was dismissed before committing.
    #[error("The model selection was cancelled.")]
    Cancelled,
    /// A single provider grant cannot supply neighbouring model files.
    #[error("This file needs companion assets. Choose a self-contained model ZIP or a single portrait image instead.")]
    BundleRequired,
    /// The file extension does not match the requested display format.
    #[error("Choose a matching VRM, model ZIP or portrait image.")]
    Unsupported,
    /// The provider advertised or delivered too many bytes.
    #[error("This file is too large. Choose an image up to 64 MiB or a model up to 256 MiB.")]
    TooLarge,
    /// The document was empty, changed size, or could not be read in full.
    #[error("The selected file could not be read completely. Choose it again.")]
    Incomplete,
    /// The profile could not publish the file and its card reference.
    #[error("The model could not be saved to this profile. Please try again.")]
    Save,
}

impl From<RuntimeError> for ModelImportError {
    fn from(_: RuntimeError) -> Self {
        Self::Save
    }
}

fn limit(kind: &str, extension: &str) -> Result<u64, ModelImportError> {
    match (kind, extension) {
        ("vrm", "vrm") | ("live2d" | "spine" | "mmd", "zip") => Ok(256 * 1024 * 1024),
        ("tachie", "png" | "jpg" | "jpeg" | "webp") => Ok(64 * 1024 * 1024),
        (_, "json" | "pmx" | "pmd") => Err(ModelImportError::BundleRequired),
        _ => Err(ModelImportError::Unsupported),
    }
}

fn directory(support: &Path) -> Result<PathBuf, RuntimeError> {
    let root = support.join("models");
    if profile::resolve_directory(&root).map_err(|_| RuntimeError::Store)? != root {
        return Err(RuntimeError::Store);
    }
    Ok(root)
}

fn stage_document(
    root: &Path,
    advertised: Option<u64>,
    mut reader: impl Read,
    limit: u64,
    operation: &ModelImport,
) -> Result<NamedTempFile, ModelImportError> {
    use std::io::Write;
    if advertised.is_some_and(|size| size > limit) {
        return Err(ModelImportError::TooLarge);
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(root)
        .map_err(|_| ModelImportError::Save)?;
    let mut temp = NamedTempFile::new_in(root).map_err(|_| ModelImportError::Save)?;
    let mut count = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        operation.check()?;
        let remaining = (limit + 1 - count).min(chunk.len() as u64) as usize;
        let n = match reader.read(&mut chunk[..remaining]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ModelImportError::Incomplete),
        };
        count += n as u64;
        if count > limit {
            return Err(ModelImportError::TooLarge);
        }
        temp.write_all(&chunk[..n])
            .map_err(|_| ModelImportError::Save)?;
    }
    if count == 0 || advertised.is_some_and(|size| size != count) {
        return Err(ModelImportError::Incomplete);
    }
    temp.as_file()
        .sync_all()
        .map_err(|_| ModelImportError::Save)?;
    Ok(temp)
}

impl RuntimeHandle {
    /// Import one explicitly chosen, pathless document. The opener and its
    /// reader run on a blocking worker, without holding the profile write gate.
    pub async fn import_card_model<R: Read + Send + 'static>(
        &self,
        card: String,
        kind: &str,
        extension: &str,
        operation: ModelImport,
        open: impl FnOnce() -> io::Result<(Option<u64>, R)> + Send + 'static,
    ) -> Result<(), ModelImportError> {
        let extension = extension.to_ascii_lowercase();
        let limit = limit(kind, &extension)?;
        let kind = kind.to_owned();
        let permit = self.acquire()?;
        tokio::task::spawn_blocking(move || {
            operation.check()?;
            let root = directory(&permit.paths.support)?;
            let (advertised, reader) = open().map_err(|_| ModelImportError::Incomplete)?;
            let temp = stage_document(&root, advertised, reader, limit, &operation)?;
            // One counted operation through shutdown, but provider I/O must not
            // block unrelated saves. Recheck cancellation *after* writer admission.
            let _gate = permit
                .write_gate
                .lock()
                .map_err(|_| ModelImportError::Save)?;
            operation.check()?;
            let root = directory(&permit.paths.support)?;
            let name = format!("{}.{extension}", Uuid::new_v4());
            let path = root.join(&name);
            drop(
                temp.persist_noclobber(&path)
                    .map_err(|_| ModelImportError::Save)?,
            );
            let reference = format!("{MODEL_ASSET_PREFIX}{name}");
            let result = (|| {
                #[cfg(unix)]
                fs::File::open(&root)
                    .and_then(|dir| dir.sync_all())
                    .map_err(|_| ModelImportError::Save)?;
                operation.check()?;
                crate::cards::save_card_model(&permit, &card, &kind, &reference)
                    .map(|_| ())
                    .map_err(|_| ModelImportError::Save)
            })();
            if result.is_err() {
                fs::remove_file(path).map_err(|_| ModelImportError::Save)?;
            }
            result
        })
        .await
        .map_err(|_| ModelImportError::Save)?
    }

    /// Resolve only an exact generated reference under this profile's models
    /// directory. Never interpret the card value as a path or search the cache.
    pub async fn model_asset_path(
        &self,
        kind: &str,
        reference: &str,
    ) -> Result<PathBuf, RuntimeError> {
        let name = reference
            .strip_prefix(MODEL_ASSET_PREFIX)
            .ok_or(RuntimeError::Store)?;
        let (id, extension) = name.split_once('.').ok_or(RuntimeError::Store)?;
        let uuid = Uuid::parse_str(id).map_err(|_| RuntimeError::Store)?;
        if uuid.get_version_num() != 4
            || uuid.get_variant() != uuid::Variant::RFC4122
            || uuid.to_string() != id
        {
            return Err(RuntimeError::Store);
        }
        let limit = limit(kind, extension).map_err(|_| RuntimeError::Store)?;
        let name = name.to_owned();
        self.read(move |services| {
            let path = directory(&services.paths.support)?.join(name);
            let metadata = profile::checked_file(&path, false)
                .map_err(|_| RuntimeError::Store)?
                .ok_or(RuntimeError::Store)?;
            if metadata.len() == 0 || metadata.len() > limit {
                return Err(RuntimeError::Store);
            }
            Ok(path)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProfilePaths, Runtime};

    #[test]
    fn size_mismatch_or_unadvertised_overflow_leaves_no_partial_asset() {
        let root = tempfile::tempdir().unwrap();
        let op = ModelImport::default();
        assert!(matches!(
            stage_document(root.path(), Some(4), &b"abc"[..], 4, &op),
            Err(ModelImportError::Incomplete)
        ));
        assert!(matches!(
            stage_document(root.path(), None, &b"abcde"[..], 4, &op),
            Err(ModelImportError::TooLarge)
        ));
        assert!(root.path().read_dir().unwrap().next().is_none());
    }

    #[tokio::test]
    async fn cancelled_import_waiting_for_the_writer_keeps_the_previous_card_and_no_asset() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths).unwrap();
        let h = runtime.handle();
        let card = h
            .create_card("One", r#"{"name":"One"}"#.into())
            .await
            .unwrap();
        let permit = h.acquire().unwrap();
        let (locked, waiting) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let writer = tokio::task::spawn_blocking(move || {
            let _gate = permit.write_gate.lock().unwrap();
            locked.send(()).unwrap();
            resume
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        });
        waiting.await.unwrap();
        let op = ModelImport::default();
        let cancel = op.clone();
        let (staged, ready) = tokio::sync::oneshot::channel();
        // EOF becomes observable only once the real stream has been consumed.
        struct Document(
            std::io::Cursor<&'static [u8]>,
            Option<tokio::sync::oneshot::Sender<()>>,
        );
        impl Read for Document {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.read(buffer)?;
                if count == 0 {
                    self.1.take().unwrap().send(()).unwrap();
                }
                Ok(count)
            }
        }
        let target = card.id.clone();
        let handle = h.clone();
        let import = tokio::spawn(async move {
            handle
                .import_card_model(target, "spine", "zip", op, move || {
                    let zip = include_bytes!("../../../assets/test-models/synthetic/synthetic.zip");
                    Ok((None, Document(std::io::Cursor::new(&zip[..]), Some(staged))))
                })
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), ready)
            .await
            .unwrap()
            .unwrap();
        cancel.cancel();
        release.send(()).unwrap();
        writer.await.unwrap();
        assert!(matches!(
            import.await.unwrap(),
            Err(ModelImportError::Cancelled)
        ));
        assert_eq!(h.export_card(&card.id).await.unwrap(), card.document);
        assert!(root.read_dir().unwrap().next().is_none());
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn imported_bundle_resolves_only_its_generated_profile_file_after_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths.clone()).unwrap();
        let h = runtime.handle();
        let card = h
            .create_card("One", r#"{"name":"One"}"#.into())
            .await
            .unwrap();
        let zip = include_bytes!("../../../assets/test-models/synthetic/synthetic.zip");
        h.import_card_model(
            card.id.clone(),
            "spine",
            "ZIP",
            ModelImport::default(),
            move || Ok((None, &zip[..])),
        )
        .await
        .unwrap();
        runtime.shutdown().await.unwrap();
        let reopened = Runtime::open(paths).unwrap();
        let h = reopened.handle();
        let saved: serde_json::Value =
            serde_json::from_str(&h.export_card(&card.id).await.unwrap()).unwrap();
        let reference = saved["extensions"]["airi"]["spine"]["file"]
            .as_str()
            .unwrap();
        let path = h.model_asset_path("spine", reference).await.unwrap();
        assert_eq!(path.parent(), Some(root.as_path()));
        assert_eq!(fs::read(&path).unwrap(), zip.as_slice());
        assert!(h.model_asset_path("tachie", reference).await.is_err());
        let redirected = reference.replace(MODEL_ASSET_PREFIX, "model-asset:../models/");
        assert!(h.model_asset_path("spine", &redirected).await.is_err());
        #[cfg(unix)]
        {
            let outside = temp.path().join("redirect.zip");
            fs::rename(&path, &outside).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            assert!(h.model_asset_path("spine", reference).await.is_err());
        }
        reopened.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rejected_card_write_removes_the_published_model_file() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths).unwrap();
        let h = runtime.handle();
        let result = h.import_card_model("deleted".into(), "tachie", "jpg", ModelImport::default(), || {
            let image = include_bytes!("../../../apps/flutter/assets/backgrounds/cute-streaming-room-with-pastel-decor.jpg");
            Ok((Some(image.len() as u64), &image[..]))
        }).await;
        assert!(matches!(result, Err(ModelImportError::Save)));
        assert!(root.read_dir().unwrap().next().is_none());
        runtime.shutdown().await.unwrap();
    }
}
