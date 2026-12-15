// SPDX-License-Identifier: MIT

//! Speech-to-text clients.
//!
//! No toolkit dependencies — pure tokio / reqwest. The model
//! download path lives on [`stt::whisper_local::model_path`].
//!
//! Module map:
//!
//! - [`stt`]: the whole-blob [`stt::SttClient`] trait plus streaming
//!   [`stt::SttStream`] sessions over the shared [`stt::SttEvent`] vocabulary.
//! - [`stt::openai`]: [`stt::OpenAiTranscribeClient`] — OpenAI-compatible
//!   multipart transcription (also Groq).
//! - [`stt::deepgram`]: [`stt::DeepgramStreamingClient`] — Deepgram WS
//!   streaming.
//! - [`stt::aliyun`]: [`stt::AliyunNlsClient`] — Alibaba Cloud NLS
//!   `SpeechTranscriber` WS streaming.
//! - [`stt::whisper_local`]: [`stt::WhisperLocalClient`] — on-device
//!   whisper.cpp whole-blob transcription.
//!
//! # Testing
//!
//! `cargo test -p anima-stt --all-targets`. The OpenAI-compatible path runs
//! against an in-process mock TCP server (`tests/common/mod.rs`, raw HTTP/1.1).
//! Whisper tests skip gracefully when their model cannot be obtained; set
//! `AIRI_QT_WHISPER_SKIP_DOWNLOAD=1` to exercise only the cache-hit path.
//!
//! # Deliberately out of scope
//!
//! - Echo cancellation / duplex self-listening.
//! - Composer transcript injection (bridge wiring, later phase).
//! - Resampling: non-16 kHz devices error out.
//! - Aliyun AK/SK token exchange — [`stt::AliyunNlsConfig::token`] is
//!   pre-issued.
//! - Hot-swapping streaming providers mid-session.

pub mod stt;

/// Mono sample rate (Hz) shared by every STT provider.
pub const SAMPLE_RATE_HZ: u32 = 16_000;

pub use stt::{
    AliyunNlsClient, AliyunNlsConfig, DeepgramStreamingClient, OpenAiTranscribeClient, SttClient,
    SttError, SttEvent, SttRequest, SttStream, WhisperLocalClient,
};
