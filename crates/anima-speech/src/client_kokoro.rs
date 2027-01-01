// SPDX-License-Identifier: MIT

//! Kokoro-82M (v1.0) — the first on-device / local engine in this crate.
//!
//! Kokoro is an Apache-2.0 text-to-speech model (`hexgrad/Kokoro-82M`, 82M
//! parameters) that runs unmodified through ONNX Runtime. This module ports
//! the inference half of the upstream `hexgrad/kokoro` / `thewh1teagle/kokoro-onnx`
//! pipelines to Rust; the phonemizer half prefers the actual upstream
//! approach — `espeak-ng -v en-us --ipa=3` — with a rule-based US-English
//! fallback when no espeak binary is reachable.
//!
//! ## Model files (never committed; fetched on first run)
//!
//! - **Model** — `onnx/model.onnx` from
//!   `https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX` (repo sha
//!   `1939ad2a8e416c0acfeecc08a694d14ef25f2231`, Apache-2.0). fp32, 325,532,232
//!   bytes, sha256 `8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb`.
//!   Cached at `<dirs::data_dir()>/airi-slint/models/kokoro/kokoro-v1.0.onnx`.
//!   Override with the `AIRI_QT_KOKORO_MODEL` env var (path to a local `.onnx`;
//!   no download happens when set).
//! - **Voice embeddings** — raw little-endian f32 bins, shape
//!   `(510, 256)` (522,240 bytes), one per voice, from
//!   `<repo>/resolve/main/voices/<voice>.bin`. Cached at
//!   `<dirs::data_dir()>/airi-slint/models/kokoro/voices/<voice>.bin`.
//!   Override the directory with `AIRI_QT_KOKORO_VOICES_DIR`.
//!
//! First-run semantics mirror the former Silero VAD lane (`airi-stt::vad`,
//! retired in w7385; no Rust VAD remains — Dart `VadGate` is the production
//! replacement): cache-hit fast path, atomic rename after download,
//! `AIRI_QT_KOKORO_SKIP_DOWNLOAD=1`
//! disables the network path (CI). Live inference is covered by a test gated
//! behind `KOKORO_TEST_MODEL=1`.
//!
//! ## Inference contract (verified against the shipped `model.onnx`)
//!
//! Inputs: `input_ids` int64 `[1, N]` (`[0, *phoneme_ids, 0]`, N ≤ 512),
//! `style` float32 `[1, 256]` (row `n_phonemes - 1` of the voice bin, capped at
//! 509), `speed` float32 `[1]`. Outputs: `waveform` float32
//! `[1, num_samples]` at 24 kHz.
//!
//! ## G2P
//!
//! Text → phonemes uses a local `espeak-ng` binary when available
//! (env `AIRI_QT_ESPEAK` overrides the path, then `PATH` lookup, then
//! `~/.local/espeak-ng/bin/espeak-ng`, then `/usr/bin/espeak-ng`). espeak-ng
//! is the same G2P the upstream `kokoro-onnx` pipeline ships with (`misaki[en]`
//! falls back to it), so quality matches upstream. If no binary is found, a
//! **degraded** rule-based US-English fallback is used (small embedded
//! letter-to-sound map, uppercase letters kept); output quality is materially
//! worse — out-of-dictionary words, stress placement and vowel reduction are
//! approximate. Non-English voices require espeak-ng for non-`en` languages
//! (and are garbage through the fallback).

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use ort::session::Session;
use ort::value::Tensor;
use reqwest::blocking;
use sha2::{Digest, Sha256};

use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::AudioStream;
use crate::wav::wav_from_pcm16;

mod kokoro_vocab;

/// Sample rate of the vocoder output.
pub const SAMPLE_RATE: u32 = 24_000;
/// Rows in each voice embedding bin.
const VOICE_ROWS: usize = 510;
/// Voice embedding width.
const VOICE_DIM: usize = 256;
/// Exact file size of a voice embedding bin.
const VOICE_BIN_BYTES: u64 = (VOICE_ROWS * VOICE_DIM * 4) as u64;
/// sha256 of `onnx/model.onnx` as published at the pinned revision.
const MODEL_SHA256: &str = "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb";
/// Model file name cached under the models dir.
const MODEL_FILE_NAME: &str = "kokoro-v1.0.onnx";
/// Default voice id.
pub const DEFAULT_VOICE: &str = "af_heart";
/// Default repository shard for the model and voice bins.
const REPO: &str = "onnx-community/Kokoro-82M-v1.0-ONNX";

/// Configuration for [`KokoroSynthesizer`].
#[derive(Debug, Clone)]
pub struct KokoroConfig {
    /// Path of the ONNX model file. If missing and `auto_download` is set, the
    /// file is fetched from `REPO` into the models dir.
    pub model_path: PathBuf,
    /// Directory holding voice embedding bins.
    pub voices_dir: PathBuf,
    /// Default voice when a call passes `voice == ""`.
    pub voice: String,
    /// Whether to auto-download missing model/voice files on construction.
    pub auto_download: bool,
    /// Path of the espeak-ng binary; `None` means "degraded rule-based fallback".
    pub espeak_path: Option<PathBuf>,
    /// Timeout for model/voice downloads (seconds). `0` disables.
    pub download_timeout_secs: u64,
}

impl Default for KokoroConfig {
    fn default() -> Self {
        let dir = default_model_dir();
        let model_path = std::env::var_os("AIRI_QT_KOKORO_MODEL")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join(MODEL_FILE_NAME));
        let voices_dir = std::env::var_os("AIRI_QT_KOKORO_VOICES_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("voices"));
        let model_overridden = std::env::var_os("AIRI_QT_KOKORO_MODEL").is_some();
        Self {
            model_path,
            voices_dir,
            voice: DEFAULT_VOICE.into(),
            auto_download: !model_overridden
                && std::env::var_os("AIRI_QT_KOKORO_SKIP_DOWNLOAD").is_none(),
            espeak_path: resolve_espeak(),
            download_timeout_secs: 600,
        }
    }
}

fn default_model_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or(std::env::temp_dir())
        .join("airi-slint")
        .join("models")
        .join("kokoro")
}

