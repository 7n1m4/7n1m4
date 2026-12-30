// SPDX-License-Identifier: MIT

//! On-device Whisper transcription via `whisper-rs` (whisper.cpp bindings).
//!
//! - [`WhisperLocalClient`] implements the whole-blob [`SttClient`] trait
//!   (`id() = "whisper-local"`); audio is fed to the model as f32 samples
//!   converted from s16 PCM at 16 kHz.
//! - [`WhisperLocalClient::from_verified_bytes`] uses only its caller's checked
//!   buffer. It never looks up a path, accepts a model override or downloads.
//! - The model file (`.bin` / ggml format) is **never committed**. For the
//!   default file client, [`ensure_model`] downloads `ggml-base.en.bin`
//!   (~148 MB, English-only) — from the ggerganov/whisper.cpp Hugging Face
//!   repo into the platform data dir (`<data_dir>/airi-slint/models/`).
//!   `base.en` is the chosen default because it is the smallest model with
//!   usable English accuracy (~3× real-time on a modern laptop CPU, ~200 MB
//!   RAM); `small`/`medium` are better but 3–10× heavier. Override with the
//!   `AIRI_QT_WHISPER_MODEL` env var (path to any ggml `.bin`/`.gguf` model)
//!   or pass an explicit `model_path`.
//! - Set `AIRI_QT_WHISPER_SKIP_DOWNLOAD=1` to disable the download path
//!   (tests then exercise only the cache-hit path). Live tests are gated on
//!   `WHISPER_TEST_MODEL=<path-to-model>` and skip when unset.
//!
//! Limitations (honest):
//!
//! - `base.en` is **English-only** and not quantized above the ggml default
//!   (q8-ish f16 weights as shipped). Non-English audio needs a multilingual
//!   model via `AIRI_QT_WHISPER_MODEL`.
//! - whisper.cpp pads audio to its internal 30 s window with ~500 ms of
//!   leading/trailing context; very short clips may pick up hallucinated
//!   tokens ("Thank you." etc.). Whole-blob use only — no streaming.
//! - Inference is CPU-bound and blocking; it runs on the blocking thread
//!   pool, but it competes with capture for cores.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sha2::Digest;
use thiserror::Error;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::{SttClient, SttError, SttRequest};

/// Default model: ggml-base.en.bin (~148 MB, English-only). See module docs
/// for why this size class was picked.
pub const WHISPER_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";
/// Path relative to the platform data dir where the model is cached.
pub const WHISPER_MODEL_REL_PATH: &str = "airi-slint/models/ggml-base.en.bin";
/// Env var overriding the model path (any ggml `.bin` / `.gguf`).
pub const WHISPER_MODEL_ENV: &str = "AIRI_QT_WHISPER_MODEL";
/// Env var disabling the download path entirely.
pub const WHISPER_SKIP_DOWNLOAD_ENV: &str = "AIRI_QT_WHISPER_SKIP_DOWNLOAD";
/// Below this size the downloaded file is treated as an error page / truncation.
const MIN_MODEL_BYTES: u64 = 100_000_000;

