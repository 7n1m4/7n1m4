// SPDX-License-Identifier: MIT

//! Speech error type shared by all clients.

/// Error type for speech synthesis and playback.
#[derive(Debug, thiserror::Error)]
pub enum SpeechError {
    /// I/O or transport failure talking to the provider.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),
    /// Invalid or incomplete provider configuration.
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    /// Provider is registered in the catalog but not ported to Rust.
    #[error("unsupported provider: {0}")]
    UnsupportedProvider(String),
    /// The provider returned a non-success status or an undecodable payload.
    #[error("provider error: {0}")]
    Provider(String),
    /// Decoding the returned audio bytes failed.
    #[error("decode error: {0}")]
    Decode(String),
    /// Audio playback (output device) failed.
    #[error("playback error: {0}")]
    Playback(String),
    /// Local espeak-ng binary could not be spawned / exited non-zero (Kokoro G2P).
    #[error("espeak error: {0}")]
    Espeak(String),
    /// Local I/O failure (model files, voice bins).
    #[error("io error: {0}")]
    Io(String),
}

impl From<std::io::Error> for SpeechError {
    fn from(err: std::io::Error) -> Self {
        SpeechError::Io(format!("io: {err}"))
    }
}