/// Locate an espeak-ng binary without a system package manager.
fn resolve_espeak() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AIRI_QT_ESPEAK") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    // PATH scan.
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join("espeak-ng");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    [
        dirs::home_dir().map(|h| h.join(".local/espeak-ng/bin/espeak-ng")),
        Some(PathBuf::from("/usr/local/bin/espeak-ng")),
        Some(PathBuf::from("/usr/bin/espeak-ng")),
    ]
    .into_iter()
    .flatten()
    .find(|candidate| candidate.is_file())
}

/// Static phoneme glyph → token id lookup.
fn phoneme_id(ch: char) -> Option<i64> {
    static LOOKUP: std::sync::LazyLock<BTreeMap<char, i64>> = std::sync::LazyLock::new(|| {
        kokoro_vocab::PHONEME_VOCAB
            .iter()
            .map(|&(c, id)| (c, id))
            .collect()
    });
    LOOKUP.get(&ch).copied()
}

/// Sentence-ish splitter: splits on `.`, `!`, `?`, `;`, newlines, keeping delimiters.
fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | ';' | '\n') {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                out.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(current);
    }
    out
}

/// Rule-based US-English fallback phoneme map (degraded).
fn degraded_g2p(text: &str) -> String {
    let lower: String = text.to_lowercase();
    let digraphs = [
        ("sh", "ʃ"),
        ("ch", "tʃ"),
        ("th", "θ"),
        ("ng", "ŋ"),
        ("ee", "iː"),
        ("oo", "uː"),
        ("ai", "eɪ"),
        ("ay", "eɪ"),
        ("ou", "aʊ"),
        ("ow", "aʊ"),
        ("ph", "f"),
        ("ck", "k"),
    ];
    let singles: BTreeMap<char, &str> = [
        ('a', "æ"),
        ('b', "b"),
        ('c', "k"),
        ('d', "d"),
        ('e', "ɛ"),
        ('f', "f"),
        ('g', "ɡ"),
        ('h', "h"),
        ('i', "ɪ"),
        ('j', "dʒ"),
        ('k', "k"),
        ('l', "l"),
        ('m', "m"),
        ('n', "n"),
        ('o', "ɒ"),
        ('p', "p"),
        ('q', "k"),
        ('r', "ɹ"),
        ('s', "s"),
        ('t', "t"),
        ('u', "ʊ"),
        ('v', "v"),
        ('w', "w"),
        ('x', "ks"),
        ('y', "j"),
        ('z', "z"),
    ]
    .into_iter()
    .collect();

    let mut out = String::with_capacity(lower.len() + 8);
    let mut iter = lower.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == ' ' {
            out.push(' ');
            continue;
        }
        // Try digraphs first.
        if let Some(&next) = iter.peek() {
            let pair = format!("{ch}{next}");
            if let Some(rep) = digraphs.iter().find(|(d, _)| *d == pair.as_str()) {
                out.push_str(rep.1);
                iter.next();
                continue;
            }
        }
        if let Some(rep) = singles.get(&ch) {
            out.push_str(rep)
        } // punctuation and stray glyphs are dropped
    }
    out
}

/// The espeak-ng G2P path: `<bin> -v en-us --ipa=3 -q <text>`.
fn espeak_g2p(espeak: &Path, text: &str) -> Result<String, SpeechError> {
    let output = std::process::Command::new(espeak)
        .args(["-v", "en-us", "--ipa=3", "-q", text])
        .output()
        .map_err(|e| {
            SpeechError::Espeak(format!(
                "failed to spawn espeak-ng at {}: {e}",
                espeak.display()
            ))
        })?;
    if !output.status.success() {
        return Err(SpeechError::Espeak(format!(
            "espeak-ng exited with status {}",
            output.status
        )));
    }
    // espeak-ng emits the IPA transcription + trailing newline.
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

/// Tokenize an IPA phoneme string to model ids, wrapped in boundary ids (0).
fn encode_phonemes(ipa: &str) -> Vec<i64> {
    let mut ids = Vec::with_capacity(ipa.len() + 2);
    ids.push(0);
    for ch in ipa.chars() {
        if let Some(id) = phoneme_id(ch) {
            ids.push(id);
        }
    }
    ids.push(0);
    ids
}

/// In-process Kokoro-82M TTS.
pub struct KokoroSynthesizer {
    config: KokoroConfig,
    session: Arc<Mutex<Option<Arc<Mutex<Session>>>>>,
}

impl std::fmt::Debug for KokoroSynthesizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Diagnostics keep the file identity but never the cache directory.
        let name = |path: &Path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        };
        f.debug_struct("KokoroSynthesizer")
            .field("model_path", &name(&self.config.model_path))
            .field("voices_dir", &name(&self.config.voices_dir))
            .field("voice", &self.config.voice)
            .field("espeak", &self.config.espeak_path.as_deref().and_then(name))
            .finish_non_exhaustive()
    }
}

