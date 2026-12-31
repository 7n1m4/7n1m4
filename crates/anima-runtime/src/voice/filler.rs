// SPDX-License-Identifier: MIT

//! One explicitly reviewed phrase, never a second speech or answer owner.

use super::{
    apply_ust, cancel_identity, lock, Inner, Input, IntentOptions, Job, SpeechIntent,
    SpeechPriority, TtsChunker, Voice, VoiceBackend, VoiceError, VoiceRoute,
};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::time::{sleep, sleep_until, Instant};

pub(super) struct Filler {
    text: String,
    prepare_until: Instant,
    playback: Duration,
}

// A reviewed phrase must survive even the final control filtering, whitespace
// folding and segmentation. Don't send a first chunk and discover a second later.
pub(crate) fn filler_phrase(text: &str) -> bool {
    let mut chunker = TtsChunker::default();
    text.chars().nth(chunker.max).is_none()
        && matches!(chunker.finish_part(text).as_slice(), [only] if only == text)
}

/// A revoker, not an owning speech intent. A completed turn may release its
/// ticket while an already-playing phrase finishes ahead of the queued answer.
pub(crate) struct FillerTicket {
    inner: Weak<Inner>,
    job: Weak<Job>,
}

impl FillerTicket {
    pub(crate) fn cancel_if_unstarted(&self) {
        let (Some(inner), Some(job)) = (self.inner.upgrade(), self.job.upgrade()) else {
            return;
        };
        // Voice::play sets started under this very lock. A first answer must
        // either revoke preparation or leave a playing clip intact, never both.
        let mut queue = lock(&inner.queue);
        let started = lock(&job.progress).started.is_some();
        if !started {
            cancel_identity(&mut queue, &job);
        }
    }

    pub(crate) fn cancel(&self) {
        if let Some(job) = self.job.upgrade() {
            SpeechIntent::revoke(&self.inner, &job);
        }
    }
}

impl VoiceRoute {
    #[cfg(test)]
    pub(crate) fn with_filler_backend(mut self, backend: Arc<dyn VoiceBackend>) -> Self {
        self.filler_backend = Some(backend);
        self
    }

    pub(crate) fn try_filler(
        &self,
        text: String,
        preparation: Duration,
        playback: Duration,
    ) -> Option<FillerTicket> {
        if preparation.is_zero() || playback.is_zero() || !filler_phrase(&text) {
            return None;
        }
        let filler = Filler {
            text,
            prepare_until: Instant::now() + preparation.min(Duration::from_millis(3_200)),
            playback: playback.min(Duration::from_secs(10)),
        };
        let (voice, backend) = self.runtime_backend(true).ok()?;
        let backend: Arc<dyn VoiceBackend> = Arc::new(backend);
        #[cfg(test)]
        let backend = self.filler_backend.clone().unwrap_or(backend);
        let job = voice
            .admit(
                backend,
                Input::Filler(filler),
                IntentOptions {
                    priority: SpeechPriority::Low,
                    ..Default::default()
                },
                Some(self),
            )
            .ok()?;
        Some(FillerTicket {
            inner: Arc::downgrade(&voice.inner),
            job: Arc::downgrade(&job),
        })
    }
}

impl Voice {
    pub(super) async fn process_filler(
        &self,
        job: &Arc<Job>,
        backend: &dyn VoiceBackend,
        filler: Filler,
    ) -> Result<(), VoiceError> {
        let prepare = async {
            let settings = Self::settings(job, backend).await?;
            // The complete phrase was already proved to be a single exact
            // chunk. A profile may veto it, but may not substitute other words.
            if !settings.speech_enabled
                || (settings.ust.enabled
                    && apply_ust(&filler.text, Some(&settings.ust)) != filler.text)
                || Instant::now() >= filler.prepare_until
            {
                return Err(VoiceError::Cancelled);
            }
            let pcm = Self::synthesize(job, backend, &filler.text).await?;
            Ok((settings, pcm))
        };
        // Optional audio failure isn't a failed answer. Don't emit an unscoped
        // error or retry it. The deadline includes waiting for saved settings.
        let (settings, pcm) = tokio::select! {
            biased;
            _ = sleep_until(filler.prepare_until) => return Err(VoiceError::Cancelled),
            result = prepare => result.map_err(|_| VoiceError::Cancelled)?,
        };
        let play = self.play(
            job,
            backend,
            pcm,
            &settings,
            None,
            Some(filler.prepare_until),
        );
        tokio::pin!(play);
        let result = tokio::select! {
            biased;
            _ = sleep(filler.playback) => Err(VoiceError::Cancelled),
            result = &mut play => result,
        };
        if result.is_err() {
            // Set the device flag before dropping a held playback future. The
            // sole pump will then advance to the queued answer, if any.
            cancel_identity(&mut lock(&self.inner.queue), job);
        }
        result
    }
}
