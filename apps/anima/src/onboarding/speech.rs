// SPDX-License-Identifier: MIT
//! First-run voice choices and one explicitly requested, draft-scoped sample.

use super::*;
use crate::voice::{Ticket, Work, audio_error};
use anima_runtime::onboarding::{
    SETUP_SPEECH_SAMPLE, SetupSpeech, setup_speech_name, speech_engine,
};
use anima_runtime::voice::{VoiceError, is_virtual_provider};

#[derive(Default)]
pub(in crate::onboarding) struct Preview {
    serial: u64,
    work: Option<Work>,
    status: Option<&'static str>,
}

impl Preview {
    pub(in crate::onboarding) fn invalidate(&mut self, _leaving: bool) {
        // Dropping this work aborts only our request, including a pending PCM receipt.
        self.work = None;
        self.status = None;
    }

    fn finish(&mut self, ticket: &Ticket, message: &'static str) {
        // A Stop action can arrive after completion or after a new request
        // has started without any intervening edits to the draft.
        if self
            .work
            .as_ref()
            .is_some_and(|work| work.ticket.same(ticket))
        {
            self.work = None;
            self.status = Some(message);
        }
    }
}

fn provider(setup: &Setup) -> &str {
    setup.draft["ttsProvider"].as_str().unwrap_or_default()
}

fn destination(provider: &str) -> Option<&'static str> {
    if is_virtual_provider(provider)
        || matches!(
            speech_engine(provider),
            "speech-noop" | "pocket-tts-local" | "moss-nano-local" | "ming3-local"
        )
    {
        return None;
    }
    setup_speech_name(provider)
}

fn current(s: &State, generation: u64) -> bool {
    active(s, Step::Speech) && generation == s.setup.preview_generation
}