impl KokoroSynthesizer {
    /// Build a synthesizer. The first synthesis prepares missing weights.
    ///
    /// # Errors
    /// Fails when the model is absent and auto-download is disabled or
    /// the model directories cannot be created.
    pub fn with_config(config: KokoroConfig) -> Result<Self, SpeechError> {
        if let Some(dir) = config.voices_dir.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SpeechError::Io(e.to_string()))?;
        }
        if let Some(parent) = config.model_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SpeechError::Io(e.to_string()))?;
        }
        if !config.model_path.exists() && !config.auto_download {
            return Err(SpeechError::Provider(format!(
                "kokoro model not found at {} and auto-download disabled",
                config.model_path.display()
            )));
        }

        Ok(Self {
            session: Arc::new(Mutex::new(None)),
            config,
        })
    }

    /// Async constructor: ensures the model is present, downloading on a
    /// blocking thread with a timeout. Dropping the returned future cancels
    /// the wait (the blocking download itself may finish in the background
    /// and is verified by size+sha256 before it can land).
    ///
    /// # Errors
    /// Same missing-file errors as [`Self::with_config`], plus a timeout
    /// error when the download exceeds `config.download_timeout_secs`.
    pub async fn with_config_async(config: KokoroConfig) -> Result<Self, SpeechError> {
        let synth = Self::with_config(config)?;
        synth.ensure_model().await?;
        Ok(synth)
    }

    /// Ensure the model file exists, downloading if needed (async).
    pub async fn ensure_model(&self) -> Result<(), SpeechError> {
        if self.config.model_path.exists() {
            return Ok(());
        }
        if !self.config.auto_download {
            return Err(SpeechError::Provider(format!(
                "kokoro model not found at {} and auto-download disabled",
                self.config.model_path.display()
            )));
        }
        let config = self.config.clone();
        let download = tokio::task::spawn_blocking(move || Self::download_model(&config));
        let timeout = self.config.download_timeout_secs;
        if timeout == 0 {
            return download.await.map_err(|e| {
                SpeechError::Provider(format!("kokoro download task panicked: {e}"))
            })?;
        }
        match tokio::time::timeout(std::time::Duration::from_secs(timeout), download).await {
            Ok(result) => result.map_err(|e| {
                SpeechError::Provider(format!("kokoro download task panicked: {e}"))
            })?,
            Err(_) => Err(SpeechError::Provider(format!(
                "kokoro model download timed out after {timeout}s"
            ))),
        }
    }

    fn download_model(config: &KokoroConfig) -> Result<(), SpeechError> {
        let url = format!("https://huggingface.co/{REPO}/resolve/main/onnx/model.onnx");
        let tmp = config.model_path.with_extension("onnx.download");
        {
            let mut file =
                std::fs::File::create(&tmp).map_err(|e| SpeechError::Io(e.to_string()))?;
            let mut resp = blocking::get(&url).map_err(SpeechError::Transport)?;
            if !resp.status().is_success() {
                return Err(SpeechError::Provider(format!(
                    "failed to download kokoro model: HTTP {}",
                    resp.status()
                )));
            }
            resp.copy_to(&mut file).map_err(SpeechError::Transport)?;
            file.flush()
                .map_err(|e| SpeechError::Provider(e.to_string()))?;
        }
        // Verify size before rename so a truncated download never lands.
        let size = std::fs::metadata(&tmp)
            .map_err(|e| SpeechError::Provider(e.to_string()))?
            .len();
        if size != 325_532_232 {
            return Err(SpeechError::Provider(format!(
                "kokoro model moved: got {size} bytes, expected 325,532,232"
            )));
        }
        // sha256 verification before rename (integrity, not just size).
        let mut file = std::fs::File::open(&tmp).map_err(|e| SpeechError::Io(e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| SpeechError::Provider(e.to_string()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let hash = hex_lower(&hasher.finalize());
        if hash != MODEL_SHA256 {
            return Err(SpeechError::Provider(format!(
                "kokoro model sha256 mismatch ({hash})"
            )));
        }
        std::fs::rename(&tmp, &config.model_path).map_err(|e| SpeechError::Io(e.to_string()))?;
        Ok(())
    }

    /// Download a voice bin on first use.
    fn ensure_voice(&self, voice: &str) -> Result<PathBuf, SpeechError> {
        validate_voice_id(voice)?;
        let dest = self.config.voices_dir.join(format!("{voice}.bin"));
        if dest.exists() {
            return Ok(dest);
        }
        if !self.config.auto_download {
            return Err(SpeechError::Provider(format!(
                "voice embedding missing at {} (auto-download disabled)",
                dest.display()
            )));
        }
        let url = format!("https://huggingface.co/{REPO}/resolve/main/voices/{voice}.bin");
        let tmp = dest.with_extension("bin.download");
        {
            let mut file =
                std::fs::File::create(&tmp).map_err(|e| SpeechError::Io(e.to_string()))?;
            let mut resp = blocking::get(&url).map_err(SpeechError::Transport)?;
            if !resp.status().is_success() {
                return Err(SpeechError::Provider(format!(
                    "voice {voice}: HTTP {}",
                    resp.status()
                )));
            }
            resp.copy_to(&mut file).map_err(SpeechError::Transport)?;
            file.flush()
                .map_err(|e| SpeechError::Provider(e.to_string()))?;
        }
        let size = std::fs::metadata(&tmp)
            .map_err(|e| SpeechError::Provider(e.to_string()))?
            .len();
        if size != VOICE_BIN_BYTES {
            return Err(SpeechError::Provider(format!(
                "voice {voice}: got {size} bytes, expected {VOICE_BIN_BYTES}"
            )));
        }
        std::fs::rename(&tmp, &dest).map_err(|e| SpeechError::Io(e.to_string()))?;
        Ok(dest)
    }

    fn session(&self) -> Result<Arc<Mutex<Session>>, SpeechError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| SpeechError::Provider("kokoro session lock poisoned".into()))?;
        if let Some(s) = guard.as_ref() {
            return Ok(Arc::clone(s));
        }
        let env = ort::init()
            .build()
            .map_err(|e| SpeechError::Provider(e.to_string()))?;
        let session = Session::builder(&env)
            .map_err(|e| SpeechError::Provider(e.to_string()))?
            .commit_from_file(&self.config.model_path)
            .map_err(|e| SpeechError::Provider(e.to_string()))?;
        let session = Arc::new(Mutex::new(session));
        *guard = Some(Arc::clone(&session));
        Ok(session)
    }

    fn phonemes(&self, text: &str) -> Result<String, SpeechError> {
        match &self.config.espeak_path {
            Some(path) => espeak_g2p(path, text),
            None => Ok(degraded_g2p(text)),
        }
    }

    /// Read a voice bin; row `n_tokens - 1` (capped at 509) is the style vector.
    fn style_vector(voices_path: &Path, n_tokens: usize) -> Result<Vec<f32>, SpeechError> {
        let bytes = std::fs::read(voices_path).map_err(|e| SpeechError::Io(e.to_string()))?;
        if bytes.len() != VOICE_BIN_BYTES as usize {
            return Err(SpeechError::Provider(format!(
                "voice bin {} is {} bytes, expected {VOICE_BIN_BYTES}",
                voices_path.display(),
                bytes.len()
            )));
        }
        let row = std::cmp::min(n_tokens.saturating_sub(1), VOICE_ROWS - 1);
        let start = row * VOICE_DIM * 4;
        let mut out = Vec::with_capacity(VOICE_DIM);
        for chunk in bytes[start..start + VOICE_DIM * 4].as_chunks::<4>().0 {
            out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(out)
    }

    fn synthesize_segment(
        &self,
        ids: Vec<i64>,
        voices_path: &Path,
        speed: f32,
        request: &Weak<()>,
    ) -> Result<Vec<f32>, SpeechError> {
        let style = Self::style_vector(voices_path, ids.len())?;
        let n = ids.len();
        check_request(request)?;
        let session = self.session()?;

        let input_ids = Tensor::from_array(([1i64, n as i64], ids))
            .map_err(|e| SpeechError::Provider(e.to_string()))?;
        let style_t = Tensor::from_array(([1i64, VOICE_DIM as i64], style))
            .map_err(|e| SpeechError::Provider(e.to_string()))?;
        let speed_t = Tensor::from_array(([1i64], vec![speed]))
            .map_err(|e| SpeechError::Provider(e.to_string()))?;

        let mut guard = session
            .lock()
            .map_err(|_| SpeechError::Provider("kokoro session lock poisoned".into()))?;
        // A stopped preview can have waited behind a chat utterance.
        check_request(request)?;
        let outputs = guard
            .run(ort::inputs![
                "input_ids" => input_ids,
                "style" => style_t,
                "speed" => speed_t,
            ])
            .map_err(|e| SpeechError::Provider(e.to_string()))?;

        let waveform = outputs
            .get("waveform")
            .or_else(|| outputs.get(outputs.keys().next().unwrap_or("")))
            .ok_or_else(|| SpeechError::Provider("kokoro model emitted no waveform".into()))?;
        let (_shape, data) = waveform
            .try_extract_tensor::<f32>()
            .map_err(|e| SpeechError::Provider(e.to_string()))?;
        Ok(data.to_vec())
    }

    /// Whether the degraded (non-espeak) fallback is active.
    pub fn is_degraded(&self) -> bool {
        self.config.espeak_path.is_none()
    }
}

fn validate_voice_id(voice: &str) -> Result<(), SpeechError> {
    if voice.is_empty()
        || voice.len() > 32
        || !voice
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(SpeechError::InvalidConfig(format!(
            "invalid voice id {voice:?}"
        )));
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn check_request(request: &Weak<()>) -> Result<(), SpeechError> {
    if request.strong_count() == 0 {
        return Err(SpeechError::Provider("kokoro synthesis cancelled".into()));
    }
    Ok(())
}

async fn synthesize_segments(
    text: String,
    mut synthesize: impl FnMut(&str, &Weak<()>) -> Result<Option<Vec<f32>>, SpeechError>
        + Send
        + 'static,
) -> Result<Vec<f32>, SpeechError> {
    // Dropping a JoinHandle does not stop spawn_blocking. The caller alone
    // owns this lifetime; an in-flight ONNX call may finish, but the worker
    // cannot keep the request alive or cancel another user of the session.
    let lifetime = Arc::new(());
    let request = Arc::downgrade(&lifetime);
    tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        for segment in split_sentences(&text) {
            check_request(&request)?;
            if let Some(waves) = synthesize(&segment, &request)? {
                all.extend_from_slice(&waves);
                all.extend_from_slice(&[0.0; (SAMPLE_RATE as usize) / 10]); // 0.1 s gap
            }
        }
        Ok(all)
    })
    .await
    .map_err(|e| SpeechError::Provider(format!("kokoro inference task panicked: {e}")))?
}

