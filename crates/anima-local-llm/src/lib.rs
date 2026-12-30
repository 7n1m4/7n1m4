// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Native in-process LLM inference behind the [`anima_llm::ChatProvider`] trait.
//!
//! Runs GGUF models locally through [`llama-cpp-2`](https://crates.io/crates/llama-cpp-2)
//! (safe-ish bindings over ggerganov's llama.cpp) — no server, no HTTP, no
//! network. The model is loaded **once per provider instance** and cached;
//! callers must reuse the instance (the chat bridge registers it in the
//! shared provider table via `ChatService::register_client`).
//!
//! ## Configuration
//!
//! [`LocalLlmConfig`] carries `model_path`, `context_size` (2048),
//! `temperature` (0.8), `max_tokens` (512), `gpu_layers` (0) and `seed`
//! ([`DEFAULT_SEED`]). In the desktop app it is built from the environment
//! (`AIRI_QT_LLAMA_MODEL`) or the `settings/local-llm` typed section
//! (`{ modelPath, contextSize, temperature, maxTokens, gpuLayers }`) by
//! `airi-core`'s `resolve_provider`.
//!
//! ## Chat formatting
//!
//! If the GGUF carries a chat template, llama.cpp's built-in template engine
//! renders the prompt ([`LlamaModel::chat_template`] +
//! [`LlamaModel::apply_chat_template`], `add_ass = true`). Otherwise the
//! generic `### System:` / `### User:` / `### Assistant:` fallback from
//! [`mod@prompt`] is used — **this is a documented deviation**: it is not a
//! valid template for any specific model and will underperform on
//! template-less GGUFs. A warning is logged when the fallback path is taken.
//!
//! ## Stopping
//!
//! Generation stops at the first of:
//! 1. an EOG or control token (`vocab.is_eog` / `vocab.is_control` — covers
//!    `<|eot_id|>`, `<|im_end|>` & friends when the vocab marks them, which
//!    is the normal case for instruct GGUFs),
//! 2. a plain-text stop pattern from [`stop::DEFAULT_STOP_PATTERNS`]
//!    (`<|eot_id|>`, `<|end|>`, `<|im_end|>`, `<|endoftext|>`,
//!    `<|endofturn|>`, `<|end_of_turn|>`, `### User`) matched across the
//!    decoded text stream with a bounded holdback, or
//! 3. `max_tokens` from the request (or the configured default), or
//! 4. the caller dropping the stream (the blocking generation loop notices
//!    the channel closed and exits — this is the cancellation path).
//!
//! ## Determinism & threading
//!
//! `temperature <= 0` (or NaN/Infinite) selects greedy decoding; otherwise a
//! `top-1 sampled from temp(temperature)` distribution with `dist(seed)`.
//! The seed comes from [`LocalLlmConfig::seed`] for reproducible sampling on
//! a fixed build. `llama_new_context_with_model` mutates model state, so
//! context creation is serialized process-wide ([`CONTEXT_LOCK`]); the
//! contexts themselves are independent and decode concurrently. Inference
//! runs on `tokio::task::spawn_blocking` — never on the async executor.
//!
//! The model itself is `Send + Sync` (read-only weights); the context is
//! created, used and dropped entirely inside one blocking task.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use async_trait::async_trait;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use serde::{Deserialize, Serialize};

mod prompt;
mod stop;
mod tool_call;
mod utf8;

use prompt::{
    append_inline_tool_calls, build_template_messages, fallback_prompt_with_tools,
    prompt_has_bos_marker, tools_system_block,
};
use tool_call::OutputPipeline;
use utf8::PartialUtf8;

/// Provider id registered under the `anima_llm` catalog.
pub const PROVIDER_ID: &str = "llama-cpp-local";

/// Default context size (tokens) — mirrors `settings/local-llm.contextSize`.
pub const DEFAULT_CONTEXT_SIZE: u32 = 2048;
/// Default sampling temperature — mirrors `settings/local-llm.temperature`.
pub const DEFAULT_TEMPERATURE: f64 = 0.8;
/// Default generation cap — mirrors `settings/local-llm.maxTokens`.
pub const DEFAULT_MAX_TOKENS: u32 = 512;
/// Default GPU layer offload — mirrors `settings/local-llm.gpuLayers`
/// (0 = run the whole model on the CPU).
pub const DEFAULT_GPU_LAYERS: i32 = 0;
/// Default RNG seed for the distribution sampler. Fixed so repeated runs on
/// the same build with `temperature > 0` are reproducible; not exposed in
/// `settings/local-llm` (the section mirrors the Electron-facing knobs only).
pub const DEFAULT_SEED: u32 = 0x5EED_5EED;

