// SPDX-License-Identifier: MIT
//! Guided shortcuts for the same profile, theme and provider fields as manual setup.

use super::*;
use crate::settings::appearance::{GROUPS, SWATCHES};
use anima_core::settings::ThemeSettings;
use anima_runtime::provider_tools::{ChatConnection, ProviderToolsError, ValidationResult};
use tokio::sync::oneshot;

// Requests, not a list of translated interfaces.
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ja", "Japanese"),
    ("zh-Hans", "Simplified Chinese"),
    ("zh-Hant", "Traditional Chinese"),
    ("ko", "Korean"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("ru", "Russian"),
    ("vi", "Vietnamese"),
    ("id", "Indonesian"),
    ("th", "Thai"),
];

// The Settings palette uses the family name for its representative swatch.
// Here each family has its own heading, so name the individual colors.
fn accent_name(key: &str, label: &'static str) -> &'static str {
    match key {
        "crimson" => "Crimson",
        "emerald" => "Emerald",
        "cyan" => "Cyan",
        "cerulean" => "Cerulean",
        "indigo" => "Indigo",
        _ => label,
    }
}

fn set_accent(s: &mut State, hue: Value) {
    if active(s, Step::Appearance) {
        s.setup.set("themeHue", hue);
    }
}

fn palette(s: &State, active: Option<f64>) -> El {
    let t = &s.theme;
    let mut palette = col().w_full().min_w(0.0).gap(12.0)
        .child(theme::title(t, "Accent color"))
        .child(theme::hint(t, "Choose a fixed color for buttons and highlights. This turns off dynamic hue when you launch. The default is Cyan."));
    for (index, &(group, title)) in GROUPS.iter().enumerate() {
        let mut colors = row().w_full().flex_wrap().gap(8.0);
        for swatch in SWATCHES.iter().filter(|swatch| swatch.group == group) {
            let hue = swatch.hue;
            colors = colors.child(
                swatch
                    .button(
                        t,
                        &format!("setup-accent-{}", swatch.key),
                        accent_name(swatch.key, swatch.label),
                        active.is_some_and(|angle| (angle - hue).abs() < 0.001),
                        move |s| set_accent(s, json!(hue)),
                    )
                    .min_w(176.0),
            );
        }
        palette = palette.child(
            col()
                .key(format!("setup-accent-group-{index}"))
                .role("group")
                .label(title)
                .w_full()
                .gap(8.0)
                .child(theme::title(t, title))
                .child(colors),
        );
    }
    palette
        .child(guided(
            s,
            "setup-accent-reset",
            theme::button(t, "setup-accent-reset", "Reset to Anima cyan", |s| {
                set_accent(s, json!(ThemeSettings::default().hue));
            }),
            "Language and theme stay on this device. There is no automatic sync.",
        ))
        .child(theme::button(
            t,
            "setup-accent-keep",
            "Keep current accent",
            |s| set_accent(s, Value::Null),
        ))
}

pub(super) fn appearance(s: &State) -> El {
    let t = &s.theme;
    let active = s.setup.draft["themeHue"]
        .as_f64()
        .filter(|hue| (0.0..360.0).contains(hue))
        .or_else(|| (!s.theme_settings.hue_dynamic).then_some(s.theme_settings.hue));
    let accent = match active {
        None => "Active accent: Dynamic".to_owned(),
        Some(hue) => {
            let name = SWATCHES
                .iter()
                .find(|swatch| (swatch.hue - hue).abs() < 0.001)
                .map_or("Custom", |swatch| accent_name(swatch.key, swatch.label));
            format!("Active accent: {name} ({hue:.2}°)")
        }
    };
    let request = LANGUAGES
        .iter()
        .find(|&&(code, _)| s.setup.draft["language"] == code);
    let expanded = s.setup.appearance_expanded;
    let mut body = page(s, "Language & Appearance")
        .child(theme::hint(t, "Choose a theme for this device. You can change the theme and accent color later in Appearance."))
        .child(guided(s, "setup-theme-dark", choice(s, "setup-theme-dark", "Dark", "themeMode", "dark"), "Light text on dark surfaces."))
        .child(guided(s, "setup-theme-light", choice(s, "setup-theme-light", "Light", "themeMode", "light"), "Dark text on light surfaces."))
        .child(choice(s, "setup-theme-current", "Keep current theme", "themeMode", "system"))
        .child(guided(s, "setup-language-en", choice(s, "setup-language-en", "English", "language", "en"), "English is the only interface language available here. This choice does not change the speaking voice."));
    if let Some(&(code, name)) = request {
        body = body.child(
            theme::hint(t, &format!("Requested language: {name} ({code})"))
                .key("setup-language-request"),
        );
    } else {
        body = body.child(theme::hint(
            t,
            "Keep your current language preference or choose one below.",
        ));
    }
    body = body
        .child(
            theme::hint(t, &accent)
                .key("setup-accent-active")
                .role("status"),
        )
        .child(
            theme::button(
                t,
                "setup-appearance-options",
                if expanded {
                    "Hide options"
                } else {
                    "Languages & accents"
                },
                |s| {
                    if super::active(s, Step::Appearance) {
                        s.setup.appearance_expanded = !s.setup.appearance_expanded;
                    }
                },
            )
            .expanded(expanded)
            .controls("setup-appearance-choices"),
        );
    if expanded {
        let mut languages = row().w_full().flex_wrap().gap(8.0);
        for &(code, name) in &LANGUAGES[1..] {
            languages = languages.child(choice(
                s,
                &format!("setup-language-{code}"),
                name,
                "language",
                code,
            ));
        }
        body = body.child(col().key("setup-appearance-choices").role("group").w_full().min_w(0.0).gap(12.0)
            .child(theme::hint(t, &format!("{} language preferences, including English. Menus stay in English in this version.", LANGUAGES.len())))
            .child(languages).child(palette(s, active)));
    }
    if !s.setup_completed && s.setup.draft["quickStart"] != true {
        body = body.child(theme::hint(
            t,
            "Continue to Experience to choose a preset or adjust individual modules.",
        ));
    }
    body
}

// Template lines are ordinary editable profile text, not hidden instructions or
// another identity store. Only an exact, unedited example can be replaced.
fn template_line(
    text: &str,
    title: &str,
    options: &[(&str, &str)],
) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for part in text.split_inclusive('\n') {
        let line = part.trim_end_matches(['\r', '\n']);
        if let Some(value) = line
            .strip_prefix(title)
            .and_then(|rest| rest.strip_prefix(": "))
            && options.iter().any(|(_, label)| *label == value)
        {
            let end = start + line.len();
            return Some(end - value.len()..end);
        }
        start += part.len();
    }
    None
}