#[async_trait::async_trait]
impl SpeechSynthesizer for KokoroSynthesizer {
    fn id(&self) -> &str {
        "kokoro-local"
    }

    fn degraded_reason(&self) -> Option<&'static str> {
        if self.is_degraded() {
            Some("espeak-ng not found; degraded rule-based G2P in use")
        } else {
            None
        }
    }

    async fn synthesize(
        &self,
        text: &str,
        voice: &str,
        options: &crate::types::SynthesizeOptions,
    ) -> Result<AudioStream, SpeechError> {
        let voice = if voice.is_empty() {
            &self.config.voice
        } else {
            voice
        };
        validate_voice_id(voice)?;
        self.ensure_model().await?;
        let voice = voice.to_owned();
        let speed = options.speed.unwrap_or(1.0).clamp(0.5, 2.0);
        let text = text.to_owned();

        if self.is_degraded() {
            tracing::warn!(
                "kokoro-local: espeak-ng not found; degraded rule-based G2P in use (install espeak-ng or set AIRI_QT_ESPEAK for full quality)"
            );
        }
        let synth = self.clone_handle();
        let samples = synthesize_segments(text, move |segment, request| {
            let ipa = synth.phonemes(segment)?;
            let ids = encode_phonemes(&ipa);
            if ids.len() <= 2 {
                return Ok(None);
            }
            check_request(request)?;
            let voices = synth.ensure_voice(&voice)?;
            synth
                .synthesize_segment(ids, &voices, speed, request)
                .map(Some)
        })
        .await?;

        if samples.is_empty() {
            return Err(SpeechError::Provider(
                "kokoro produced no audio (empty text?)".into(),
            ));
        }

        let pcm: Vec<u8> = samples
            .into_iter()
            .flat_map(|s| {
                let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                v.to_le_bytes()
            })
            .collect();
        let wav = wav_from_pcm16(&pcm, SAMPLE_RATE, 1);
        let bytes = bytes::Bytes::from(wav);
        let stream = futures_util::stream::once(async move { Ok(bytes) });
        Ok(Box::pin(stream))
    }
}