/// Resolved configuration for a local GGUF chat provider.
///
/// Built by `airi-core` from `AIRI_QT_LLAMA_MODEL` and/or the
/// `settings/local-llm` typed section. `seed` is provider-internal and does
/// not appear in the settings section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLlmConfig {
    /// Absolute path to the `.gguf` model file.
    pub model_path: String,
    /// KV context window in tokens.
    pub context_size: u32,
    /// Sampling temperature. `0.0` selects greedy decoding.
    pub temperature: f64,
    /// Maximum number of tokens to generate per completion.
    pub max_tokens: u32,
    /// Layers to offload to the GPU. `0` = all CPU, negative = all layers.
    pub gpu_layers: i32,
    /// RNG seed for the distribution sampler (ignored for greedy).
    pub seed: u32,
}

impl LocalLlmConfig {
    /// Create a config with the spec defaults (2048 / 0.8 / 512 / 0 layers).
    pub fn new(model_path: impl Into<String>) -> Self {
        Self {
            model_path: model_path.into(),
            context_size: DEFAULT_CONTEXT_SIZE,
            temperature: DEFAULT_TEMPERATURE,
            max_tokens: DEFAULT_MAX_TOKENS,
            gpu_layers: DEFAULT_GPU_LAYERS,
            seed: DEFAULT_SEED,
        }
    }
}

/// Process-wide llama.cpp backend handle.
///
/// `LlamaBackend::init` may only run once per process; a failure is stored
/// so callers get a diagnostic instead of a panic.
static BACKEND: std::sync::LazyLock<Result<LlamaBackend, String>> =
    std::sync::LazyLock::new(|| LlamaBackend::init().map_err(|err| err.to_string()));

fn backend() -> Result<&'static LlamaBackend, LlmError> {
    match &*BACKEND {
        Ok(backend) => Ok(backend),
        Err(err) => Err(LlmError::Provider(format!(
            "llama.cpp backend initialization failed (was it already initialized by another consumer?): {err}"
        ))),
    }
}

/// Serializes `llama_new_context_with_model`, which mutates model state.
static CONTEXT_LOCK: Mutex<()> = Mutex::new(());

/// Native in-process llama.cpp chat provider for GGUF models.
///
/// Loads the model lazily on the first [`stream`](ChatProvider::stream)
/// call (via `spawn_blocking`) and caches it for the lifetime of the
/// instance. Cheap to clone-share: wrap in `Arc` and register once.
pub struct LlamaChatProvider {
    config: LocalLlmConfig,
    model: Arc<Mutex<Option<Arc<LlamaModel>>>>,
}

impl std::fmt::Debug for LlamaChatProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlamaChatProvider")
            .field("config", &self.config)
            .field(
                "model_loaded",
                &self.model.lock().map(|m| m.is_some()).unwrap_or(false),
            )
            .finish()
    }
}

impl LlamaChatProvider {
    /// Create a provider for `config`. The model loads lazily on first use.
    #[must_use]
    pub fn new(config: LocalLlmConfig) -> Self {
        Self {
            config,
            model: Arc::new(Mutex::new(None)),
        }
    }

    /// Keep one active configuration warm. In-flight streams retain their
    /// model independently when a settings change replaces this slot.
    #[must_use]
    pub fn shared(config: LocalLlmConfig) -> Arc<Self> {
        static ACTIVE: Mutex<Option<Arc<LlamaChatProvider>>> = Mutex::new(None);
        let mut slot = ACTIVE.lock().expect("local provider mutex poisoned");
        if let Some(provider) = slot.as_ref().filter(|p| p.config == config) {
            return Arc::clone(provider);
        }
        let provider = Arc::new(Self::new(config));
        let old = slot.replace(Arc::clone(&provider));
        drop(slot);
        drop(old);
        provider
    }

    /// The configuration this provider was built with.
    #[must_use]
    pub fn config(&self) -> &LocalLlmConfig {
        &self.config
    }

