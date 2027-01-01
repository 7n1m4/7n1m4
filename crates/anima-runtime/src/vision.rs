// SPDX-License-Identifier: MIT

//! Explicit one-shot image description through the saved Vision account.
//!
//! The route reads the saved Vision provider and model, enforces the image,
//! prompt and timeout bounds before any provider work, and never exposes raw
//! provider errors or credentials. It never touches chat turns or drafts.

use std::time::Duration;

use anima_core::settings::VisionSettings;
use anima_llm::ProviderConfig;
use anima_types::{VisionDescribeReply, VisionDescribeRequest};

use crate::RuntimeHandle;

/// Maximum decoded image size accepted for one description (384 KiB).
pub const MAX_IMAGE_BYTES: usize = anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES;
/// Maximum UTF-8 byte length of an optional description prompt (2 KiB).
pub const MAX_PROMPT_BYTES: usize = 2 * 1024;
/// Upper bound for one description request, including provider time.
pub const MAX_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// User-safe outcome of a description request.
#[derive(Debug, thiserror::Error)]
pub enum VisionError {
    /// The request violates the shared bounds; refused before any provider use.
    #[error("{0}")]
    Invalid(&'static str),
    /// No saved cloud Vision provider/model can serve the request.
    #[error("No Vision provider is configured. Choose a cloud provider in Vision settings.")]
    Unavailable,
    /// The local chat engine has no vision input; a cloud provider is required.
    #[error("The local chat engine cannot describe images. Choose a cloud Vision provider.")]
    LocalEngine,
    /// Provider failure without raw diagnostics or credentials.
    #[error("Could not describe this image. Try again.")]
    Failed,
    /// The runtime closed or its worker failed.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
}

impl RuntimeHandle {
    /// One-shot image description through the saved Vision account and model.
    ///
    /// The request image must be at most [`MAX_IMAGE_BYTES`] decoded bytes with
    /// an accepted image MIME type, the prompt at most [`MAX_PROMPT_BYTES`]
    /// UTF-8 bytes and the timeout at most [`MAX_TIMEOUT_MS`]. `provider_id`
    /// and `model` hints are ignored: the saved Vision preference routes the
    /// request. The local `llama-cpp-local` engine is rejected before any
    /// model load is attempted.
    pub async fn describe_vision(
        &self,
        request: VisionDescribeRequest,
    ) -> Result<VisionDescribeReply, VisionError> {
        if request.image.len() > MAX_IMAGE_BYTES {
            return Err(VisionError::Invalid(
                "vision.describe: image too large (max 384 KiB decoded)",
            ));
        }
        if request
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.len() > MAX_PROMPT_BYTES)
        {
            return Err(VisionError::Invalid(
                "vision.describe: prompt too large (max 2 KiB)",
            ));
        }
        if let Err(reason) = request.validate() {
            return Err(VisionError::Invalid(reason));
        }
        let mime_type = request.mime_type.trim().to_ascii_lowercase();
        let timeout = request
            .timeout_ms
            .map(|n| n.clamp(1, MAX_TIMEOUT_MS))
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let (provider_id, config, model, chat) = self
            .read(move |services| {
                let vision = services
                    .core
                    .settings()
                    .load_section::<VisionSettings>()
                    .map_err(|_| VisionError::Unavailable)?;
                let provider = vision.active_provider.trim().to_owned();
                if provider.is_empty() {
                    return Err(VisionError::Unavailable);
                }
                if provider == "llama-cpp-local" {
                    return Err(VisionError::LocalEngine);
                }
                let (dispatch, row) = crate::providers::chat_target(&services.core, &provider)
                    .map_err(|_| VisionError::Unavailable)?
                    .ok_or(VisionError::Unavailable)?;
                if dispatch == "llama-cpp-local" {
                    return Err(VisionError::LocalEngine);
                }
                let config: ProviderConfig = match row {
                    Some(row) => {
                        serde_json::from_value(row.config).map_err(|_| VisionError::Unavailable)?
                    }
                    None => ProviderConfig::default(),
                };
                let model = if vision.active_model.trim().is_empty() {
                    config.model.as_deref().unwrap_or("").to_owned()
                } else {
                    vision.active_model.trim().to_owned()
                };
                if model.is_empty() {
                    return Err(VisionError::Unavailable);
                }
                Ok((dispatch, config, model, services.core.chat.clone()))
            })
            .await?;
        let work = chat.describe_vision(
            &provider_id,
            config,
            &model,
            VisionDescribeRequest {
                provider_id: Some(provider_id.clone()),
                model: Some(model.clone()),
                image: request.image,
                mime_type,
                prompt: request.prompt,
                timeout_ms: Some(timeout),
            },
        );
        tokio::time::timeout(Duration::from_millis(timeout), work)
            .await
            .map_err(|_| VisionError::Failed)?
            .map_err(|_| VisionError::Failed)
    }
}