impl KokoroSynthesizer {
    /// Clone-share the session for the blocking task (the trait's Arc lives
    /// behind a `pub(crate)` boundary, not exposed directly).
    fn clone_handle(&self) -> Self {
        Self {
            config: self.config.clone(),
            session: Arc::clone(&self.session),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_synthesis_stops_before_the_next_sentence() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        use std::time::Duration;

        let timeout = Duration::from_secs(5);
        let (started, segments) = channel();
        let (resume, paused) = channel();
        let mut preview = Box::pin(synthesize_segments(
            "First. Second.".into(),
            move |segment, _| {
                started.send(segment.to_owned()).unwrap();
                if segment == "First." {
                    paused.recv_timeout(timeout).unwrap();
                }
                Ok(Some(vec![0.25]))
            },
        ));
        assert!(futures_util::poll!(&mut preview).is_pending());
        assert_eq!(segments.recv_timeout(timeout).unwrap(), "First.");
        drop(preview);
        resume.send(()).unwrap();
        // Disconnection proves the worker exited, not just that it was slow.
        assert_eq!(
            segments.recv_timeout(timeout),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[tokio::test]
    async fn direct_synthesis_prepares_missing_model_with_cached_voice() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = KokoroConfig {
            model_path: dir.path().join("missing.onnx"),
            voices_dir: dir.path().to_owned(),
            auto_download: false,
            espeak_path: None,
            ..Default::default()
        };
        std::fs::write(dir.path().join("af_heart.bin"), b"cached").unwrap();
        assert!(KokoroSynthesizer::with_config(config.clone()).is_err());
        // Block the staging file before any external request can be issued.
        std::fs::create_dir(config.model_path.with_extension("onnx.download")).unwrap();
        config.auto_download = true;
        let synth = KokoroSynthesizer::with_config(config).unwrap();
        let result = synth
            .synthesize("hello", "af_heart", &Default::default())
            .await;
        assert!(matches!(result, Err(SpeechError::Io(_))));
    }

    #[test]
    fn phoneme_table_has_boundary_glyph() {
        assert_eq!(phoneme_id('$'), Some(0));
    }

    #[test]
    fn vocab_binary_search_hits_all_entries() {
        for (ch, id) in kokoro_vocab::PHONEME_VOCAB.iter() {
            assert_eq!(phoneme_id(*ch), Some(*id));
        }
    }

    #[test]
    fn degraded_g2p_maps_common_words() {
        let out = degraded_g2p("Hi");
        assert_eq!(out, "hɪ");
        assert!(out.chars().all(|c| phoneme_id(c).is_some()));
        assert_eq!(degraded_g2p("Ship it"), "ʃɪp ɪt");
    }

    #[test]
    fn espeak_output_is_used_verbatim_when_present() {
        let out = espeak_g2p(Path::new("definitely-not-espeak"), "hi");
        assert!(
            out.is_err(),
            "missing binary must error, not silently degrade"
        );
    }

    #[test]
    fn punctuation_survives_unknown_glyph() {
        assert_eq!(phoneme_id('☃'), None);
        let with_unknown = encode_phonemes("hello,☃ world!");
        let expected: Vec<i64> = std::iter::once(0)
            .chain("hello, world!".chars().map(|ch| phoneme_id(ch).unwrap()))
            .chain(std::iter::once(0))
            .collect();
        assert_eq!(with_unknown, expected);
        assert_eq!(with_unknown.first(), Some(&0));
        assert_eq!(with_unknown.last(), Some(&0));
    }

    #[test]
    fn encode_phonemes_wraps_boundaries_and_skips_unknown() {
        let ids = encode_phonemes("ək ZWJ\u{200D}x");
        assert_eq!(ids.first(), Some(&0));
        assert_eq!(ids.last(), Some(&0));
        assert!(!ids.contains(&(phoneme_id('\u{200D}').unwrap_or(-1))));
        assert_eq!(ids, [0, 83, 53, 16, 42, 39, 26, 66, 0]);
    }

    #[test]
    fn split_sentences_keeps_delimiters() {
        let segments = split_sentences("Hello world. How are you? Fine!");
        assert_eq!(segments.len(), 3);
        assert!(segments[0].ends_with('.'));
        assert_eq!(segments, ["Hello world.", " How are you?", " Fine!"]);
    }

    #[test]
    fn voice_id_validation_rejects_paths_and_uppercase() {
        assert!(validate_voice_id("af_heart").is_ok());
        assert!(validate_voice_id("../etc").is_err());
        assert!(validate_voice_id("AF_HEART").is_err());
        assert!(validate_voice_id("").is_err());
    }

    #[test]
    fn style_vector_picks_expected_row() {
        // Synthetic voice bin with known floats.
        let mut bytes = vec![0u8; VOICE_BIN_BYTES as usize];
        for row in 0..VOICE_ROWS {
            for dim in 0..VOICE_DIM {
                let v = row as f32 * 1.0 + dim as f32 / 1000.0;
                bytes[(row * VOICE_DIM + dim) * 4..(row * VOICE_DIM + dim) * 4 + 4]
                    .copy_from_slice(&v.to_le_bytes());
            }
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fake.bin");
        std::fs::write(&path, bytes).expect("write");
        let style = KokoroSynthesizer::style_vector(&path, 5).expect("style row");
        assert_eq!(style.len(), VOICE_DIM);
        assert!(
            (style[0] - 4.0).abs() < 1e-6,
            "expected row n-1 = 4, got {}",
            style[0]
        );
    }

    #[test]
    fn wav_output_roundtrip_shape() {
        let pcm: Vec<u8> = (0..480i16).flat_map(|v| v.to_le_bytes()).collect();
        let wav = wav_from_pcm16(&pcm, SAMPLE_RATE, 1);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + pcm.len());
    }

    /// Live inference against real weights, run explicitly with
    /// `KOKORO_TEST_MODEL=1 cargo test -p anima-speech -- --ignored`. Requires
    /// `~/.local/share/airi-slint/models/kokoro/kokoro-v1.0.onnx` (or
    /// `AIRI_QT_KOKORO_MODEL`) and `voices/af_heart.bin`; missing weights fail
    /// loudly instead of skipping.
    #[test]
    #[ignore = "requires Kokoro weights and KOKORO_TEST_MODEL=1"]
    fn live_synthesize_af_heart() {
        assert!(
            std::env::var_os("KOKORO_TEST_MODEL").is_some(),
            "set KOKORO_TEST_MODEL=1 and provision the Kokoro model before running this test"
        );
        let config = KokoroConfig::default();
        assert!(
            config.model_path.is_file(),
            "missing Kokoro model at {}",
            config.model_path.display()
        );
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async {
            let synth = KokoroSynthesizer::with_config(config).expect("kokoro must load");
            let output = synth
                .synthesize(
                    "Hello world.",
                    "af_heart",
                    &crate::types::SynthesizeOptions::default(),
                )
                .await
                .expect("synthesis must succeed");
            use futures_util::TryStreamExt;
            let chunks: Vec<bytes::Bytes> = output.try_collect().await.expect("stream ok");
            let bytes: Vec<u8> = chunks.into_iter().flatten().collect();
            assert!(
                bytes.len() > 10_000,
                "expected >10k bytes of WAV, got {}",
                bytes.len()
            );
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WAVE");
            assert_eq!(&bytes[12..16], b"fmt ");
            assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 1, "PCM");
            assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 1, "mono");
            assert_eq!(
                u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
                SAMPLE_RATE,
                "sample rate"
            );
            let data_len =
                u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
            assert_eq!(
                bytes.len(),
                44 + data_len,
                "data chunk length must match the payload"
            );
            // Non-silence: some PCM sample must be well above zero.
            let mut peak = 0i16;
            for chunk in bytes[44..].as_chunks::<2>().0 {
                let v = i16::from_le_bytes([chunk[0], chunk[1]]);
                peak = peak.max(v.abs());
            }
            assert!(peak > 1000, "expected non-silent audio, peak {peak}");
        });
    }
}