    /// File stem of the model path — the id advertised in `models()` and
    /// used to sanity-check `request.model` mismatches (advisory only).
    #[must_use]
    pub fn model_stem(&self) -> String {
        Path::new(&self.config.model_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(PROVIDER_ID)
            .to_string()
    }

    async fn load_model(&self) -> Result<Arc<LlamaModel>, LlmError> {
        let cache = self.model.clone();
        let path = self.config.model_path.clone();
        let gpu_layers = self.config.gpu_layers;
        tokio::task::spawn_blocking(move || {
            let mut guard = cache
                .lock()
                .map_err(|_| LlmError::Provider("model cache mutex poisoned".to_string()))?;
            if let Some(model) = guard.as_ref() {
                return Ok(model.clone());
            }
            let backend = backend()?;
            let params = LlamaModelParams::default();
            let params = if gpu_layers >= 0 {
                params.with_n_gpu_layers(gpu_layers as u32)
            } else {
                // `with_n_gpu_layers` clamps u32::MAX to i32::MAX —
                // effectively "offload every layer".
                params.with_n_gpu_layers(u32::MAX)
            };
            let model = LlamaModel::load_from_file(backend, PathBuf::from(&path), &params)
                .map_err(|err| {
                    LlmError::Provider(format!("failed to load GGUF at {path}: {err}"))
                })?;
            let model = Arc::new(model);
            *guard = Some(model.clone());
            Ok(model)
        })
        .await
        .map_err(|err| LlmError::Provider(format!("model load task failed: {err}")))?
    }
}

#[async_trait]
impl ChatProvider for LlamaChatProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![ModelInfo {
            id: self.model_stem(),
            owned_by: Some("local".to_string()),
        }])
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        // The local GGUF engine has no vision input: image parts are never
        // silently dropped into a text prompt.
        if req.messages.iter().any(|m| m.has_images()) {
            return Err(LlmError::UnsupportedProvider(
                "llama-cpp-local: image input is not supported by the local engine; use a cloud vision provider"
                    .to_string(),
            ));
        }
        let tools_block = tools_system_block(&req.tools)?;
        let path = self.config.model_path.trim().to_string();
        if path.is_empty() {
            return Err(LlmError::InvalidConfig(
                "llama-cpp-local: model path is empty; set AIRI_QT_LLAMA_MODEL or \
                 settings/local-llm.modelPath"
                    .to_string(),
            ));
        }
        if !Path::new(&path).is_file() {
            return Err(LlmError::InvalidConfig(format!(
                "llama-cpp-local: model file not found: {path}"
            )));
        }
        let model = self.load_model().await?;
        let backend = backend()?;
        let config = self.config.clone();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<ChatChunk, LlmError>>();
        tokio::task::spawn_blocking(move || {
            run_generation(model, backend, config, req, tools_block, &tx)
        });
        Ok(Box::pin(async_stream::try_stream! {
            let mut rx = rx;
            while let Some(item) = rx.recv().await {
                match item {
                    Ok(chunk) => yield chunk,
                    Err(err) => Err(err)?,
                }
            }
        }))
    }
}

/// Which sampler the temperature resolves to. Split out for testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SamplerSelection {
    /// Argmax decoding (`temperature <= 0`, NaN, or infinite).
    Greedy,
    /// `temp(t)` + `dist(seed)`.
    Temperature,
}

fn select_sampler(temperature: f64) -> SamplerSelection {
    if temperature.is_finite() && temperature > 0.0 {
        SamplerSelection::Temperature
    } else {
        SamplerSelection::Greedy
    }
}

fn sampler_for(temperature: f64, top_p: Option<f64>, seed: u32) -> LlamaSampler {
    match (select_sampler(temperature), top_p) {
        (SamplerSelection::Greedy, _) => LlamaSampler::greedy(),
        (SamplerSelection::Temperature, Some(p)) => LlamaSampler::chain_simple([
            LlamaSampler::temp(temperature as f32),
            LlamaSampler::top_p(p as f32, 1),
            LlamaSampler::dist(seed),
        ]),
        (SamplerSelection::Temperature, None) => LlamaSampler::chain_simple([
            LlamaSampler::temp(temperature as f32),
            LlamaSampler::dist(seed),
        ]),
    }
}

/// Send a chunk over the channel; returns `false` when the receiver
/// (i.e. the chat service after a user stop) is gone.
fn send_chunk(
    tx: &tokio::sync::mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
    chunk: ChatChunk,
) -> bool {
    tx.send(Ok(chunk)).is_ok()
}

fn send_error(tx: &tokio::sync::mpsc::UnboundedSender<Result<ChatChunk, LlmError>>, err: LlmError) {
    let _ = tx.send(Err(err));
}

