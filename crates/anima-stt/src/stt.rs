// SPDX-License-Identifier: MIT

//! STT (speech-to-text) clients.
//!
//! [`SttClient`] accepts a complete PCM utterance. The OpenAI-compatible
//! client uploads it as a WAV to `POST {base}/audio/transcriptions`.
//! With `whisper-local`, Whisper can transcribe the same request on device.

pub mod openai;
#[cfg(feature = "whisper-local")]
pub mod whisper_local;

pub use openai::{OpenAiTranscribeClient, OPENAI_DEFAULT_MODEL};
#[cfg(feature = "whisper-local")]
pub use whisper_local::{
    ensure_model as ensure_whisper_model, WhisperLocalClient, WhisperModelError,
};

use async_trait::async_trait;
use thiserror::Error;

/// One whole-utterance transcription request.
#[derive(Debug, Clone)]
pub struct SttRequest {
    /// Mono 16-bit little-endian PCM samples.
    pub pcm_s16le: Vec<i16>,
    /// Sample rate in Hz (16000 for everything this crate produces).
    pub sample_rate: u32,
    /// BCP-47 language hint, e.g. `"en"`, `"zh"`. Optional; provider-dependent.
    pub language: Option<String>,
    /// Model override; `None` → provider default (`whisper-1` for OpenAI).
    pub model: Option<String>,
    /// Optional prompt to bias the transcription. Optional.
    pub prompt: Option<String>,
}

impl SttRequest {
    /// Duration of the audio in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        (self.pcm_s16le.len() as u64 * 1000) / self.sample_rate as u64
    }
}

#[derive(Debug, Error)]
pub enum SttError {
    #[error("http transport: {0}")]
    Http(#[from] reqwest::Error),
    #[error("provider returned HTTP {status}: {body}")]
    Provider { status: u16, body: String },
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuration: {0}")]
    Config(String),
    #[error("protocol: {0}")]
    Protocol(String),
}

/// Transcribes one complete utterance at a time.
#[async_trait]
pub trait SttClient: Send + Sync {
    /// Stable client identifier, independent of the configured endpoint.
    fn id(&self) -> &str;
    /// Transcribe a complete PCM blob. Returns the final transcript text.
    async fn transcribe_pcm(&self, req: SttRequest) -> Result<String, SttError>;
}

/// WAV (RIFF) encoding of mono s16 PCM. Public for reuse by tests and the mic pipeline.
pub fn wav_bytes(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_well_formed() {
        let samples = vec![0i16, 100, -100, 32767, -32768];
        let wav = wav_bytes(&samples, crate::SAMPLE_RATE_HZ);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16); // fmt size
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().unwrap()),
            crate::SAMPLE_RATE_HZ
        );
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            samples.len() * 2
        );
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
    }

    #[test]
    fn chunked_pcm_preserves_wav_payload() {
        let first = vec![-32768i16, -100, -1];
        let second = vec![1i16, 100, 32767];
        let mut joined = first.clone();
        joined.extend_from_slice(&second);
        let wav = wav_bytes(&joined, crate::SAMPLE_RATE_HZ);
        assert_eq!(wav.len(), 44 + joined.len() * 2);
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            joined.len() * 2
        );
        assert_eq!(
            &wav[44..],
            joined
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect::<Vec<_>>()
                .as_slice()
        );
        for (i, &sample) in joined.iter().enumerate() {
            assert_eq!(
                i16::from_le_bytes([wav[44 + i * 2], wav[45 + i * 2]]),
                sample
            );
        }
        assert_eq!(&joined[..first.len()], first.as_slice());
        assert_eq!(&joined[first.len()..], second.as_slice());
    }

    #[test]
    fn request_duration_ms() {
        let req = SttRequest {
            pcm_s16le: vec![0; crate::SAMPLE_RATE_HZ as usize],
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        assert_eq!(req.duration_ms(), 1000);
    }
}

#[cfg(test)]
mod tdd_w036_tests {
    use super::*;

    fn make_req(samples: usize, sample_rate: u32) -> SttRequest {
        SttRequest {
            pcm_s16le: vec![0; samples],
            sample_rate,
            language: None,
            model: None,
            prompt: None,
        }
    }

    #[test]
    fn duration_ms_zero_rate_empty_audio_and_truncation() {
        assert_eq!(make_req(16000, 0).duration_ms(), 0);
        assert_eq!(make_req(0, 0).duration_ms(), 0);
        assert_eq!(make_req(0, 16000).duration_ms(), 0);
        assert_eq!(make_req(15999, 16000).duration_ms(), 999);
        assert_eq!(make_req(1, 16000).duration_ms(), 0);
        assert_eq!(make_req(32001, 16000).duration_ms(), 2000);
        assert_eq!(make_req(22050, 44100).duration_ms(), 500);
        assert_eq!(make_req(8000, 8000).duration_ms(), 1000);
    }

    #[test]
    fn wav_bytes_empty_and_custom_rate_header_fields() {
        let empty = wav_bytes(&[], 8000);
        assert_eq!(empty.len(), 44);
        assert_eq!(&empty[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(empty[4..8].try_into().unwrap()), 36);
        assert_eq!(u32::from_le_bytes(empty[24..28].try_into().unwrap()), 8000);
        // byte rate = sample_rate * 2 (mono s16).
        assert_eq!(u32::from_le_bytes(empty[28..32].try_into().unwrap()), 16000);
        assert_eq!(u16::from_le_bytes(empty[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(empty[34..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(empty[40..44].try_into().unwrap()), 0);
        assert!(empty[44..].is_empty());

        let wav = wav_bytes(&[-1], 44100);
        assert_eq!(wav.len(), 46);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 88200);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 2);
        assert_eq!(i16::from_le_bytes([wav[44], wav[45]]), -1);
    }

    #[test]
    fn error_display_covers_non_transport_variants() {
        assert_eq!(
            SttError::Provider {
                status: 429,
                body: "rate limited".to_string(),
            }
            .to_string(),
            "provider returned HTTP 429: rate limited"
        );
        assert_eq!(
            SttError::Config("missing api key".to_string()).to_string(),
            "configuration: missing api key"
        );
        assert_eq!(
            SttError::Protocol("bad frame".to_string()).to_string(),
            "protocol: bad frame"
        );
        let io_err: SttError =
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad pts").into();
        assert_eq!(io_err.to_string(), "io: bad pts");
    }
}