#[cfg(test)]
mod tdd_w009_tests {
    use super::*;

    fn make_config(dir: &Path, espeak: Option<PathBuf>) -> KokoroConfig {
        let model_path = dir.join("kokoro-v1.0.onnx");
        std::fs::write(&model_path, b"not a real model").unwrap();
        KokoroConfig {
            model_path,
            voices_dir: dir.join("voices"),
            voice: DEFAULT_VOICE.into(),
            auto_download: false,
            espeak_path: espeak,
            download_timeout_secs: 0,
        }
    }

    fn write_voice_bin(dir: &Path, voice: &str) -> PathBuf {
        let mut bytes = vec![0u8; VOICE_BIN_BYTES as usize];
        for row in 0..VOICE_ROWS {
            for dim in 0..VOICE_DIM {
                let v = row as f32 + dim as f32 / 1000.0;
                let off = (row * VOICE_DIM + dim) * 4;
                bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(format!("{voice}.bin"));
        std::fs::write(&path, &bytes).unwrap();
        path
    }

    fn synth_in(dir: &Path) -> KokoroSynthesizer {
        KokoroSynthesizer::with_config(make_config(dir, None)).unwrap()
    }

    // --- split_sentences edges ---

    #[test]
    fn split_empty_and_whitespace_only_yield_nothing() {
        assert!(split_sentences("").is_empty());
        assert!(split_sentences("   ").is_empty());
        assert!(split_sentences("  \n\n\t ").is_empty());
    }

    #[test]
    fn split_trailing_segment_without_delimiter_is_kept() {
        assert_eq!(
            split_sentences("No terminator"),
            vec!["No terminator".to_string()]
        );
        assert_eq!(
            split_sentences("One. Two"),
            vec!["One.".to_string(), " Two".to_string()]
        );
    }

    #[test]
    fn split_handles_semicolon_and_newline_delimiters() {
        let segs = split_sentences("a;b\nc.");
        assert_eq!(
            segs,
            vec!["a;".to_string(), "b\n".to_string(), "c.".to_string()]
        );
    }

    #[test]
    fn split_repeated_and_leading_delimiters_each_become_segments() {
        assert_eq!(
            split_sentences("Wow!!"),
            vec!["Wow!".to_string(), "!".to_string()]
        );
        assert_eq!(
            split_sentences(".Hello"),
            vec![".".to_string(), "Hello".to_string()]
        );
        assert_eq!(
            split_sentences("..."),
            vec![".".to_string(), ".".to_string(), ".".to_string()]
        );
    }

    #[test]
    fn split_preserves_surrounding_whitespace_in_segments() {
        let segs = split_sentences("  spaced.  next  ");
        assert_eq!(segs[0], "  spaced.");
        assert_eq!(segs[1], "  next  ");
    }

    // --- degraded_g2p exact behavior ---

    #[test]
    fn degraded_g2p_digraphs_are_exact() {
        assert_eq!(degraded_g2p("ship"), "ʃɪp");
        assert_eq!(degraded_g2p("phone"), "fɒnɛ");
        assert_eq!(degraded_g2p("back"), "bæk");
        assert_eq!(degraded_g2p("meet"), "miːt");
        assert_eq!(degraded_g2p("thing"), "θɪŋ");
        assert_eq!(degraded_g2p("think"), "θɪnk");
        assert_eq!(degraded_g2p("cow"), "kaʊ");
    }

    #[test]
    fn degraded_g2p_lowercases_and_drops_punctuation_and_digits() {
        assert_eq!(degraded_g2p("JUMP"), "dʒʊmp");
        assert_eq!(degraded_g2p("hi5!"), "hɪ");
        assert_eq!(degraded_g2p("a b"), "æ b");
        assert_eq!(degraded_g2p(""), "");
        assert_eq!(degraded_g2p("123!?"), "");
    }

    #[test]
    fn degraded_g2p_expands_x_and_handles_doubled_letters() {
        assert_eq!(degraded_g2p("x"), "ks");
        assert_eq!(degraded_g2p("box"), "bɒks");
        // 'll' has no digraph, so both l's survive.
        assert_eq!(degraded_g2p("hello"), "hɛllɒ");
    }

    // --- encode_phonemes / phoneme_id edges ---

    #[test]
    fn encode_empty_is_only_boundaries() {
        assert_eq!(encode_phonemes(""), vec![0, 0]);
        assert_eq!(encode_phonemes("☃☃"), vec![0, 0]);
    }

    #[test]
    fn encode_known_and_space_glyphs_map_to_vocab_ids() {
        assert_eq!(encode_phonemes("æ"), vec![0, 72, 0]);
        assert_eq!(encode_phonemes(" "), vec![0, 16, 0]);
        assert_eq!(encode_phonemes("ə"), vec![0, 83, 0]);
        // '$' itself is vocab id 0, so it adds an interior boundary.
        assert_eq!(encode_phonemes("$"), vec![0, 0, 0]);
    }

    #[test]
    fn phoneme_id_rejects_digits_newlines_and_zwj() {
        assert_eq!(phoneme_id('1'), None);
        assert_eq!(phoneme_id('\n'), None);
        assert_eq!(phoneme_id('\u{200D}'), None);
        assert_eq!(phoneme_id('Z'), Some(42));
    }

    // --- voice id validation bounds ---

    #[test]
    fn validate_voice_id_length_boundary_and_charset() {
        let max32 = "a".repeat(32);
        assert!(validate_voice_id(&max32).is_ok());
        assert!(validate_voice_id(&"a".repeat(33)).is_err());
        assert!(validate_voice_id("af-heart").is_err());
        assert!(validate_voice_id("af.heart").is_err());
        assert!(validate_voice_id("af/heart").is_err());
        assert!(validate_voice_id("af heart").is_err());
        assert!(validate_voice_id("af_♥").is_err());
        // Digits / leading digit / underscore-only are permitted by the charset rule.
        assert!(validate_voice_id("9voice_2").is_ok());
        assert!(validate_voice_id("_").is_ok());
        let err = validate_voice_id("AF").unwrap_err();
        assert!(matches!(err, SpeechError::InvalidConfig(_)));
        assert!(err.to_string().contains("AF"));
    }

    // --- hex_lower ---

    #[test]
    fn hex_lower_empty_and_known_bytes() {
        assert_eq!(hex_lower(&[]), "");
        assert_eq!(hex_lower(&[0x00, 0x0f, 0xab, 0xff, 0x10]), "000fabff10");
    }

    // --- style_vector rows, caps, and errors ---

    #[test]
    fn style_vector_row_selection_and_cap_at_509() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_voice_bin(dir.path(), "af_heart");
        let row_of = |n: usize| KokoroSynthesizer::style_vector(&path, n).unwrap()[0];
        assert_eq!(row_of(0), 0.0);
        assert_eq!(row_of(1), 0.0);
        assert_eq!(row_of(2), 1.0);
        assert_eq!(row_of(510), 509.0);
        assert_eq!(row_of(511), 509.0);
        assert_eq!(row_of(10_000), 509.0);
        let style = KokoroSynthesizer::style_vector(&path, 5).unwrap();
        assert_eq!(style.len(), VOICE_DIM);
        assert!((style[255] - 4.255).abs() < 1e-6);
    }

    #[test]
    fn style_vector_rejects_wrong_size_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let short = dir.path().join("short.bin");
        std::fs::write(&short, b"too short").unwrap();
        let err = KokoroSynthesizer::style_vector(&short, 3).unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
        assert!(err.to_string().contains("9 bytes"));
        let err = KokoroSynthesizer::style_vector(&dir.path().join("nope.bin"), 3).unwrap_err();
        assert!(matches!(err, SpeechError::Io(_)), "{err}");
    }