/// Blocking generation loop; owns the context for its whole lifetime.
/// Streams deltas over `tx`. Returns when generation finishes, errors, or
/// the receiver drops (cancellation).
#[allow(clippy::too_many_lines)]
fn run_generation(
    model: Arc<LlamaModel>,
    backend: &'static LlamaBackend,
    config: LocalLlmConfig,
    mut req: ChatRequest,
    tools_block: Option<String>,
    tx: &tokio::sync::mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
) {
    let temperature = req.temperature.unwrap_or(config.temperature);
    let max_tokens = req.max_tokens.unwrap_or(config.max_tokens);

    // ---- Build the prompt ------------------------------------------------
    append_inline_tool_calls(&mut req.messages);
    let prompt_messages = build_template_messages(
        req.system.as_deref(),
        &req.messages,
        tools_block.as_deref(),
    );
    let mut template_messages: Vec<LlamaChatMessage> = Vec::with_capacity(prompt_messages.len());
    for message in prompt_messages {
        match LlamaChatMessage::new(message.role.to_string(), message.content) {
            Ok(converted) => template_messages.push(converted),
            Err(err) => {
                let kind = if message.role == "system" {
                    "system"
                } else {
                    "chat"
                };
                send_error(
                    tx,
                    LlmError::InvalidConfig(format!("{kind} message rejected by llama.cpp: {err}")),
                );
                return;
            }
        }
    }

    let prompt = match model.chat_template(None) {
        Ok(template) => match model.apply_chat_template(&template, &template_messages, true) {
            Ok(rendered) => rendered,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "llama-cpp-local: GGUF chat template failed to apply; \
                     falling back to the generic prompt (documented deviation)"
                );
                fallback_prompt_with_tools(
                    req.system.as_deref(),
                    &req.messages,
                    tools_block.as_deref(),
                )
            }
        },
        Err(err) => {
            tracing::warn!(
                error = %err,
                "llama-cpp-local: model has no usable chat template; \
                 falling back to the generic prompt (documented deviation)"
            );
            fallback_prompt_with_tools(
                req.system.as_deref(),
                &req.messages,
                tools_block.as_deref(),
            )
        }
    };

    // ---- Tokenize ---------------------------------------------------------
    let vocab = model.vocab();
    let add_special = vocab.should_add_bos() && !prompt_has_bos_marker(&prompt);
    let tokens = vocab.tokenize(prompt.as_bytes(), add_special, true);
    if tokens.is_empty() {
        send_error(
            tx,
            LlmError::Provider("prompt tokenized to zero tokens".to_string()),
        );
        return;
    }
    let context_size = config.context_size.max(64) as usize;
    if tokens.len() >= context_size {
        send_error(
            tx,
            LlmError::InvalidConfig(format!(
                "prompt of {} tokens exceeds configured contextSize of {context_size}; \
                 raise settings/local-llm.contextSize or shorten the prompt",
                tokens.len()
            )),
        );
        return;
    }
    let budget = (max_tokens as usize).min(context_size - tokens.len());

    // ---- Context ----------------------------------------------------------
    let context_params =
        LlamaContextParams::default().with_n_ctx(NonZeroU32::new(config.context_size.max(64)));
    let ctx_result = {
        let _guard = CONTEXT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        model.new_context(backend, context_params)
    };
    let mut ctx = match ctx_result {
        Ok(ctx) => ctx,
        Err(err) => {
            send_error(
                tx,
                LlmError::Provider(format!("failed to create llama.cpp context: {err}")),
            );
            return;
        }
    };

    // Decode the prompt in chunks; logits only on the final prompt token.
    const DECODE_CHUNK: usize = 2048;
    let mut batch = LlamaBatch::new(DECODE_CHUNK.min(tokens.len()).max(1), 1);
    let mut pos = 0usize;
    while pos < tokens.len() {
        batch.clear();
        let end = (pos + DECODE_CHUNK).min(tokens.len());
        for (offset, &token) in tokens[pos..end].iter().enumerate() {
            let index = pos + offset;
            if batch
                .add(token, index as i32, &[0], index == tokens.len() - 1)
                .is_err()
            {
                send_error(tx, LlmError::Provider("batch add failed".to_string()));
                return;
            }
        }
        if let Err(err) = ctx.decode(&mut batch) {
            send_error(
                tx,
                LlmError::Provider(format!("prompt decode failed: {err}")),
            );
            return;
        }
        pos = end;
    }

    // ---- Generation ---------------------------------------------------------
    let mut sampler = sampler_for(temperature, req.top_p, config.seed);
    let mut utf8 = PartialUtf8::new();
    let mut pipeline = OutputPipeline::new(tools_block.is_some());
    let mut generated = 0usize;
    let finish_reason: &'static str;

    loop {
        if generated >= budget {
            finish_reason = "length";
            break;
        }

        let token: LlamaToken = sampler.sample(&ctx, -1);
        sampler.accept(token);

        if vocab.is_eog(token) || vocab.is_control(token) {
            finish_reason = "stop";
            break;
        }

        let piece = vocab.token_to_piece(token, false, None);
        let text = utf8.push(&piece);
        if !text.is_empty() {
            let (emit, hit) = pipeline.feed(&text);
            if !emit.is_empty() && !send_chunk(tx, ChatChunk::text(emit)) {
                return; // receiver dropped — cancelled
            }
            if hit {
                finish_reason = "stop";
                break;
            }
        }

        batch.clear();
        if batch
            .add(token, (tokens.len() + generated) as i32, &[0], true)
            .is_err()
        {
            send_error(tx, LlmError::Provider("batch add failed".to_string()));
            return;
        }
        if let Err(err) = ctx.decode(&mut batch) {
            send_error(
                tx,
                LlmError::Provider(format!("generation decode failed: {err}")),
            );
            return;
        }
        generated += 1;
    }

    // Flush the partial-UTF-8 tail, stop holdback, and any buffered tool calls.
    let tail = utf8.finish();
    for chunk in pipeline.finish(&tail, finish_reason) {
        if !send_chunk(tx, chunk) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_llm::{ChatMessage, Role};

    #[test]
    fn local_llm_config_defaults_match_spec() {
        let config = LocalLlmConfig::new("/models/test.gguf");
        assert_eq!(config.context_size, 2048);
        assert_eq!(config.temperature, 0.8);
        assert_eq!(config.max_tokens, 512);
        assert_eq!(config.gpu_layers, 0);
        assert_eq!(config.seed, DEFAULT_SEED);
    }

    #[test]
    fn local_llm_config_serializes_camel_case() {
        let config = LocalLlmConfig::new("/models/test.gguf");
        let json = serde_json::to_value(&config).expect("serialize config");
        for key in [
            "modelPath",
            "contextSize",
            "temperature",
            "maxTokens",
            "gpuLayers",
            "seed",
        ] {
            assert!(json.get(key).is_some(), "missing key {key}");
        }
        let roundtrip: LocalLlmConfig = serde_json::from_value(json).expect("deserialize config");
        assert_eq!(roundtrip, config);
    }

    #[test]
    fn sampler_selection_treats_nonpositive_and_nan_as_greedy() {
        assert_eq!(select_sampler(0.0), SamplerSelection::Greedy);
        assert_eq!(select_sampler(-0.5), SamplerSelection::Greedy);
        assert_eq!(select_sampler(f64::NAN), SamplerSelection::Greedy);
        assert_eq!(select_sampler(f64::INFINITY), SamplerSelection::Greedy);
        assert_eq!(select_sampler(0.8), SamplerSelection::Temperature);
        assert_eq!(
            select_sampler(f64::MIN_POSITIVE),
            SamplerSelection::Temperature
        );
    }

    #[test]
    fn seed_plumbing_is_stable_for_reproducible_sampling() {
        // Same config twice → identical seed; changing the path does not
        // perturb it. This is the determinism contract of `dist(seed)`.
        let a = LocalLlmConfig::new("/a.gguf");
        let b = LocalLlmConfig::new("/b.gguf");
        assert_eq!(a.seed, b.seed);
        let mut custom = LocalLlmConfig::new("/c.gguf");
        custom.seed = 42;
        assert_eq!(custom.seed, 42);
    }

    #[test]
    fn model_stem_handles_plain_and_odd_paths() {
        let provider =
            LlamaChatProvider::new(LocalLlmConfig::new("/models/qwen2.5-7b-instruct.gguf"));
        assert_eq!(provider.model_stem(), "qwen2.5-7b-instruct");
        let provider = LlamaChatProvider::new(LocalLlmConfig::new(""));
        assert_eq!(provider.model_stem(), PROVIDER_ID);
    }

    #[tokio::test]
    async fn models_reports_single_local_model() {
        let provider = LlamaChatProvider::new(LocalLlmConfig::new("/models/My Model.gguf"));
        let models = provider.models().await.expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "My Model");
        assert_eq!(models[0].owned_by.as_deref(), Some("local"));
    }

    #[tokio::test]
    async fn stream_rejects_empty_model_path() {
        let provider = LlamaChatProvider::new(LocalLlmConfig::new(""));
        let request = ChatRequest::new(
            PROVIDER_ID,
            vec![ChatMessage {
                role: Role::User,
                content: "hi".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            }],
        );
        let err = match provider.stream(request).await {
            Ok(_) => panic!("empty model path must be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err, LlmError::InvalidConfig(_)));
    }

    #[tokio::test]
    async fn stream_rejects_missing_file() {
        let provider =
            LlamaChatProvider::new(LocalLlmConfig::new("/definitely/does/not/exist/model.gguf"));
        let request = ChatRequest::new(
            PROVIDER_ID,
            vec![ChatMessage {
                role: Role::User,
                content: "hi".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            }],
        );
        let err = match provider.stream(request).await {
            Ok(_) => panic!("missing model file must be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err, LlmError::InvalidConfig(_)));
    }

    /// Live inference smoke test. Requires a real GGUF at `LLAMA_TEST_MODEL`.
    /// Skipped (passes silently with a note on stderr) when the env var is
    /// unset; fails the test when the file is set but unusable.
    #[tokio::test]
    async fn live_generate_four_tokens_from_say_ok() {
        let Ok(model_path) = std::env::var("LLAMA_TEST_MODEL") else {
            eprintln!("LLAMA_TEST_MODEL not set; skipping live inference test");
            return;
        };
        let model_path = model_path.trim().to_string();
        if model_path.is_empty() {
            eprintln!("LLAMA_TEST_MODEL is empty; skipping live inference test");
            return;
        }
        let mut config = LocalLlmConfig::new(model_path);
        config.temperature = 0.0; // greedy — deterministic
        config.max_tokens = 4;
        let provider = LlamaChatProvider::shared(config.clone());
        let request = ChatRequest::new(
            PROVIDER_ID,
            vec![ChatMessage {
                role: Role::User,
                content: "Say 'ok':".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            }],
        );
        let mut stream = provider
            .stream(request.clone())
            .await
            .expect("stream opens");
        use futures_util::StreamExt;
        let mut text = String::new();
        let mut finish_reason = None;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.expect("chunk decodes");
            text.push_str(&chunk.delta);
            if chunk.finish_reason.is_some() {
                finish_reason = chunk.finish_reason;
            }
        }
        assert!(
            finish_reason.is_some(),
            "stream must terminate with a finish reason"
        );
        eprintln!("live inference generated {text:?}, finish={finish_reason:?}");
        let first = provider.load_model().await.unwrap();
        let next = LlamaChatProvider::shared(config);
        let mut stream = next.stream(request).await.unwrap();
        while let Some(chunk) = stream.next().await {
            chunk.unwrap();
        }
        assert!(Arc::ptr_eq(&first, &next.load_model().await.unwrap()));
    }
}

#[cfg(test)]
mod tdd_w031_tests {
    use super::*;
    use anima_llm::{ChatMessage, ImagePart, Role};

    fn text_request() -> ChatRequest {
        ChatRequest::new(
            PROVIDER_ID,
            vec![ChatMessage::text(Role::User, "hi")],
        )
    }

    fn err_message(err: &LlmError) -> String {
        match err {
            LlmError::Provider(msg)
            | LlmError::InvalidConfig(msg)
            | LlmError::UnsupportedProvider(msg) => msg.clone(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn exported_constants_have_spec_values() {
        assert_eq!(PROVIDER_ID, "llama-cpp-local");
        assert_eq!(DEFAULT_CONTEXT_SIZE, 2048);
        assert_eq!(DEFAULT_TEMPERATURE, 0.8);
        assert_eq!(DEFAULT_MAX_TOKENS, 512);
        assert_eq!(DEFAULT_GPU_LAYERS, 0);
        assert_eq!(DEFAULT_SEED, 0x5EED_5EED);
    }

    #[test]
    fn config_custom_fields_roundtrip_and_unknown_keys_are_ignored() {
        let mut config = LocalLlmConfig::new("/models/custom.gguf");
        config.context_size = 8192;
        config.temperature = 0.0;
        config.max_tokens = 1;
        config.gpu_layers = -1;
        config.seed = 7;
        let mut value = serde_json::to_value(&config).expect("serialize");
        value
            .as_object_mut()
            .expect("config serializes as object")
            .insert(
                "someFutureKey".to_string(),
                serde_json::json!("ignored"),
            );
        let roundtrip: LocalLlmConfig =
            serde_json::from_value(value).expect("unknown keys must be tolerated");
        assert_eq!(roundtrip, config);
        assert_eq!(roundtrip.gpu_layers, -1);
        assert_eq!(roundtrip.temperature, 0.0);
    }

    #[test]
    fn config_deserialize_requires_camel_case_fields() {
        assert!(
            serde_json::from_str::<LocalLlmConfig>(r#"{"modelPath":"x.gguf"}"#).is_err(),
            "missing required fields must be rejected, not defaulted"
        );
        let snake = r#"{
            "model_path": "x.gguf",
            "context_size": 2048,
            "temperature": 0.8,
            "max_tokens": 512,
            "gpu_layers": 0,
            "seed": 1
        }"#;
        assert!(
            serde_json::from_str::<LocalLlmConfig>(snake).is_err(),
            "snake_case keys do not satisfy the camelCase wire contract"
        );
    }

    #[test]
    fn config_equality_distinguishes_every_field() {
        // `shared()` reuses a provider only when configs compare equal, so
        // every field must participate in PartialEq.
        let base = LocalLlmConfig::new("/models/base.gguf");
        let mut mutated = base.clone();
        mutated.model_path = "/models/other.gguf".to_string();
        assert_ne!(mutated, base);
        let mut mutated = base.clone();
        mutated.context_size += 1;
        assert_ne!(mutated, base);
        let mut mutated = base.clone();
        mutated.temperature = 0.9;
        assert_ne!(mutated, base);
        let mut mutated = base.clone();
        mutated.max_tokens += 1;
        assert_ne!(mutated, base);
        let mut mutated = base.clone();
        mutated.gpu_layers = 3;
        assert_ne!(mutated, base);
        let mut mutated = base.clone();
        mutated.seed += 1;
        assert_ne!(mutated, base);
        assert_eq!(base.clone(), base);
    }

    #[test]
    fn model_stem_edge_paths_fall_back_or_strip() {
        let stem = |path: &str| LlamaChatProvider::new(LocalLlmConfig::new(path)).model_stem();
        assert_eq!(stem("/"), PROVIDER_ID);
        assert_eq!(stem(".."), PROVIDER_ID);
        assert_eq!(stem("model"), "model");
        assert_eq!(stem("Model.GGUF"), "Model");
        assert_eq!(stem("/m/archive.tar.gguf"), "archive.tar");
        assert_eq!(stem("relative/dir/model.gguf"), "model");
        assert_eq!(stem("/m/モデル.gguf"), "モデル");
        assert_eq!(stem("/m/model.gguf/"), "model");
    }

    #[test]
    fn provider_id_config_accessor_and_debug_before_load() {
        let config = LocalLlmConfig::new("/models/debug-me.gguf");
        let provider = LlamaChatProvider::new(config.clone());
        assert_eq!(provider.id(), PROVIDER_ID);
        assert_eq!(provider.config(), &config);
        let debug = format!("{provider:?}");
        assert!(debug.contains("LlamaChatProvider"), "debug was: {debug}");
        assert!(
            debug.contains("model_loaded: false"),
            "fresh provider must not claim a loaded model: {debug}"
        );
        assert!(
            debug.contains("/models/debug-me.gguf"),
            "debug must expose the configured path: {debug}"
        );
    }

    #[tokio::test]
    async fn debug_reports_model_unloaded_when_cache_mutex_poisoned() {
        let config = LocalLlmConfig::new("/models/p.gguf");
        let provider = LlamaChatProvider::new(config.clone());
        let cache = provider.model.clone();
        let handle = std::thread::spawn(move || {
            let _guard = cache.lock().expect("lock before poisoning");
            panic!("poison the model cache mutex on purpose");
        });
        assert!(handle.join().is_err());
        let debug = format!("{provider:?}");
        assert!(
            debug.contains("model_loaded: false"),
            "poisoned cache must degrade to false, not panic: {debug}"
        );

        match provider.load_model().await {
            Err(LlmError::Provider(message)) => assert_eq!(message, "model cache mutex poisoned"),
            Err(other) => panic!("expected poisoned cache provider error, got {other:?}"),
            Ok(_) => panic!("poisoned cache must not yield a model"),
        }
        assert_eq!(provider.config(), &config);
        let models = provider
            .models()
            .await
            .expect("model identity remains available");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "p");
        assert_eq!(models[0].owned_by.as_deref(), Some("local"));
    }

    #[test]
    fn shared_reuses_same_config_and_replaces_different_config() {
        let a = LocalLlmConfig::new("/models/shared-a.gguf");
        let first = LlamaChatProvider::shared(a.clone());
        let again = LlamaChatProvider::shared(a);
        assert!(Arc::ptr_eq(&first, &again), "equal config must reuse the warm provider");
        let other_config = LocalLlmConfig::new("/models/shared-b.gguf");
        let replaced = LlamaChatProvider::shared(other_config.clone());
        assert!(!Arc::ptr_eq(&first, &replaced));
        assert_eq!(replaced.config(), &other_config);
    }

    #[test]
    fn sampler_selection_more_non_finite_and_signed_zero_edges() {
        assert_eq!(select_sampler(f64::NEG_INFINITY), SamplerSelection::Greedy);
        assert_eq!(select_sampler(-0.0), SamplerSelection::Greedy);
        assert_eq!(select_sampler(-1e-300), SamplerSelection::Greedy);
        assert_eq!(select_sampler(1e-300), SamplerSelection::Temperature);
        assert_eq!(select_sampler(f64::MAX), SamplerSelection::Temperature);
    }

    #[test]
    fn send_chunk_delivers_chunk_then_reports_dropped_receiver() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        assert!(send_chunk(&tx, ChatChunk::text("hello")));
        let delivered = rx.try_recv().expect("chunk delivered").expect("text chunk");
        assert_eq!(delivered.delta, "hello");
        assert_eq!(delivered.finish_reason, None);
        drop(rx);
        assert!(!send_chunk(&tx, ChatChunk::finish("stop")));
    }

    #[test]
    fn send_error_delivers_error_variant_to_receiver() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        send_error(&tx, LlmError::Provider("boom".to_string()));
        let delivered = rx.try_recv().expect("error delivered");
        match delivered {
            Err(LlmError::Provider(msg)) => assert_eq!(msg, "boom"),
            other => panic!("expected Provider error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stream_rejects_whitespace_only_model_path() {
        let provider = LlamaChatProvider::new(LocalLlmConfig::new("  \t  "));
        let err = provider
            .stream(text_request())
            .await
            .err()
            .expect("whitespace-only path must be rejected");
        assert!(matches!(err, LlmError::InvalidConfig(_)), "got {err:?}");
        assert!(err_message(&err).contains("model path is empty"), "got {err:?}");
    }

    #[tokio::test]
    async fn stream_rejects_directory_instead_of_model_file() {
        let dir = std::env::temp_dir();
        let provider =
            LlamaChatProvider::new(LocalLlmConfig::new(dir.to_string_lossy().into_owned()));
        let err = provider
            .stream(text_request())
            .await
            .err()
            .expect("a directory is not a model file");
        assert!(matches!(err, LlmError::InvalidConfig(_)), "got {err:?}");
        let msg = err_message(&err);
        assert!(msg.contains("model file not found"), "got {msg}");
        assert!(msg.contains(&dir.to_string_lossy().into_owned()), "got {msg}");
    }

    #[tokio::test]
    async fn stream_rejects_images_before_path_validation() {
        let image = ImagePart {
            mime_type: "image/png".to_string(),
            data_b64: "AAAA".to_string(),
        };
        let mut request = text_request();
        request.messages.push(ChatMessage::with_images(
            Role::User,
            "",
            vec![image],
        ));
        // Empty path would normally yield InvalidConfig; the image check
        // runs first and must win so images are never silently dropped.
        let provider = LlamaChatProvider::new(LocalLlmConfig::new(""));
        let err = provider
            .stream(request)
            .await
            .err()
            .expect("image input must be rejected");
        assert!(
            matches!(err, LlmError::UnsupportedProvider(_)),
            "image rejection must take precedence, got {err:?}"
        );
        assert!(
            err_message(&err).contains("image input is not supported"),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn models_falls_back_to_provider_id_for_root_path() {
        let provider = LlamaChatProvider::new(LocalLlmConfig::new("/"));
        let models = provider.models().await.expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, PROVIDER_ID);
        assert_eq!(models[0].owned_by.as_deref(), Some("local"));
    }
}

#[cfg(test)]
mod a15_tool_calling_tests {
    use super::*;
    use anima_llm::{ChatMessage, Role, ToolSpec};

    #[tokio::test]
    async fn stream_rejects_malformed_tool_schema_before_loading_model() {
        let mut req = ChatRequest::new(PROVIDER_ID, vec![ChatMessage::text(Role::User, "hi")]);
        req.tools.push(ToolSpec::new(
            "weather::lookup",
            "Look up current weather",
            "{not valid json",
        ));
        let provider = LlamaChatProvider::new(LocalLlmConfig::new("/nonexistent/model.gguf"));
        let err = provider
            .stream(req)
            .await
            .err()
            .expect("malformed tool schema must fail");
        match err {
            LlmError::InvalidConfig(msg) => {
                assert!(
                    msg.contains("weather::lookup"),
                    "expected error mentioning tool name, got: {msg}"
                );
                assert!(
                    msg.contains("parameters_schema"),
                    "expected error mentioning parameters_schema, got: {msg}"
                );
            }
            other => panic!("expected InvalidConfig, got: {other:?}"),
        }
    }
}