fn profile_examples(
    s: &State,
    id: &str,
    title: &'static str,
    options: &'static [(&str, &str)],
) -> El {
    let t = &s.theme;
    let text = &s.setup.fields[1].text;
    let current = template_line(text, title, options).map(|range| &text[range]);
    let mut controls = row().w_full().flex_wrap().gap(8.0);
    for &(key, label) in options {
        let key = format!("setup-{id}-{key}");
        controls = controls.child(radio(
            s,
            &key,
            label,
            current == Some(label),
            move |setup| {
                let mut text = setup.fields[1].text.clone();
                if let Some(range) = template_line(&text, title, options) {
                    text.replace_range(range, label);
                } else {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(title);
                    text.push_str(": ");
                    text.push_str(label);
                }
                setup.set_text(1, &text);
            },
        ));
    }
    col()
        .key(format!("setup-{id}"))
        .role("radiogroup")
        .label(title)
        .w_full()
        .gap(8.0)
        .child(theme::title(t, title))
        .child(controls)
}

pub(super) fn profile(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Who are you?")
        .child(theme::hint(t, "Your profile can be sent to the conversation provider. Include only what you want to share."))
        .child(guided(s, "setup-user-name", field(s, 0, "setup-user-name", "Your name"), "For example, Alex. Some starter greetings use this name. Leave it blank to use “there” in those greetings without erasing your saved profile name."))
        .child(guided(s, "setup-user-bio", field(s, 1, "setup-user-bio", "About you"), "Optional. Share a few interests or how you like to spend your time."))
        .child(theme::hint(t, "Choose an example below to add a line to About you. You can edit or remove it there. Choosing another example replaces only that template line."))
        .child(profile_examples(s, "pronouns", "Pronouns", &[("he", "he/him"), ("she", "she/her"), ("they", "they/them")])
            .child(theme::hint(t, "How should your companion refer to you? You can write your own pronouns in About you.")))
        .child(profile_examples(s, "gender", "Gender", &[("male", "Male"), ("female", "Female"), ("nonbinary", "Non-binary"), ("private", "Prefer not to say")]))
        .child(profile_examples(s, "relationship", "Relationship", &[("friend", "Close friend"), ("assistant", "Professional assistant"), ("romantic", "Affectionate partner"), ("mentor", "Mentor and advisor"), ("student", "Curious apprentice")]))
        .child(guided(s, "setup-user-prompt", field(s, 2, "setup-user-prompt", "How you would like to be described"), "Optional visual description. For example: short hair, casual clothes and a warm smile. Edit the example or write your own. This is profile context, not an image request. Leave out anything you want to keep private."));
    if s.setup.fields[2].text.is_empty() {
        body = body.child(theme::button(
            t,
            "setup-visual-example",
            "Use visual example",
            |s| {
                if active(s, Step::Profile) && s.setup.fields[2].text.is_empty() {
                    s.setup
                        .set_text(2, "Short hair, casual clothes and a warm smile.");
                }
            },
        ));
    }
    body
}