fn listen(s: &mut State, generation: u64) {
    let setup = &s.setup;
    let provider = provider(setup);
    if !current(s, generation) || setup.speech.work.is_some() || destination(provider).is_none() {
        return;
    }
    // A later account or output change may revoke this request, never redirect it.
    let Some(route) = s
        .runtime_handle()
        .and_then(|runtime| runtime.voice_route().ok())
    else {
        s.setup.speech.status = Some("Open your local profile before trying voice.");
        return;
    };
    let request = SetupSpeech {
        starter: setup.draft["personaCardId"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        provider: provider.to_owned(),
        model: setup.fields[8].text.clone(),
        voice: setup.fields[7].text.clone(),
        rate: setup.draft["ttsRate"].as_f64(),
        pitch: setup.draft["ttsPitch"].as_f64(),
    };
    let mut work = Work::new(&mut s.setup.speech.serial);
    let ticket = work.ticket.clone();
    let app = s.app.clone();
    let job = s.executor.spawn(async move {
        let result = async {
            if ticket.cancelled() {
                return Err(VoiceError::Cancelled);
            }
            let pcm = route.synthesize_setup_sample(request).await?;
            if ticket.cancelled() {
                return Err(VoiceError::Cancelled);
            }
            route.play_pcm(pcm).await
        }
        .await;
        app.update(move |s, _| {
            if !current(s, generation) {
                return;
            }
            s.setup.speech.finish(
                &ticket,
                if route.output_changed() {
                    audio_error(&VoiceError::Cancelled)
                } else {
                    match result {
                        Ok(()) => "Voice sample played.",
                        Err(error) => audio_error(&error),
                    }
                },
            );
        });
    });
    work.abort = Some(job.abort_handle());
    s.setup.speech.work = Some(work);
    s.setup.speech.status = None;
}

fn sample(s: &State) -> El {
    let t = &s.theme;
    let preview = &s.setup.speech;
    let mut body = col()
        .key("setup-tts-sample")
        .role("group")
        .w_full()
        .min_w(0.0)
        .gap(8.0);
    let selected = provider(&s.setup);
    let Some(name) = destination(selected) else {
        return body.child(theme::hint(
            t,
            "Voice samples are unavailable for this selection.",
        ));
    };
    let disclosure = match speech_engine(selected) {
        "kokoro-local" | "piper-local" => {
            format!("Listen uses {name} on this device without saving these choices.")
        }
        "voicevox" | "aivis-speech" | "player2-speech" | "index-tts-vllm" | "airi-audio-server"
        | "chatterbox" => format!(
            "Listen sends the sample text and voice options to the configured {name} service on this device without saving these choices."
        ),
        _ => format!(
            "Listen sends the sample text and voice options to the configured {name} endpoint without saving these choices. Charges may apply."
        ),
    };
    let generation = s.setup.preview_generation;
    body = body
        .child(theme::title(t, "Voice sample"))
        .child(theme::hint(t, SETUP_SPEECH_SAMPLE))
        .child(theme::hint(t, &disclosure).key("setup-tts-disclosure"));
    // Rune resolves a held press against the current element at its path.
    // Retire that path on draft edits and on each new request, even a retry.
    let action = col()
        .key(format!("setup-tts-action-{generation}-{}", preview.serial))
        .w_full();
    if let Some(work) = &preview.work {
        let ticket = work.ticket.clone();
        return body.child(action.child(theme::button(
            t,
            "setup-tts-stop",
            "Stop voice sample",
            move |s| {
                if current(s, generation) {
                    s.setup.speech.finish(&ticket, "Voice sample stopped.");
                }
            },
        )));
    }
    body = body.child(
        action.child(
            theme::button(t, "setup-tts-preview", "Listen to voice sample", move |s| {
                listen(s, generation)
            })
            .description(SETUP_SPEECH_SAMPLE)
            .disabled(!active(s, Step::Speech)),
        ),
    );
    if let Some(status) = preview.status {
        body = body.child(
            theme::hint(t, status)
                .key("setup-tts-status")
                .role("status"),
        );
    }
    body
}

fn adjustment(
    s: &State,
    key: &str,
    title: &str,
    field: &'static str,
    values: [(&str, &str, f64); 3],
) -> El {
    let selected = s.setup.draft[field].as_f64();
    let mut choices = row().w_full().flex_wrap().gap(8.0).child(radio(
        s,
        &format!("{key}-saved"),
        "Keep saved",
        selected.is_none(),
        move |setup| setup.set(field, Value::Null),
    ));
    for (id, label, value) in values {
        choices = choices.child(radio(
            s,
            &format!("{key}-{id}"),
            label,
            selected == Some(value),
            move |setup| setup.set(field, json!(value)),
        ));
    }
    let mut group = col()
        .key(key)
        .role("radiogroup")
        .label(title)
        .w_full()
        .gap(8.0)
        .child(theme::hint(&s.theme, title));
    if let Some(value) = selected
        && !values.iter().any(|option| option.2 == value)
    {
        group = group.child(theme::hint(&s.theme, &format!("Current choice: {value}")));
    }
    group.child(choices)
}

fn adjustment_controls(s: &State, engine: &str) -> El {
    let pitch = match engine {
        "voicevox" | "aivis-speech" => Some(0.05),
        _ => None,
    };
    if pitch.is_none()
        && !matches!(
            engine,
            "kokoro-local"
                | "openai-audio-speech"
                | "openai-compatible-audio-speech"
                | "comet-api-speech"
                | "xai-audio-speech"
                | "index-tts-vllm"
                | "airi-audio-server"
                | "chatterbox"
                | "player2-speech"
        )
    {
        return theme::hint(
            &s.theme,
            "Speaking rate and voice pitch aren't available for this selection in setup.",
        );
    }
    let body = col().w_full().min_w(0.0).gap(12.0)
        .child(theme::hint(&s.theme, "Launch applies these choices to Voice settings. Keep saved leaves that setting unchanged."))
        .child(adjustment(
            s,
            "setup-tts-rate",
            "Speaking rate",
            "ttsRate",
            [("slow", "Slower · 0.8×", 0.8), ("normal", "Normal · 1×", 1.0), ("fast", "Faster · 1.2×", 1.2)],
        ));
    if let Some(step) = pitch {
        body.child(adjustment(
            s,
            "setup-tts-pitch",
            "Voice pitch",
            "ttsPitch",
            [
                ("low", "Lower", -step),
                ("normal", "Natural", 0.0),
                ("high", "Higher", step),
            ],
        ))
    } else {
        body.child(theme::hint(
            &s.theme,
            "This voice doesn't support pitch adjustment in setup.",
        ))
    }
}

fn adjustments(s: &State, engine: &str) -> El {
    let controls = adjustment_controls(s, engine);
    if s.setup.draft["ttsRate"].is_null() && s.setup.draft["ttsPitch"].is_null() {
        return controls;
    }
    // Restored drafts can contain a global override even when this engine
    // ignores it. Allow recovery without discarding the voice or account.
    let generation = s.setup.preview_generation;
    col().w_full().gap(8.0)
        .child(controls)
        .child(theme::hint(&s.theme, "Launch saves draft adjustments in Voice settings even if this engine ignores them. Clear adjustments to keep both saved settings."))
        .child(theme::button(&s.theme, "setup-tts-reset-adjustments", "Clear adjustments", move |s| {
            if current(s, generation) {
                s.setup.set("ttsRate", Value::Null);
                s.setup.set("ttsPitch", Value::Null);
                s.setup.error = None;
            }
        }))
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let selected = provider(&s.setup);
    let engine = speech_engine(selected);
    let mut body = page(s, "Give your companion a voice");
    let mut listed = false;
    for (key, label, id, help) in [
        (
            "setup-tts-kokoro",
            "Local Kokoro",
            "kokoro-local",
            "Synthesize replies on this device. Kokoro requires a build with local speech support and an installed model.",
        ),
        (
            "setup-tts-pocket",
            "Pocket TTS",
            "pocket-tts-local",
            "Save a Pocket TTS preference. Pocket playback is unavailable in this version.",
        ),
        (
            "setup-tts-moss",
            "Moss Nano",
            "moss-nano-local",
            "Save a Moss Nano preference. Moss playback is unavailable in this version.",
        ),
        (
            "setup-tts-voicevox",
            "VOICEVOX",
            "voicevox",
            "Use a configured VOICEVOX service on this device. Enter a speaker style ID as the voice ID.",
        ),
        (
            "setup-tts-openai",
            "OpenAI speech",
            "openai-audio-speech",
            "Cloud synthesis sends text to OpenAI or its configured endpoint. A configured account and voice are required.",
        ),
        (
            "setup-tts-compatible",
            "OpenAI-compatible speech",
            "openai-compatible-audio-speech",
            "Send text to your configured OpenAI-compatible endpoint. Check the address, account and voice in Provider settings.",
        ),
        (
            "setup-tts-off",
            "No speech",
            "speech-noop",
            "Keep replies silent. You can choose a voice later in Voice settings.",
        ),
    ] {
        listed |= engine == id;
        let control = if engine == id && selected != id {
            // A restored account or legacy alias is distinct from the bare family.
            body = body.child(theme::hint(
                t,
                &format!("This draft uses your saved {label} selection."),
            ));
            choice(
                s,
                key,
                &format!("{label} (primary or default account)"),
                "ttsProvider",
                id,
            )
        } else {
            choice(s, key, label, "ttsProvider", id)
        };
        body = body.child(guided(s, key, control, help));
    }
    if !listed && !engine.is_empty() {
        let message = match setup_speech_name(selected) {
            Some(name) => format!("Your saved {name} selection isn't one of the choices above."),
            None if is_retired_provider_id(selected) => {
                "This speech provider is unavailable. Choose another or No speech before launching."
                    .into()
            }
            None => {
                "Your saved speech provider isn't recognized. Choose another to try a voice sample."
                    .into()
            }
        };
        body = body.child(theme::hint(t, &message));
    }
    let voice_help = match engine {
        "kokoro-local" | "pocket-tts-local" | "moss-nano-local" => {
            "For the local engines above, leave this blank to use your companion's default voice."
        }
        "voicevox" | "aivis-speech" => {
            "Use the speaker style ID from your service. Leave blank to use its configured voice."
        }
        _ => "Use a voice ID from your provider, not a key. Leave blank for a configured voice.",
    };
    if engine == "speech-noop" {
        return body.child(theme::hint(
            t,
            "Speech is off. No text will be sent for playback.",
        ));
    }
    body.child(theme::hint(t, "Changing provider clears the draft model, voice and adjustments."))
        .child(field(s, 8, "setup-tts-model", "Speech model (optional)"))
        .child(guided(s, "setup-tts-voice", field(s, 7, "setup-tts-voice", "Voice ID"), voice_help))
        .child(theme::hint(t, "Kokoro uses a local ONNX file. Leave the model blank for the configured file. Changing provider clears the model field."))
        .child(theme::hint(t, "A local engine needs its model installed. Choosing a voice here does not download a model or start playback."))
        .child(adjustments(s, engine))
        .child(sample(s))
        .child(theme::hint(t, "After setup, adjust pitch and rate in Voice settings. Open Voice → Try a voice to play a sample with your saved settings."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_stop_cannot_cancel_a_new_sample_or_overwrite_its_receipt() {
        let mut preview = Preview::default();
        let first = Work::new(&mut preview.serial);
        let stale = first.ticket.clone();
        preview.work = Some(first);
        preview.finish(&stale, "Voice sample stopped.");
        let next = Work::new(&mut preview.serial);
        let current = next.ticket.clone();
        preview.work = Some(next);
        preview.status = None;
        preview.finish(&stale, "Voice sample stopped.");
        assert!(!current.cancelled());
        assert!(preview.status.is_none());
        preview.finish(&current, "Voice sample played.");
        preview.finish(&stale, "Voice sample stopped.");
        assert_eq!(preview.status, Some("Voice sample played."));
    }
}
