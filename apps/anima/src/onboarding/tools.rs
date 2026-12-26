// SPDX-License-Identifier: MIT
//! Setup preferences and an explicit, read-only check of this profile and build.

use super::*;
use crate::providers::{find_selection, identity};
use anima_runtime::RuntimeHandle;
use anima_runtime::integrations::PeerState;
use anima_runtime::provider_tools::Availability;
use anima_types::ProviderInfo;

#[derive(Default)]
pub(in crate::onboarding) enum Preview {
    #[default]
    Idle,
    Checking,
    Checked(String),
}

impl Preview {
    pub(in crate::onboarding) fn invalidate(&mut self, _leaving: bool) {
        *self = Self::Idle;
    }
}

// Adapter support is not a model guarantee. Only match an explicit model on its
// own registered platform, never a similarly named model on another service.
async fn catalog_support(
    runtime: &RuntimeHandle,
    provider: &str,
    model: &str,
    step: Step,
) -> Option<bool> {
    if model.is_empty() {
        return None;
    }
    let registry = anima_llm::ProviderRegistry::new();
    let platform = match registry.get(provider)?.id {
        "cloudflare-workers-ai" => "cloudflare",
        "google-generative-ai" => "google",
        "mistral-ai" => "mistral",
        "openrouter-ai" => "openrouter",
        id => id,
    };
    let catalog = runtime.provider_catalog().await.ok()?;
    let entry = catalog
        .models
        .iter()
        .find(|entry| entry.platform == platform && entry.model_id == model)?;
    if step == Step::Tools {
        entry.supports_tools
    } else {
        entry.supports_vision
    }
}

async fn account(
    runtime: &RuntimeHandle,
    rows: Option<&[ProviderInfo]>,
    selection: &(String, String),
    step: Step,
) -> &'static str {
    let (provider, model) = selection;
    if provider.is_empty() {
        return "No explicit account chosen. Defaults were not checked.";
    }
    let Some(rows) = rows else {
        return "Could not read saved accounts. Try again.";
    };
    let Some(row) = find_selection(rows, provider) else {
        return "No matching saved account. Check Provider settings.";
    };
    if !row.enabled {
        return "The selected account is disabled.";
    }
    let Ok(adapter) = runtime.provider_capabilities(&identity(row)).await else {
        return "Could not check the saved account’s adapter.";
    };
    if adapter.availability != Availability::Supported || !adapter.chat {
        return "Saved account, but no chat adapter in this build.";
    }
    if step == Step::Tools && !adapter.tools {
        return "Enabled account. The chat adapter does not support tool calls.";
    }
    let listed = catalog_support(runtime, &row.id, model, step).await;
    if step == Step::Tools {
        match listed {
            Some(true) => {
                "Enabled account. Both the adapter and the bundled model catalog list tool calls."
            }
            Some(false) => {
                "Enabled account. The adapter supports tool calls, but the catalog marks the model as unsupported."
            }
            None => "Enabled account. The adapter supports tool calls. Model support is unknown.",
        }
    } else {
        match listed {
            Some(true) => {
                "Enabled chat account. The bundled catalog lists image input for this model."
            }
            Some(false) => {
                "Enabled chat account. The catalog marks this model as unable to accept images."
            }
            None => "Enabled chat account. Image support is unknown.",
        }
    }
}

async fn servers(runtime: &RuntimeHandle) -> String {
    let Ok(peers) = runtime.mcp_peers().await else {
        return "Could not read MCP server status. Try again.".into();
    };
    let enabled = peers.iter().filter(|peer| peer.enabled).count();
    let running = peers
        .iter()
        .filter(|peer| peer.state == PeerState::Running)
        .count();
    format!(
        "MCP servers: {} saved, {enabled} enabled for manual start, {running} running at last check. These are not tool permissions.",
        peers.len()
    )
}

fn inspect(s: &mut State, step: Step) {
    if !active(s, step) || matches!(s.setup.tools, Preview::Checking) {
        return;
    }
    let generation = s.setup.preview_generation;
    let selection = |index: usize| {
        (
            s.setup.fields[index].text.trim().to_owned(),
            s.setup.fields[index + 1].text.trim().to_owned(),
        )
    };
    let chat = selection(5);
    let image = (step == Step::Vision).then(|| selection(10));
    s.setup.tools = Preview::Checking;
    s.task(
        move |runtime| async move {
            let rows = if chat.0.is_empty() && image.as_ref().is_none_or(|pair| pair.0.is_empty()) {
                None
            } else {
                runtime.providers().await.ok()
            };
            let chat_status = account(&runtime, rows.as_deref(), &chat, step).await;
            if let Some(image) = image {
                let preference = if image == chat {
                    chat_status
                } else {
                    account(&runtime, rows.as_deref(), &image, step).await
                };
                format!("Conversation: {chat_status}\nImage preference only: {preference}")
            } else {
                format!("Conversation: {chat_status}\n{}", servers(&runtime).await)
            }
        },
        move |s, report| {
            if active(s, step) && generation == s.setup.preview_generation {
                s.setup.tools = Preview::Checked(report);
            }
        },
    );
}