#[derive(Debug, Error)]
pub enum WhisperModelError {
    #[error("could not locate a platform data dir; pass an explicit path instead")]
    NoDataDir,
    #[error(
        "whisper model download disabled by AIRI_QT_WHISPER_SKIP_DOWNLOAD=1 and model is not cached at {0}"
    )]
    DownloadDisabled(PathBuf),
    #[error("failed to download whisper model: {0}")]
    Download(#[from] reqwest::Error),
    #[error("failed to create whisper model file {path}: {source}")]
    CreateModel {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to write whisper model chunk to {path}: {source}")]
    WriteModel {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("downloaded whisper model is suspiciously small ({0} bytes); refusing to use it")]
    ModelTooSmall(u64),
    #[error("whisper model load failed: {0}")]
    Load(String),
}

// ---------------------------------------------------------------------------
// Model download / cache
// ---------------------------------------------------------------------------

/// Path of the cached default model inside the platform data dir
/// (`<data_dir>/airi-slint/models/ggml-base.en.bin`).
pub fn model_path() -> Result<PathBuf, WhisperModelError> {
    Ok(dirs::data_dir()
        .ok_or(WhisperModelError::NoDataDir)?
        .join(WHISPER_MODEL_REL_PATH))
}

/// Resolve the effective model path: explicit argument wins, then the
/// `AIRI_QT_WHISPER_MODEL` env override, then the platform-data-dir cache.
/// The override is used verbatim (no download); the cached path may be
/// downloaded on first use by [`ensure_model`].
pub fn resolve_model_path(explicit: Option<&Path>) -> Result<PathBuf, WhisperModelError> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    if let Some(env) = std::env::var_os(WHISPER_MODEL_ENV) {
        let path = PathBuf::from(env);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    model_path()
}

/// Ensure the default model exists at the default data-dir cache path,
/// downloading it on first run. Never committed to the repo. Returns the
/// model path. A cache hit is the fast path and needs no network.
pub async fn ensure_model() -> Result<PathBuf, WhisperModelError> {
    let path = model_path()?;
    ensure_model_at(&path).await
}

/// Same as [`ensure_model`] but with an explicit destination path. If `path`
/// exists the cache-hit path is taken and nothing is downloaded.
pub async fn ensure_model_at(path: &Path) -> Result<PathBuf, WhisperModelError> {
    if path.exists() {
        return Ok(path.to_path_buf());
    }
    if std::env::var_os(WHISPER_SKIP_DOWNLOAD_ENV).is_some_and(|v| v == "1") {
        return Err(WhisperModelError::DownloadDisabled(path.to_path_buf()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| WhisperModelError::CreateModel {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    use futures_util::StreamExt;

    let response = reqwest::Client::new()
        .get(WHISPER_MODEL_URL)
        .send()
        .await?
        .error_for_status()?;

    // Stream to a temp sibling so a crash never leaves a truncated model at
    // the cache path; hash while streaming (no second pass over 148 MB).
    let tmp = path.with_extension(format!("bin.tmp-{}", std::process::id()));
    let mut file =
        std::fs::File::create(&tmp).map_err(|source| WhisperModelError::CreateModel {
            path: tmp.clone(),
            source,
        })?;
    let mut hasher = sha2::Sha256::new();
    let mut total: u64 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        hasher.update(&chunk);
        std::io::Write::write_all(&mut file, &chunk).map_err(|source| {
            WhisperModelError::WriteModel {
                path: tmp.clone(),
                source,
            }
        })?;
    }
    drop(file);
    if total < MIN_MODEL_BYTES {
        let _ = std::fs::remove_file(&tmp);
        return Err(WhisperModelError::ModelTooSmall(total));
    }
    tracing::info!(
        bytes = total,
        sha256 = %hex_lower(&hasher.finalize()),
        "downloaded ggml-base.en.bin"
    );

    std::fs::rename(&tmp, path).map_err(|source| WhisperModelError::WriteModel {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(path.to_path_buf())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Parameter builder (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Inputs to the whisper.cpp `FullParams` for one transcription. Kept as a
/// plain struct so the policy is unit-testable without a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperRunConfig {
    /// BCP-47-ish short language code (`"en"`, `"zh"`, …). `None` → auto-detect.
    pub language: Option<String>,
    /// Translate to English instead of transcribing.
    pub translate: bool,
    /// Encoder/decoder worker threads.
    pub n_threads: i32,
    /// Give whisper.cpp no previous-segment context (each blob transcribed cold).
    pub no_context: bool,
    /// Suppress blank/silence hallucination tokens.
    pub suppress_blank: bool,
}

impl Default for WhisperRunConfig {
    fn default() -> Self {
        Self {
            language: None,
            translate: false,
            n_threads: default_n_threads(),
            no_context: true,
            suppress_blank: true,
        }
    }
}

fn default_n_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8) as i32)
        .unwrap_or(4)
}

impl WhisperRunConfig {
    /// Build the `whisper-rs` params. `language` lives as long as `self`.
    #[must_use]
    pub fn to_params(&self) -> FullParams<'_, '_> {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(self.n_threads);
        params.set_language(self.language.as_deref());
        params.set_translate(self.translate);
        params.set_no_context(self.no_context);
        params.set_suppress_blank(self.suppress_blank);
        params.set_no_timestamps(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_token_timestamps(false);
        params.set_debug_mode(false);
        params
    }
}

/// Precondition checks for one request. Pure; unit-tested.
///
/// # Errors
/// Returns [`SttError::Config`] when the PCM blob is empty or not 16 kHz
/// mono s16 (whisper.cpp only accepts 16 kHz f32 after conversion).
pub fn check_request(req: &SttRequest) -> Result<(), SttError> {
    if req.pcm_s16le.is_empty() {
        return Err(SttError::Config(
            "cannot transcribe an empty PCM blob".into(),
        ));
    }
    if req.sample_rate != crate::SAMPLE_RATE_HZ {
        return Err(SttError::Config(format!(
            "whisper-local requires 16 kHz mono PCM, got {} Hz",
            req.sample_rate
        )));
    }
    Ok(())
}

/// Convert s16 PCM to the f32 [-1, 1] samples whisper.cpp wants.
#[must_use]
pub fn s16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|&s| f32::from(s) / 32768.0).collect()
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// On-device whole-blob transcription via whisper.cpp. The native context is
/// loaded lazily and reused while requests select the same model.
pub struct WhisperLocalClient {
    model: ModelSource,
    language: Option<String>,
    translate: bool,
}

enum ModelSource {
    File(FileModel),
    Verified(Arc<VerifiedModel<WhisperContext>>),
}

struct FileModel {
    path: Option<PathBuf>,
    ctx: Mutex<Option<(PathBuf, Arc<WhisperContext>)>>,
}

struct VerifiedModel<T> {
    read: Box<dyn Fn() -> Result<Vec<u8>, SttError> + Send + Sync>,
    ctx: Mutex<Option<Arc<T>>>,
}

impl<T> VerifiedModel<T> {
    fn load_context(
        &self,
        initialize: impl FnOnce(&[u8]) -> Result<T, SttError>,
    ) -> Result<Arc<T>, SttError> {
        let mut guard = self
            .ctx
            .lock()
            .map_err(|_| SttError::Config("whisper context mutex poisoned".into()))?;
        if let Some(ctx) = &*guard {
            return Ok(Arc::clone(ctx));
        }
        // Never reopen a checked path. Only the native context survives this
        // call, and a failed read or initialization remains retryable.
        let bytes = (self.read)()?;
        let ctx = Arc::new(initialize(&bytes)?);
        *guard = Some(Arc::clone(&ctx));
        Ok(ctx)
    }
}

impl std::fmt::Debug for WhisperLocalClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (path, loaded) = match &self.model {
            ModelSource::File(model) => (
                model.path.as_deref(),
                model.ctx.lock().is_ok_and(|g| g.is_some()),
            ),
            ModelSource::Verified(model) => (None, model.ctx.lock().is_ok_and(|g| g.is_some())),
        };
        f.debug_struct("WhisperLocalClient")
            .field("model_path", &path)
            .field("language", &self.language)
            .field("translate", &self.translate)
            .field("model_loaded", &loaded)
            .finish_non_exhaustive()
    }
}

impl WhisperLocalClient {
    /// `model_path` — explicit ggml model file. `None` → `AIRI_QT_WHISPER_MODEL`
    /// env override → platform data-dir cache (auto-downloaded on first use).
    #[must_use]
    pub fn new(model_path: Option<PathBuf>) -> Self {
        Self {
            model: ModelSource::File(FileModel {
                path: model_path,
                ctx: Mutex::new(None),
            }),
            language: None,
            translate: false,
        }
    }

    /// Bind this client to a single model, with no path or download fallback.
    ///
    /// `read` runs on a blocking worker on first use (and after a failed load).
    /// It must bound the read and verify the exact length and digest of the
    /// returned bytes, or return a safe error. Requests cannot override this
    /// source. The buffer is released immediately after native initialization.
    #[must_use]
    pub fn from_verified_bytes(
        read: impl Fn() -> Result<Vec<u8>, SttError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            model: ModelSource::Verified(Arc::new(VerifiedModel {
                read: Box::new(read),
                ctx: Mutex::new(None),
            })),
            language: None,
            translate: false,
        }
    }

    /// Pin a BCP-47 short language code (e.g. `"en"`, `"zh"`). `None` (default)
    /// auto-detects; the default `base.en` model is English-only anyway.
    #[must_use]
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    fn run_config(&self, req_language: Option<&str>) -> WhisperRunConfig {
        WhisperRunConfig {
            language: req_language
                .map(str::to_string)
                .or_else(|| self.language.clone()),
            translate: self.translate,
            ..WhisperRunConfig::default()
        }
    }
}

impl FileModel {
    async fn resolve(&self, requested: Option<&str>) -> Result<PathBuf, SttError> {
        let explicit = requested.map(Path::new).or(self.path.as_deref());
        let path = resolve_model_path(explicit).map_err(|err| SttError::Config(err.to_string()))?;
        if path.exists() {
            Ok(path)
        } else if explicit.is_some() {
            Err(SttError::Config(format!(
                "whisper model not found at {path:?} (env override or explicit path is used verbatim; nothing is downloaded)"
            )))
        } else {
            ensure_model()
                .await
                .map_err(|err| SttError::Config(err.to_string()))
        }
    }

    /// Load (or return the cached) whisper context for `path`.
    fn load_context(&self, path: &Path) -> Result<Arc<WhisperContext>, SttError> {
        let mut guard = self
            .ctx
            .lock()
            .map_err(|_| SttError::Config("whisper context mutex poisoned".into()))?;
        context_for_path(&mut guard, path, |path| {
            WhisperContext::new_with_params(path, WhisperContextParameters::default()).map_err(
                |err| SttError::Config(format!("failed to load whisper model {path:?}: {err}")),
            )
        })
    }
}

fn context_for_path<T>(
    cache: &mut Option<(PathBuf, Arc<T>)>,
    path: &Path,
    load: impl FnOnce(&Path) -> Result<T, SttError>,
) -> Result<Arc<T>, SttError> {
    if let Some((cached_path, ctx)) = cache {
        if cached_path.as_path() == path {
            return Ok(Arc::clone(ctx));
        }
    }
    let ctx = Arc::new(load(path)?);
    *cache = Some((path.to_owned(), Arc::clone(&ctx)));
    Ok(ctx)
}

#[async_trait]
impl SttClient for WhisperLocalClient {
    fn id(&self) -> &str {
        "whisper-local"
    }

    async fn transcribe_pcm(&self, req: SttRequest) -> Result<String, SttError> {
        check_request(&req)?;

        let config = self.run_config(req.language.as_deref());
        let run = move |ctx: Arc<WhisperContext>| -> Result<String, SttError> {
            let samples = s16_to_f32(&req.pcm_s16le);
            drop(req.pcm_s16le);
            let mut state = ctx
                .create_state()
                .map_err(|err| SttError::Protocol(format!("whisper create_state failed: {err}")))?;
            let params = config.to_params();
            state
                .full(params, &samples)
                .map_err(|err| SttError::Protocol(format!("whisper inference failed: {err}")))?;
            let n = state.full_n_segments();
            let mut text = String::new();
            for i in 0..n {
                if let Some(segment) = state.get_segment(i) {
                    let piece = segment.to_str_lossy().map_err(|err| {
                        SttError::Protocol(format!("whisper segment decode: {err}"))
                    })?;
                    text.push_str(piece.as_ref());
                }
            }
            Ok(text.trim().to_string())
        };
        let worker = match &self.model {
            ModelSource::File(model) => {
                let path = model.resolve(req.model.as_deref()).await?;
                let ctx = model.load_context(&path)?;
                tokio::task::spawn_blocking(move || run(ctx))
            }
            ModelSource::Verified(model) => {
                if req.model.is_some() {
                    return Err(SttError::Config(
                        "cannot override a verified whisper model".into(),
                    ));
                }
                let model = Arc::clone(model);
                tokio::task::spawn_blocking(move || {
                    let ctx = model.load_context(|bytes| {
                        WhisperContext::new_from_buffer_with_params(
                            bytes,
                            WhisperContextParameters::default(),
                        )
                        .map_err(|_| {
                            SttError::Config("failed to load verified whisper model".into())
                        })
                    })?;
                    run(ctx)
                })
            }
        };
        worker
            .await
            .map_err(|err| SttError::Protocol(format!("whisper worker panicked: {err}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that set/remove `AIRI_QT_WHISPER_SKIP_DOWNLOAD` (held across an await).
    static ASYNC_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn model_switch_preserves_in_flight_context_and_failed_load_keeps_cache() {
        let mut cache = None;
        let a = context_for_path(&mut cache, Path::new("a"), |_| Ok(1)).unwrap();
        let b = context_for_path(&mut cache, Path::new("b"), |_| Ok(2)).unwrap();
        assert_eq!((*a, *b), (1, 2));
        assert!(context_for_path(&mut cache, Path::new("c"), |_| {
            Err(SttError::Config("invalid model".into()))
        })
        .is_err());
        let reused = context_for_path(&mut cache, Path::new("b"), |_| panic!("reloaded")).unwrap();
        assert!(Arc::ptr_eq(&reused, &b));
    }

    #[test]
    fn id_is_whisper_local() {
        assert_eq!(WhisperLocalClient::new(None).id(), "whisper-local");
    }

    #[test]
    fn empty_pcm_is_rejected() {
        let req = SttRequest {
            pcm_s16le: Vec::new(),
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        assert!(matches!(check_request(&req), Err(SttError::Config(_))));
    }

    #[test]
    fn non_16khz_is_rejected() {
        let req = SttRequest {
            pcm_s16le: vec![0; 8000],
            sample_rate: 8_000,
            language: None,
            model: None,
            prompt: None,
        };
        let err = check_request(&req).unwrap_err();
        assert!(
            matches!(err, SttError::Config(msg) if msg.contains("16000") || msg.contains("16 kHz"))
        );
    }

    #[test]
    fn valid_request_passes_precondition() {
        let req = SttRequest {
            pcm_s16le: vec![0; crate::SAMPLE_RATE_HZ as usize],
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        assert!(check_request(&req).is_ok());
    }

    #[test]
    fn s16_to_f32_scales_to_unit_range() {
        let out = s16_to_f32(&[0, i16::MAX, i16::MIN]);
        assert_eq!(out[0], 0.0);
        assert!((out[1] - 32767.0 / 32768.0).abs() < f32::EPSILON);
        assert!((out[2] + 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn run_config_defaults_auto_detect_and_greedy() {
        let cfg = WhisperRunConfig::default();
        assert_eq!(cfg.language, None);
        assert!(!cfg.translate);
        assert!(cfg.no_context);
        assert!(cfg.suppress_blank);
        assert!(cfg.n_threads >= 1 && cfg.n_threads <= 8);
    }

    #[test]
    fn run_config_request_language_wins_over_client_default() {
        let client = WhisperLocalClient::new(None).with_language("zh");
        let cfg = client.run_config(Some("en"));
        assert_eq!(cfg.language.as_deref(), Some("en"));
        let cfg = client.run_config(None);
        assert_eq!(cfg.language.as_deref(), Some("zh"));
    }

    #[test]
    fn params_builder_does_not_panic() {
        let cfg = WhisperRunConfig {
            language: Some("en".into()),
            translate: true,
            ..WhisperRunConfig::default()
        };
        let _ = cfg.to_params();
    }

    #[test]
    fn resolve_model_path_prefers_explicit() {
        let explicit = PathBuf::from("/tmp/somewhere/model.bin");
        let resolved = resolve_model_path(Some(&explicit)).unwrap();
        assert_eq!(resolved, explicit);
    }

    #[test]
    fn resolve_model_path_env_override() {
        std::env::set_var(WHISPER_MODEL_ENV, "/tmp/env-model.bin");
        let resolved = resolve_model_path(None).unwrap();
        std::env::remove_var(WHISPER_MODEL_ENV);
        assert_eq!(resolved, PathBuf::from("/tmp/env-model.bin"));
    }

    #[tokio::test]
    async fn ensure_model_at_uses_cache_hit() {
        let dir = std::env::temp_dir().join(format!("airi-whisper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cached.bin");
        std::fs::write(&path, b"fake-model").unwrap();
        let resolved = ensure_model_at(&path).await.unwrap();
        assert_eq!(resolved, path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ensure_model_at_respects_skip_download() {
        let _guard = ASYNC_ENV_LOCK.lock().await;
        let dir =
            std::env::temp_dir().join(format!("airi-whisper-test-skip-{}", std::process::id()));
        let path = dir.join("missing.bin");
        std::env::set_var(WHISPER_SKIP_DOWNLOAD_ENV, "1");
        let result = ensure_model_at(&path).await;
        std::env::remove_var(WHISPER_SKIP_DOWNLOAD_ENV);
        assert!(matches!(
            result,
            Err(WhisperModelError::DownloadDisabled(_))
        ));
    }

    #[tokio::test]
    async fn transcribe_empty_blob_errors_before_model_load() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let client = WhisperLocalClient::new(Some(PathBuf::from("/definitely/missing/model.bin")));
        let request = |pcm_s16le| SttRequest {
            pcm_s16le,
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        let reads = Arc::new(AtomicUsize::new(0));
        let reader_count = Arc::clone(&reads);
        let verified = WhisperLocalClient::from_verified_bytes(move || {
            reader_count.fetch_add(1, Ordering::Relaxed);
            Err(SttError::Config("model read refused".into()))
        });
        for source in [&client, &verified] {
            let err = source
                .transcribe_pcm(request(Vec::new()))
                .await
                .unwrap_err();
            assert!(
                matches!(err, SttError::Config(msg) if msg == "cannot transcribe an empty PCM blob")
            );
        }
        assert_eq!(reads.load(Ordering::Relaxed), 0);

        let err = verified.transcribe_pcm(request(vec![1])).await.unwrap_err();
        assert!(matches!(err, SttError::Config(msg) if msg == "model read refused"));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn transcribe_errors_on_missing_explicit_model() {
        let client = WhisperLocalClient::new(Some(PathBuf::from("/definitely/missing/model.bin")));
        let req = SttRequest {
            pcm_s16le: vec![0; 1600],
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        let err = client.transcribe_pcm(req).await.unwrap_err();
        assert!(matches!(err, SttError::Config(msg) if msg.contains("not found")));
    }

    /// Minimal RIFF/WAVE walker for 16-bit mono PCM: returns (samples, sample_rate).
    /// Test-only; not a general WAV decoder.
    fn parse_wav_s16le(bytes: &[u8]) -> (Vec<i16>, u32) {
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let mut offset = 12;
        let mut fmt: Option<(u16, u16, u32)> = None; // (format, channels, rate)
        let mut data: Option<&[u8]> = None;
        while offset + 8 <= bytes.len() {
            let id = &bytes[offset..offset + 4];
            let size =
                u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let body_start = offset + 8;
            let body_end = (body_start + size).min(bytes.len());
            match id {
                b"fmt " => {
                    let format =
                        u16::from_le_bytes(bytes[body_start..body_start + 2].try_into().unwrap());
                    let channels = u16::from_le_bytes(
                        bytes[body_start + 2..body_start + 4].try_into().unwrap(),
                    );
                    let rate = u32::from_le_bytes(
                        bytes[body_start + 4..body_start + 8].try_into().unwrap(),
                    );
                    fmt = Some((format, channels, rate));
                }
                b"data" => data = Some(&bytes[body_start..body_end]),
                _ => {}
            }
            offset = body_end + (size % 2); // chunks are word-aligned
        }
        let (format, channels, rate) = fmt.expect("missing fmt chunk");
        assert_eq!(format, 1, "expected PCM");
        assert_eq!(channels, 1, "expected mono");
        let data = data.expect("missing data chunk");
        let samples = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        (samples, rate)
    }

    /// Live transcription against a real model. Skipped unless
    /// `WHISPER_TEST_MODEL=<path-to-ggml-model>` is set. Optionally transcribes
    /// `WHISPER_TEST_AUDIO=<path-to-16kHz-mono-s16-wav>` and asserts non-empty text;
    /// otherwise feeds a 1 s tone and only asserts the pipeline runs.
    #[tokio::test]
    async fn live_transcription_roundtrip() {
        let Ok(model) = std::env::var("WHISPER_TEST_MODEL") else {
            eprintln!("skipping live whisper test: WHISPER_TEST_MODEL not set");
            return;
        };
        let model_path = PathBuf::from(model);
        assert!(
            model_path.exists(),
            "WHISPER_TEST_MODEL points at missing file {model_path:?}"
        );
        let client = WhisperLocalClient::new(Some(model_path));
        if let Ok(audio) = std::env::var("WHISPER_TEST_AUDIO") {
            let bytes = std::fs::read(&audio).expect("read WHISPER_TEST_AUDIO");
            let (samples, rate) = parse_wav_s16le(&bytes);
            assert_eq!(
                rate,
                crate::SAMPLE_RATE_HZ,
                "WHISPER_TEST_AUDIO must be 16 kHz"
            );
            let req = SttRequest {
                pcm_s16le: samples,
                sample_rate: rate,
                language: Some("en".into()),
                model: None,
                prompt: None,
            };
            let text = client
                .transcribe_pcm(req)
                .await
                .expect("transcription failed");
            eprintln!("live transcription output: {text:?}");
            assert!(
                !text.is_empty(),
                "expected non-empty transcript for {audio}"
            );
            return;
        }
        // 1 s of 440 Hz tone is not speech; we only assert the pipeline runs
        // end-to-end and yields a (possibly empty) string without error.
        let req = SttRequest {
            pcm_s16le: (0..crate::SAMPLE_RATE_HZ as i32)
                .map(|i| {
                    ((i as f32 * 440.0 * std::f32::consts::TAU / crate::SAMPLE_RATE_HZ as f32)
                        .sin()
                        * 8000.0) as i16
                })
                .collect(),
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: Some("en".into()),
            model: None,
            prompt: None,
        };
        let text = client
            .transcribe_pcm(req)
            .await
            .expect("transcription failed");
        eprintln!("live transcription output: {text:?}");
    }
}

#[cfg(test)]
mod tdd_w040_tests {
    use super::*;

    /// Serializes async tests that set/remove `AIRI_QT_WHISPER_SKIP_DOWNLOAD`.
    static ASYNC_SKIP_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    /// Serializes sync tests that set/remove `AIRI_QT_WHISPER_MODEL`.
    static SYNC_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static TEMP_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("airi-whisper-tdd-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn req(samples: Vec<i16>, sample_rate: u32) -> SttRequest {
        SttRequest {
            pcm_s16le: samples,
            sample_rate,
            language: None,
            model: None,
            prompt: None,
        }
    }

    /// Sets the model env var and resolves, retrying if a parallel test in
    /// the pre-existing suite (which mutates the same var unguarded) raced us.
    fn resolve_with_model_env(value: &str) -> PathBuf {
        for _ in 0..100 {
            std::env::set_var(WHISPER_MODEL_ENV, value);
            let resolved = resolve_model_path(None).unwrap();
            if std::env::var_os(WHISPER_MODEL_ENV)
                .map(|v| v == value)
                .unwrap_or(false)
            {
                return resolved;
            }
        }
        panic!("{WHISPER_MODEL_ENV} kept changing under parallel tests");
    }

    fn file_model(client: &WhisperLocalClient) -> &FileModel {
        let ModelSource::File(model) = &client.model else {
            panic!("expected file model");
        };
        model
    }

    fn poisoned_client() -> WhisperLocalClient {
        let client = WhisperLocalClient::new(None);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = file_model(&client).ctx.lock().unwrap();
            panic!("poison whisper ctx mutex for test");
        }));
        assert!(result.is_err());
        client
    }

    // -- s16_to_f32 --------------------------------------------------------

    #[test]
    fn s16_to_f32_empty_input_is_empty() {
        assert!(s16_to_f32(&[]).is_empty());
    }

    #[test]
    fn s16_to_f32_known_samples_are_exact() {
        // Exact powers-of-two fractions pin the 32768.0 divisor (not 32767.0).
        let out = s16_to_f32(&[1, -1, 16384, -16384, 8192, -32768, 32767]);
        assert_eq!(out[0], 1.0 / 32768.0);
        assert_eq!(out[1], -1.0 / 32768.0);
        assert_eq!(out[2], 0.5);
        assert_eq!(out[3], -0.5);
        assert_eq!(out[4], 0.25);
        assert_eq!(out[5], -1.0);
        assert_eq!(out[6], 32767.0 / 32768.0);
    }

    #[test]
    fn s16_to_f32_preserves_length_range_and_order_over_sweep() {
        let samples: Vec<i16> = (-32768..=32767).step_by(997).collect();
        let out = s16_to_f32(&samples);
        assert_eq!(out.len(), samples.len());
        assert!(out.iter().all(|v| (-1.0..1.0).contains(v)));
        assert!(out.windows(2).all(|w| w[0] < w[1]));
    }

    // -- check_request -----------------------------------------------------

    #[test]
    fn check_request_empty_takes_precedence_over_wrong_rate() {
        // Empty blob AND wrong rate: the empty error must win (branch order).
        let err = check_request(&req(Vec::new(), 8_000)).unwrap_err();
        assert!(matches!(&err, SttError::Config(msg) if msg.contains("empty")));
    }

    #[test]
    fn check_request_rejects_near_miss_rates_with_rate_in_message() {
        for rate in [0u32, 8000, 15999, 16001, 22050, 44100, 48000] {
            let err = check_request(&req(vec![0; 16], rate)).unwrap_err();
            assert!(
                matches!(&err, SttError::Config(msg) if msg.contains(&format!("{rate} Hz"))),
                "rate {rate} error should name the rate, got {err:?}"
            );
        }
    }

    #[test]
    fn check_request_accepts_single_sample_at_16khz() {
        assert!(check_request(&req(vec![123], crate::SAMPLE_RATE_HZ)).is_ok());
    }

    // -- hex_lower / constants / model_path --------------------------------

    #[test]
    fn hex_lower_known_vectors() {
        assert_eq!(hex_lower(&[]), "");
        assert_eq!(hex_lower(&[0x00, 0xff, 0x10, 0xab]), "00ff10ab");
        assert_eq!(hex_lower(&[0xde, 0xad, 0xbe, 0xef]), "deadbeef");
    }

    #[test]
    fn public_constants_match_the_documented_contract() {
        assert!(WHISPER_MODEL_URL.starts_with("https://"));
        assert!(WHISPER_MODEL_URL.ends_with("/ggml-base.en.bin"));
        assert!(WHISPER_MODEL_REL_PATH.ends_with("ggml-base.en.bin"));
        assert_eq!(WHISPER_MODEL_ENV, "AIRI_QT_WHISPER_MODEL");
        assert_eq!(WHISPER_SKIP_DOWNLOAD_ENV, "AIRI_QT_WHISPER_SKIP_DOWNLOAD");
    }

    #[test]
    fn model_path_ends_with_rel_path() {
        #[cfg(target_os = "linux")]
        let expected = {
            const CHILD: &str = "ANIMA_WHISPER_MODEL_PATH_CHILD_EXPECTED";
            const TEST: &str = "stt::whisper_local::tdd_w040_tests::model_path_ends_with_rel_path";
            let Some(expected) = std::env::var_os(CHILD) else {
                // Only resolve paths: neither synthetic root needs to exist.
                let exe = std::env::current_exe().unwrap();
                let home = Path::new("/whisper-test/home");
                let xdg = Path::new("/whisper-test/xdg");
                for data_dir in [xdg.to_path_buf(), home.join(".local/share")] {
                    let mut child = std::process::Command::new(&exe);
                    child
                        .args(["--exact", TEST, "--color", "never"])
                        .env(CHILD, data_dir.join("airi-slint/models/ggml-base.en.bin"))
                        .env("HOME", home)
                        .env_remove(WHISPER_MODEL_ENV)
                        .env(WHISPER_SKIP_DOWNLOAD_ENV, "1");
                    if data_dir == xdg {
                        child.env("XDG_DATA_HOME", xdg);
                    } else {
                        child.env_remove("XDG_DATA_HOME");
                    }
                    let output = child.output().unwrap();
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    assert!(
                        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                        "model path under {data_dir:?}: {stdout}\n{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                return;
            };
            PathBuf::from(expected)
        };
        let path = model_path().unwrap();
        #[cfg(target_os = "linux")]
        {
            assert_eq!(path, expected);
            assert_eq!(resolve_model_path(None).unwrap(), expected);
        }
        assert!(path.ends_with(WHISPER_MODEL_REL_PATH), "got {path:?}");
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "ggml-base.en.bin"
        );
    }

    // -- resolve_model_path env branches ------------------------------------

    #[test]
    fn resolve_explicit_wins_over_env_override() {
        const CHILD: &str = "ANIMA_WHISPER_EXPLICIT_WINS_OVER_ENV_CHILD";
        const TEST: &str =
            "stt::whisper_local::tdd_w040_tests::resolve_explicit_wins_over_env_override";
        let fallback = Path::new("/tmp/env-should-not-win.bin");
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--color", "never"])
                .env(CHILD, "1")
                .env(WHISPER_MODEL_ENV, fallback)
                .env(WHISPER_SKIP_DOWNLOAD_ENV, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success()
                    && stdout.contains("test result: ok. 1 passed; 0 failed; 0 ignored;"),
                "{TEST}: {stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        assert_eq!(resolve_model_path(None).unwrap(), fallback);
        let explicit = PathBuf::from("/tmp/explicit-wins.bin");
        let resolved = resolve_model_path(Some(&explicit)).unwrap();
        assert_eq!(resolved, explicit);
        assert_eq!(resolve_model_path(None).unwrap(), fallback);
    }

    #[test]
    fn resolve_empty_env_falls_back_to_cache_path() {
        let _guard = SYNC_ENV_LOCK.lock().unwrap();
        let resolved = resolve_with_model_env("");
        std::env::remove_var(WHISPER_MODEL_ENV);
        assert_eq!(resolved, model_path().unwrap());
    }

    #[test]
    fn resolve_env_override_is_used_verbatim_including_relative() {
        let _guard = SYNC_ENV_LOCK.lock().unwrap();
        let resolved = resolve_with_model_env("relative/model.gguf");
        std::env::remove_var(WHISPER_MODEL_ENV);
        assert_eq!(resolved, PathBuf::from("relative/model.gguf"));
    }

    // -- WhisperRunConfig / run_config / with_language ----------------------

    #[test]
    fn default_n_threads_is_within_clamped_bounds() {
        let n = default_n_threads();
        assert!((1..=8).contains(&n), "n_threads {n} out of 1..=8");
    }

    #[test]
    fn run_config_with_neither_language_keeps_none_and_defaults() {
        let client = WhisperLocalClient::new(None);
        let cfg = client.run_config(None);
        let expected = WhisperRunConfig::default();
        assert_eq!(cfg.language, None);
        assert_eq!(cfg.n_threads, expected.n_threads);
        assert_eq!(
            (cfg.translate, cfg.no_context, cfg.suppress_blank),
            (false, true, true)
        );
    }

    #[test]
    fn run_config_propagates_translate_and_request_language() {
        let mut client = WhisperLocalClient::new(None).with_language("zh");
        client.translate = true;
        let cfg = client.run_config(Some("en"));
        assert!(cfg.translate);
        assert_eq!(cfg.language.as_deref(), Some("en"));
        // Other fields still come from Default, not from the client.
        assert!(cfg.no_context && cfg.suppress_blank);
    }

    #[test]
    fn with_language_overwrites_and_keeps_empty_string() {
        let client = WhisperLocalClient::new(None).with_language("en".to_string());
        assert_eq!(client.run_config(None).language.as_deref(), Some("en"));
        let client = client.with_language("");
        // Empty string is Some(""), distinct from auto-detect None.
        assert_eq!(client.run_config(None).language.as_deref(), Some(""));
    }

    #[test]
    fn run_config_clone_equality_and_mutation() {
        let cfg = WhisperRunConfig {
            language: Some("en".into()),
            ..WhisperRunConfig::default()
        };
        assert_eq!(cfg.clone(), cfg);
        let mut other = cfg.clone();
        other.n_threads += 1;
        assert_ne!(other, cfg);
    }

    #[test]
    fn to_params_accepts_none_and_empty_language() {
        let _ = WhisperRunConfig::default().to_params();
        let _ = WhisperRunConfig {
            language: Some(String::new()),
            ..WhisperRunConfig::default()
        }
        .to_params();
    }

    // -- Debug / poisoned mutex ---------------------------------------------

    #[test]
    fn debug_shows_fields_and_unloaded_state() {
        let client =
            WhisperLocalClient::new(Some(PathBuf::from("/tmp/x/model.bin"))).with_language("en");
        let dbg = format!("{client:?}");
        assert!(dbg.contains("WhisperLocalClient"), "got {dbg}");
        assert!(dbg.contains("/tmp/x/model.bin"), "got {dbg}");
        assert!(dbg.contains("\"en\""), "got {dbg}");
        assert!(dbg.contains("model_loaded: false"), "got {dbg}");
    }

    #[test]
    fn debug_after_mutex_poison_reports_unloaded_without_panicking() {
        let client = poisoned_client();
        let dbg = format!("{client:?}");
        assert!(dbg.contains("model_loaded: false"), "got {dbg}");
    }

    #[test]
    fn load_context_on_poisoned_mutex_is_config_error() {
        let client = poisoned_client();
        let err = file_model(&client)
            .load_context(Path::new("anything.bin"))
            .unwrap_err();
        assert!(matches!(&err, SttError::Config(msg) if msg.contains("poisoned")));
    }

    // -- context_for_path loader contract -----------------------------------

    #[test]
    fn context_for_path_loader_sees_exact_path_and_error_leaves_cache_empty() {
        let mut cache: Option<(PathBuf, Arc<i32>)> = None;
        let seen: Arc<std::sync::Mutex<Option<PathBuf>>> = Arc::new(std::sync::Mutex::new(None));
        let seen2 = Arc::clone(&seen);
        let err = context_for_path(&mut cache, Path::new("some/dir/model.bin"), |path| {
            *seen2.lock().unwrap() = Some(path.to_path_buf());
            Err(SttError::Config("load failed".into()))
        })
        .unwrap_err();
        assert!(matches!(&err, SttError::Config(m) if m == "load failed"));
        assert_eq!(
            *seen.lock().unwrap(),
            Some(PathBuf::from("some/dir/model.bin"))
        );
        assert!(cache.is_none(), "failed load must not populate the cache");
    }

    #[test]
    fn context_for_path_hit_never_calls_loader() {
        let mut cache: Option<(PathBuf, Arc<i32>)> = None;
        let first = context_for_path(&mut cache, Path::new("a.bin"), |_| Ok(41)).unwrap();
        let again = context_for_path(&mut cache, Path::new("a.bin"), |_| {
            Err(SttError::Config("loader must not run on a hit".into()))
        })
        .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(*again, 41);
    }

    // -- ensure_model_at: cache hit beats skip-download; error creates nothing

    #[tokio::test]
    async fn ensure_model_at_cache_hit_even_when_download_disabled() {
        let _guard = ASYNC_SKIP_LOCK.lock().await;
        let dir = unique_temp_dir("cache-hit-skip");
        let path = dir.join("empty.bin");
        std::fs::write(&path, b"").unwrap(); // exists-but-empty still counts as hit
        std::env::set_var(WHISPER_SKIP_DOWNLOAD_ENV, "1");
        let resolved = ensure_model_at(&path).await;
        std::env::remove_var(WHISPER_SKIP_DOWNLOAD_ENV);
        assert_eq!(resolved.unwrap(), path);
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ensure_model_at_download_disabled_carries_path_and_creates_nothing() {
        let _guard = ASYNC_SKIP_LOCK.lock().await;
        let dir = unique_temp_dir("skip-creates-nothing");
        let path = dir.join("sub/dir/missing.bin");
        std::env::set_var(WHISPER_SKIP_DOWNLOAD_ENV, "1");
        let result = ensure_model_at(&path).await;
        std::env::remove_var(WHISPER_SKIP_DOWNLOAD_ENV);
        assert!(matches!(&result, Err(WhisperModelError::DownloadDisabled(p)) if *p == path));
        assert!(!dir.join("sub").exists(), "skip path must not create dirs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- WhisperModelError display ------------------------------------------

    #[test]
    fn whisper_model_error_display_carries_details() {
        assert!(WhisperModelError::NoDataDir
            .to_string()
            .contains("data dir"));
        let disabled = WhisperModelError::DownloadDisabled(PathBuf::from("/tmp/m.bin")).to_string();
        assert!(disabled.contains("/tmp/m.bin"), "got {disabled}");
        assert!(
            disabled.contains("AIRI_QT_WHISPER_SKIP_DOWNLOAD"),
            "got {disabled}"
        );
        assert!(WhisperModelError::ModelTooSmall(7)
            .to_string()
            .contains("7 bytes"));
        assert!(WhisperModelError::Load("bad header".into())
            .to_string()
            .contains("bad header"));
        let make_io = || std::io::Error::new(std::io::ErrorKind::NotFound, "boom");
        let create = WhisperModelError::CreateModel {
            path: PathBuf::from("/tmp/c.bin"),
            source: make_io(),
        }
        .to_string();
        assert!(
            create.contains("/tmp/c.bin") && create.contains("boom"),
            "got {create}"
        );
        let write = WhisperModelError::WriteModel {
            path: PathBuf::from("/tmp/w.bin"),
            source: make_io(),
        }
        .to_string();
        assert!(
            write.contains("/tmp/w.bin") && write.contains("boom"),
            "got {write}"
        );
    }

    // -- transcribe_pcm precedence (offline, no real model) ------------------

    #[test]
    fn verified_context_uses_checked_snapshot_despite_replacement_and_retries_failed_read() {
        let dir = unique_temp_dir("verified-snapshot");
        let path = dir.join("weights.bin");
        let source = path.clone();
        let model = VerifiedModel {
            read: Box::new(move || {
                let bytes = std::fs::read(&source)?;
                // Race immediately after the supplier has accepted this file.
                std::fs::remove_file(&source)?;
                std::fs::write(&source, b"replaced")?;
                Ok(bytes)
            }),
            ctx: Mutex::new(None),
        };
        let err = model
            .load_context(|_| panic!("initialized missing weights"))
            .unwrap_err();
        assert!(matches!(err, SttError::Io(err) if err.kind() == std::io::ErrorKind::NotFound));
        std::fs::write(&path, b"original").unwrap();
        let ctx = model
            .load_context(|bytes| {
                assert_eq!(std::fs::read(&path).unwrap(), b"replaced");
                Ok(sha2::Sha256::digest(bytes))
            })
            .unwrap();
        assert_eq!(*ctx, sha2::Sha256::digest(b"original"));
        let reused = model
            .load_context(|_| panic!("reloaded changed weights"))
            .unwrap();
        assert!(Arc::ptr_eq(&ctx, &reused));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn verified_transcription_rejects_path_override_and_never_falls_back_after_refusal() {
        let client = WhisperLocalClient::from_verified_bytes(|| {
            Err(SttError::Config("weights changed".into()))
        });
        let mut request = req(vec![0; 16], crate::SAMPLE_RATE_HZ);
        request.model = Some("private-override.bin".into());
        let err = client.transcribe_pcm(request.clone()).await.unwrap_err();
        assert!(
            matches!(err, SttError::Config(msg) if msg.contains("cannot override") && !msg.contains("private-override"))
        );
        request.model = None;
        let err = client.transcribe_pcm(request).await.unwrap_err();
        assert!(matches!(err, SttError::Config(msg) if msg == "weights changed"));
    }

    #[tokio::test]
    async fn transcribe_wrong_rate_fails_before_model_resolution() {
        let client = WhisperLocalClient::new(Some(PathBuf::from("/definitely/missing/model.bin")));
        let err = client
            .transcribe_pcm(req(vec![0; 16], 8_000))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, SttError::Config(m) if m.contains("8000 Hz")),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn transcribe_req_model_missing_wins_over_existing_client_model() {
        let dir = unique_temp_dir("req-missing");
        let client_model = dir.join("client-model.bin");
        std::fs::write(&client_model, b"garbage").unwrap();
        let client = WhisperLocalClient::new(Some(client_model));
        let mut r = req(vec![0; 1600], crate::SAMPLE_RATE_HZ);
        r.model = Some("/definitely/missing/req-model.bin".into());
        let err = client.transcribe_pcm(r).await.unwrap_err();
        assert!(
            matches!(&err, SttError::Config(m) if m.contains("not found") && m.contains("req-model.bin")),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn transcribe_req_model_existing_garbage_wins_over_missing_client_model() {
        let dir = unique_temp_dir("req-garbage");
        let req_model = dir.join("req-model.bin");
        std::fs::write(&req_model, b"garbage-not-a-ggml-model").unwrap();
        let client =
            WhisperLocalClient::new(Some(PathBuf::from("/definitely/missing/client-model.bin")));
        let mut r = req(vec![0; 1600], crate::SAMPLE_RATE_HZ);
        r.model = Some(req_model.to_string_lossy().into_owned());
        let err = client.transcribe_pcm(r).await.unwrap_err();
        assert!(
            matches!(&err, SttError::Config(m) if m.contains("failed to load whisper model") && m.contains("req-model.bin")),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn transcribe_existing_garbage_client_model_fails_load_not_download() {
        let dir = unique_temp_dir("client-garbage");
        let model = dir.join("client-model.bin");
        std::fs::write(&model, b"garbage-not-a-ggml-model").unwrap();
        let client = WhisperLocalClient::new(Some(model.clone()));
        let err = client
            .transcribe_pcm(req(vec![0; 1600], crate::SAMPLE_RATE_HZ))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, SttError::Config(m) if m.contains("failed to load whisper model") && m.contains("client-model.bin")),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