#[derive(Default)]
pub(in crate::onboarding) struct Preview {
    target: Option<ChatConnection>,
    refresh: u64,
    loading: bool,
    cancel: Option<oneshot::Sender<()>>,
    result: Option<ValidationResult>,
    issue: Option<&'static str>,
}

impl Preview {
    pub(in crate::onboarding) fn invalidate(&mut self, _leaving: bool) {
        // Dropping the sender also cancels an in-flight discovery request.
        *self = Self::default();
    }

    fn ready(&self) -> bool {
        self.target.is_some() && !self.loading && self.cancel.is_none()
    }
}

fn current(s: &State, generation: u64) -> bool {
    active(s, Step::Consciousness) && generation == s.setup.preview_generation
}

// Mount and provider invalidations only inspect local metadata. Validation
// itself emits ProvidersChanged: retain its receipt only for the same snapshot.
pub(in crate::onboarding) fn provider_changed(s: &mut State) {
    let selected = s.setup.fields[5].text.trim();
    if !active(s, Step::Consciousness)
        || selected.is_empty()
        || is_retired_provider_id(selected)
        || is_reserved_on_device(selected)
    {
        return;
    }
    let selected = selected.to_owned();
    let generation = s.setup.preview_generation;
    let preview = &mut s.setup.account;
    preview.refresh = preview.refresh.wrapping_add(1);
    preview.loading = true;
    let refresh = preview.refresh;
    s.task(
        move |runtime| async move { runtime.prepare_chat_connection(&selected).await },
        move |s, result| {
            if !current(s, generation) || refresh != s.setup.account.refresh {
                return;
            }
            let preview = &mut s.setup.account;
            preview.loading = false;
            if preview.target.is_some() {
                if preview.target.as_ref() == result.as_ref().ok() {
                    return;
                }
                s.setup.invalidate_preview(false);
            }
            let preview = &mut s.setup.account;
            match result {
                Ok(target) => {
                    preview.target = Some(target);
                    preview.issue = None;
                }
                Err(error) => {
                    preview.issue = Some(match error {
                        ProviderToolsError::Disabled => "This saved account is disabled. Enable it in Provider settings.",
                        ProviderToolsError::MissingAccount => "No matching saved account. Add one in Provider settings.",
                        ProviderToolsError::Unavailable => "Connection testing is unavailable for this provider. No check was made.",
                        ProviderToolsError::InvalidConfiguration => "Check the provider ID and complete the account and its credentials in Provider settings.",
                        _ => "Could not read the saved account. Check Provider settings.",
                    });
                }
            }
        },
    );
}

fn test_connection(s: &mut State, generation: u64) {
    if !current(s, generation) || !s.setup.account.ready() {
        return;
    }
    let preview = &mut s.setup.account;
    let Some(target) = preview.target.clone() else {
        return;
    };
    let (cancel, canceled) = oneshot::channel();
    preview.cancel = Some(cancel);
    preview.result = None;
    preview.issue = None;
    s.task(
        move |runtime| async move {
            tokio::select! {
                biased;
                _ = canceled => None,
                result = runtime.validate_chat_connection(target) => Some(result),
            }
        },
        move |s, result| {
            let Some(result) = result else { return };
            if !current(s, generation) {
                return;
            }
            let preview = &mut s.setup.account;
            preview.cancel = None;
            match result {
                Ok(result) => preview.result = Some(result),
                Err(ProviderToolsError::ConfigurationChanged) => s.setup.invalidate_preview(false),
                Err(ProviderToolsError::Superseded) => {
                    preview.issue =
                        Some("A newer check replaced this one. Test again to see a new result.");
                }
                Err(_) => preview.issue = Some("Could not check the saved account. Try again."),
            }
        },
    );
}