fn check(s: &State, step: Step) -> El {
    let t = &s.theme;
    let help = if step == Step::Tools {
        "Read saved accounts and server status on this device. No connections, tool discovery or permissions."
    } else {
        "Check the conversation and image choices against saved accounts and the bundled catalog. No connection or image upload."
    };
    let control = theme::button(
        t,
        "setup-capability-check",
        "Check saved settings",
        move |s| {
            inspect(s, step);
        },
    )
    .disabled(matches!(s.setup.tools, Preview::Checking));
    let group = guided(s, "setup-capability-check", control, help);
    match &s.setup.tools {
        Preview::Idle => group,
        Preview::Checking => group.child(theme::hint(t, "Checking saved settings…").role("status")),
        Preview::Checked(report) => group.child(
            theme::hint(t, report)
                .key("setup-capability-result")
                .role("status"),
        ),
    }
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let interests = [
        (
            "setup-tools-search",
            "Web search",
            "mcpWebSearchEnabled",
            "Look up information from the web. A search service may receive your query.",
        ),
        (
            "setup-tools-files",
            "Filesystem tools",
            "mcpFilesystemEnabled",
            "Work with files through a separately configured tool. This does not let an MCP server read files or run scripts.",
        ),
        (
            "setup-tools-motion",
            "Motion generation",
            "toolMotionGeneratorEnabled",
            "Create movement for a character. Setup does not provide a motion generator or download models.",
        ),
    ];
    let selected = interests
        .iter()
        .filter(|entry| s.setup.draft[entry.2] == true)
        .count();
    let mut body = page(s, "Helpful tools, on your terms")
        .child(theme::hint(t, "Remember your interests only. Tools need separate configuration and permission. Setup does not launch a process, grant filesystem access, or start a tool."))
        .child(theme::hint(t, &format!("Tool interests: {selected} of {} selected. No permissions granted.", interests.len())).key("setup-tool-count").role("status"));
    for (key, label, field, help) in interests {
        body = body.child(guided(s, key, toggle(s, key, label, field), help));
    }
    body.child(check(s, Step::Tools))
}

pub(super) fn vision(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Share a picture")
        .child(theme::hint(t, "Chat uses image analysis only when you attach an image. The conversation provider can receive it. This is separate from watching your screen."))
        .child(theme::hint(t, "These are saved preferences. Chat currently uses the conversation model to describe attachments. Changing the image preference does not reroute them."))
        .child(theme::hint(t, "Switching providers with a shortcut clears the image model. If you type a provider:account below, review the model too."));
    let current = s.setup.fields[10].text.trim();
    let family = current.split_once(':').map_or(current, |(id, _)| id);
    for (key, label, id, help) in [
        (
            "setup-vision-local",
            "Local server · Ollama",
            "ollama",
            "Ollama can run locally. Check the conversation server’s address and model before sharing. A local preference does not guarantee offline chat.",
        ),
        (
            "setup-vision-cloud",
            "Cloud · Google",
            "google-generative-ai",
            "A cloud conversation provider can receive your pictures. Only attach images you’re comfortable sending to that service.",
        ),
    ] {
        let selected = family == id;
        let control = radio(s, key, label, selected, move |setup| {
            if !selected {
                setup.set_text(10, id);
                setup.set_text(11, "");
            }
        });
        body = body.child(guided(s, key, control, help));
    }
    body.child(field(s, 10, "setup-vision-provider", "Image provider ID"))
        .child(field(s, 11, "setup-vision-model", "Image model ID"))
        .child(choice(s, "setup-vision-direct", "Reply in character", "visionStrategy", "direct"))
        .child(guided(s, "setup-vision-forward", choice(s, "setup-vision-forward", "Send a description", "visionStrategy", "forward"), "Describe for the conversation model instead of replying in character. This saves a preference only."))
        .child(check(s, Step::Vision))
        .child(theme::hint(t, "To test image understanding after setup, first verify the conversation provider. If you trust it, attach a non-sensitive sample in chat and compare the description with the picture."))
}