    // --- config / construction paths ---

    #[tokio::test]
    async fn with_config_existing_model_succeeds_and_creates_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = make_config(dir.path(), None);
        cfg.model_path = dir.path().join("deep/nested/model.onnx");
        std::fs::create_dir_all(cfg.model_path.parent().unwrap()).unwrap();
        std::fs::write(&cfg.model_path, b"garbage").unwrap();
        // Remove nested dirs to prove with_config recreates them.
        std::fs::remove_dir_all(dir.path().join("deep")).unwrap();
        std::fs::write(dir.path().join("kokoro-v1.0.onnx"), b"garbage").unwrap();
        // model_path parent creation must happen before the existence check result.
        let cfg2 = KokoroConfig {
            model_path: dir.path().join("deep/nested/model.onnx"),
            ..cfg.clone()
        };
        let err = KokoroSynthesizer::with_config(cfg2).unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)));
        assert!(err.to_string().contains("auto-download disabled"));
        // Now write the model into the (recreated) dir and construction succeeds.
        std::fs::write(dir.path().join("deep/nested/model.onnx"), b"garbage").unwrap();
        let synth = KokoroSynthesizer::with_config(cfg).unwrap();
        assert_eq!(synth.id(), "kokoro-local");
        // Garbage weights construct but cannot load at inference, so synthesis fails loudly.
        write_voice_bin(&synth.config.voices_dir, "af_heart");
        let err = synth
            .synthesize("hello.", "af_heart", &Default::default())
            .await
            .err()
            .expect("garbage model bytes must not synthesize");
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
    }

    #[test]
    fn with_config_parent_is_a_file_is_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let cfg = KokoroConfig {
            model_path: blocker.join("model.onnx"),
            voices_dir: dir.path().join("voices"),
            auto_download: false,
            espeak_path: None,
            ..Default::default()
        };
        let err = KokoroSynthesizer::with_config(cfg).unwrap_err();
        assert!(matches!(err, SpeechError::Io(_)), "{err}");
    }

    #[tokio::test]
    async fn with_config_async_existing_model_ok_missing_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let ok = KokoroSynthesizer::with_config_async(make_config(dir.path(), None)).await;
        assert!(ok.is_ok());
        let mut missing = make_config(dir.path(), None);
        missing.model_path = dir.path().join("absent.onnx");
        let err = KokoroSynthesizer::with_config_async(missing)
            .await
            .unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)));
        assert!(err.to_string().contains("absent.onnx"));
    }

    #[tokio::test]
    async fn ensure_model_after_file_deleted_errors_when_download_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = make_config(dir.path(), None);
        let model = cfg.model_path.clone();
        let synth = KokoroSynthesizer::with_config(cfg).unwrap();
        synth.ensure_model().await.unwrap();
        std::fs::remove_file(&model).unwrap();
        let err = synth.ensure_model().await.unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
        assert!(err.to_string().contains("auto-download disabled"));
    }

    #[test]
    fn constants_match_documented_contract() {
        assert_eq!(SAMPLE_RATE, 24_000);
        assert_eq!(DEFAULT_VOICE, "af_heart");
        assert_eq!(VOICE_BIN_BYTES, 510 * 256 * 4);
    }

    // --- ensure_voice paths (no download) ---

    #[test]
    fn ensure_voice_existing_file_short_circuits() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let dest = write_voice_bin(&synth.config.voices_dir, "af_heart");
        let got = synth.ensure_voice("af_heart").unwrap();
        assert_eq!(got, dest);
    }

    #[test]
    fn ensure_voice_missing_and_invalid_errors() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let err = synth.ensure_voice("am_michael").unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
        assert!(err.to_string().contains("am_michael.bin"));
        assert!(err.to_string().contains("auto-download disabled"));
        let err = synth.ensure_voice("../etc").unwrap_err();
        assert!(matches!(err, SpeechError::InvalidConfig(_)));
    }

    // --- phonemes dispatch & espeak paths ---

    #[test]
    fn phonemes_without_espeak_uses_degraded() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        assert_eq!(synth.phonemes("ship").unwrap(), "ʃɪp");
    }

    #[test]
    fn phonemes_with_missing_espeak_binary_errors() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("definitely-not-espeak-ng");
        let synth =
            KokoroSynthesizer::with_config(make_config(dir.path(), Some(missing.clone()))).unwrap();
        let err = synth.phonemes("hi").unwrap_err();
        assert!(matches!(err, SpeechError::Espeak(_)), "{err}");
        assert!(err.to_string().contains("failed to spawn"));
        assert!(!synth.is_degraded());
        assert_eq!(synth.degraded_reason(), None);
    }

    #[cfg(unix)]
    fn write_espeak_script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-espeak-ng");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn espeak_script_output_is_trimmed_and_used_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let bin = write_espeak_script(dir.path(), "printf 'hɛloː\\n\\n'");
        assert_eq!(espeak_g2p(&bin, "hello").unwrap(), "hɛloː");
        let synth = KokoroSynthesizer::with_config(make_config(dir.path(), Some(bin))).unwrap();
        assert_eq!(synth.phonemes("hello").unwrap(), "hɛloː");
    }

    #[cfg(unix)]
    #[test]
    fn espeak_nonzero_exit_is_espeak_error() {
        let dir = tempfile::tempdir().unwrap();
        let bin = write_espeak_script(dir.path(), "exit 7");
        let err = espeak_g2p(&bin, "hi").unwrap_err();
        assert!(matches!(err, SpeechError::Espeak(_)), "{err}");
        assert!(err.to_string().contains("status"));
    }

    // --- degraded / id / debug / clone_handle ---

    #[test]
    fn degraded_flag_and_reason_follow_espeak_presence() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        assert!(synth.is_degraded());
        assert_eq!(
            synth.degraded_reason(),
            Some("espeak-ng not found; degraded rule-based G2P in use")
        );
    }

    #[test]
    fn debug_output_shows_paths_and_voice() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let text = format!("{synth:?}");
        assert!(text.contains("KokoroSynthesizer"), "{text}");
        assert!(text.contains("kokoro-v1.0.onnx"), "{text}");
        assert!(text.contains("af_heart"), "{text}");
        assert!(text.contains("voices"), "{text}");
        // Diagnostics keep the model identity but never expose the cache directory.
        let dir_text = dir.path().display().to_string();
        assert!(!text.contains(&dir_text), "path leaked: {text}");
    }

    #[test]
    fn clone_handle_shares_config_and_degraded_state() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let clone = synth.clone_handle();
        assert!(
            Arc::ptr_eq(&clone.session, &synth.session),
            "session state shared"
        );
        assert_eq!(clone.is_degraded(), synth.is_degraded());
        assert_eq!(clone.config.model_path, synth.config.model_path);
        assert_eq!(clone.config.voices_dir, synth.config.voices_dir);
        assert_eq!(clone.config.voice, synth.config.voice);
        assert_eq!(clone.config.auto_download, synth.config.auto_download);
        // Voice resolution works identically through the clone.
        write_voice_bin(&clone.config.voices_dir, "af_heart");
        assert!(clone.ensure_voice("af_heart").is_ok());
        assert!(synth.ensure_voice("af_heart").is_ok());
    }

    // --- synthesize_segment error ordering ---

    #[test]
    fn synthesize_segment_bad_voice_size_fails_before_session() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let bad = dir.path().join("bad.bin");
        std::fs::write(&bad, b"short").unwrap();
        let lifetime = Arc::new(());
        let err = synth
            .synthesize_segment(vec![0, 72, 0], &bad, 1.0, &Arc::downgrade(&lifetime))
            .unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
        assert!(err.to_string().contains("expected"));
    }

    #[test]
    fn synthesize_segment_missing_model_file_is_provider_error() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = make_config(dir.path(), None);
        let model = cfg.model_path.clone();
        let synth = KokoroSynthesizer::with_config(cfg).unwrap();
        std::fs::remove_file(&model).unwrap();
        let good = write_voice_bin(dir.path(), "af_heart");
        let lifetime = Arc::new(());
        let err = synth
            .synthesize_segment(vec![0, 72, 0], &good, 1.0, &Arc::downgrade(&lifetime))
            .unwrap_err();
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
    }

    // --- synthesize() validation / empty-audio paths ---

    #[tokio::test]
    async fn synthesize_empty_and_whitespace_text_produces_no_audio_error() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        for text in ["", "   ", " \n\t "] {
            let err = synth
                .synthesize(text, "af_heart", &Default::default())
                .await
                .err()
                .expect("expected error");
            assert!(matches!(err, SpeechError::Provider(_)), "{err}");
            assert!(err.to_string().contains("no audio"), "{err}");
        }
    }

    #[tokio::test]
    async fn synthesize_punctuation_and_digits_only_produce_no_audio() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        for text in ["!!!", "123", "?!;"] {
            let err = synth
                .synthesize(text, "af_heart", &Default::default())
                .await
                .err()
                .expect("expected error");
            assert!(err.to_string().contains("no audio"), "{err}");
        }
    }

    #[tokio::test]
    async fn synthesize_invalid_explicit_voice_rejected_before_model_work() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let err = synth
            .synthesize("hello", "../bad", &Default::default())
            .await
            .err()
            .expect("expected error");
        assert!(matches!(err, SpeechError::InvalidConfig(_)), "{err}");
    }

    #[tokio::test]
    async fn synthesize_empty_voice_falls_back_to_invalid_config_voice() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = make_config(dir.path(), None);
        cfg.voice = "BAD VOICE".into();
        let synth = KokoroSynthesizer::with_config(cfg).unwrap();
        let err = synth
            .synthesize("hello", "", &Default::default())
            .await
            .err()
            .expect("expected error");
        assert!(matches!(err, SpeechError::InvalidConfig(_)), "{err}");
        assert!(err.to_string().contains("BAD VOICE"));
    }

    #[tokio::test]
    async fn synthesize_missing_voice_embedding_errors_after_phonemizing() {
        let dir = tempfile::tempdir().unwrap();
        let synth = synth_in(dir.path());
        let err = synth
            .synthesize("hello.", "af_heart", &Default::default())
            .await
            .err()
            .expect("expected error");
        assert!(matches!(err, SpeechError::Provider(_)), "{err}");
        assert!(err.to_string().contains("af_heart.bin"), "{err}");
        assert!(err.to_string().contains("auto-download disabled"), "{err}");
    }
}