fn connection(s: &State) -> El {
    let t = &s.theme;
    let preview = &s.setup.account;
    let generation = s.setup.preview_generation;
    let provider = s.setup.fields[5].text.trim();
    let selected = !provider.is_empty();
    let retired = is_retired_provider_id(provider);
    let local_only = is_reserved_on_device(provider);
    let enabled = !retired && !local_only && active(s, Step::Consciousness);
    let status = if local_only {
        theme::hint(
            t,
            "This on-device engine is unavailable in this build. No connection will be made.",
        )
        .role("status")
    } else if retired {
        theme::hint(
            t,
            "This provider is unavailable. Choose another before launching.",
        )
        .role("alert")
    } else if !selected {
        theme::hint(t, "Choose a saved provider to test its connection.").role("status")
    } else if preview.cancel.is_some() {
        theme::hint(t, "Testing the saved account…").role("status")
    } else if preview.loading || (enabled && preview.target.is_none() && preview.issue.is_none()) {
        theme::hint(t, "Reading saved account…").role("status")
    } else if let Some(issue) = preview.issue {
        theme::hint(t, issue).role(if preview.target.is_some() {
            "alert"
        } else {
            "status"
        })
    } else if let Some(result) = &preview.result {
        crate::providers::validation_feedback(s, result, true)
    } else if preview.target.is_some() {
        theme::hint(t, "Saved account found. Connection not tested.").role("status")
    } else {
        theme::hint(t, "Connection not tested.").role("status")
    };
    let mut disclosure = theme::hint(
        t,
        "Test connection requests a model list from the saved provider using its saved credentials. It sends no conversation and does not test the selected model.",
    );
    if enabled && selected && preview.target.is_none() && preview.issue.is_none() {
        disclosure = disclosure
            .key("setup-account-read")
            .on_mount(move |s: &mut State, _| {
                if current(s, generation) && !s.setup.account.loading {
                    provider_changed(s);
                }
            });
    }
    // A press held through the local read must not rebind to another ready account.
    col()
        .key(format!("setup-saved-account-{generation}"))
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(disclosure)
        .child(
            theme::button(t, "setup-test-connection", "Test connection", move |s| {
                test_connection(s, generation)
            })
            .disabled(!enabled || !preview.ready()),
        )
        .child(status.key("setup-connection-status"))
}

pub(super) fn reasoning(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Choose a reasoning engine")
        .child(theme::hint(t, "A provider is needed before your companion can answer. An on-device engine needs an installed model. A cloud provider receives the conversation."))
        .child(theme::hint(t, "Pick a common provider ID or enter your own. Choosing a different provider below clears the model. These shortcuts do not create or verify an account."));
    let registry = anima_llm::ProviderRegistry::new();
    for (group, title, ids, help) in [
        (
            "cloud",
            "Cloud providers",
            &["openai", "openai-compatible", "openrouter-ai", "groq"][..],
            "Configure the account in Provider settings before chatting.",
        ),
        (
            "local",
            "Local servers",
            &["ollama", "lm-studio"][..],
            "These default to a local server. Check the configured endpoint before sharing private information.",
        ),
    ] {
        let mut controls = row().w_full().flex_wrap().gap(8.0);
        for &id in ids {
            let provider = registry.get(id).expect("built-in chat provider");
            let selected = s.setup.fields[5].text == id;
            let key = format!("setup-provider-{id}");
            controls = controls.child(
                radio(s, &key, provider.label, selected, move |setup| {
                    if setup.fields[5].text != id {
                        setup.set_text(5, id);
                        setup.set_text(6, "");
                    }
                })
                .description(help),
            );
        }
        body = body.child(
            col()
                .key(format!("setup-providers-{group}"))
                .role("group")
                .label(title)
                .w_full()
                .gap(8.0)
                .child(theme::title(t, title))
                .child(controls)
                .child(theme::hint(t, help)),
        );
    }
    body.child(field(s, 5, "setup-llm-provider", "Provider ID (optional)"))
        .child(field(s, 6, "setup-llm-model", "Model ID (optional)"))
        .child(theme::hint(t, "Leave these blank to use defaults. Saving an ID does not test the connection."))
        .child(connection(s))
        .child(theme::button(t, "setup-provider-settings", "Provider settings", |s| perform(s, Action::Leave(Screen::Providers))))
        .child(theme::hint(t, "Configure credentials only in Provider settings. Setup stores provider and model choices, never credentials."))
}
