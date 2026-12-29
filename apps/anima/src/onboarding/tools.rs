// SPDX-License-Identifier: MIT
//! Setup preferences and an explicit, read-only check of this profile and build.

use super::*;
use crate::providers::{find_selection, identity};
use anima_runtime::RuntimeHandle;
use anima_runtime::integrations::PeerState;
use anima_runtime::provider_tools::Availability;
use anima_runtime::providers::ProviderListing;
use std::fmt::Write as _;

#[derive(Default)]
pub(in crate::onboarding) enum Preview {
    #[default]
    Idle,
    Checking,
    Checked(String),
    Failed(String),
}

impl Preview {
    #[cfg(feature = "ui-test")]
    pub(in crate::onboarding) fn capture_ready(&self) -> bool {
        matches!(self, Self::Checked(_))
    }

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
) -> Result<Option<bool>, &'static str> {
    if model.is_empty() {
        return Ok(None);
    }
    let registry = anima_llm::ProviderRegistry::new();
    let Some(adapter) = registry.get(provider) else {
        return Ok(None);
    };
    let platform = match adapter.id {
        "cloudflare-workers-ai" => "cloudflare",
        "mistral-ai" => "mistral",
        "openrouter-ai" => "openrouter",
        id => id,
    };
    let catalog = runtime
        .provider_catalog()
        .await
        .map_err(|_| "Could not read the bundled model catalog. Try again.")?;
    Ok(catalog
        .models
        .iter()
        .find(|entry| entry.platform == platform && entry.model_id == model)
        .and_then(|entry| {
            if step == Step::Tools {
                entry.supports_tools
            } else {
                entry.supports_vision
            }
        }))
}

async fn account(
    runtime: &RuntimeHandle,
    rows: Option<&ProviderListing>,
    selection: &(String, String),
    step: Step,
) -> Result<&'static str, &'static str> {
    let (provider, model) = selection;
    if provider.is_empty() {
        return Ok("No explicit account chosen. Defaults were not checked.");
    }
    let rows = rows.ok_or("Could not read saved accounts. Try again.")?;
    if is_reserved_on_device(provider) {
        return Ok("This on-device engine is unavailable in this build.");
    }
    if is_retired_provider_id(provider) || rows.blocked_families.contains(provider) {
        return Ok("This provider is unavailable. Choose another before launching.");
    }
    let Some(row) = find_selection(&rows.accounts, &rows.blocked_families, provider) else {
        return Ok("No matching saved account. Check Provider settings.");
    };
    if !row.enabled {
        return Ok("The selected account is disabled.");
    }
    let adapter = runtime
        .provider_capabilities(&identity(row))
        .await
        .map_err(|_| "Could not check the saved account’s adapter.")?;
    if adapter.availability != Availability::Supported || !adapter.chat {
        return Ok("Saved account, but no chat adapter in this build.");
    }
    if step == Step::Tools && !adapter.tools {
        return Ok("Enabled account. The chat adapter does not support tool calls.");
    }
    let listed = catalog_support(runtime, &row.id, model, step).await?;
    Ok(if step == Step::Tools {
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
    })
}

async fn append_servers(runtime: &RuntimeHandle, report: &mut String) -> Result<(), &'static str> {
    let peers = runtime
        .mcp_peers()
        .await
        .map_err(|_| "Could not read MCP server status. Try again.")?;
    let (mut enabled, mut running, mut known, mut tools) = (0usize, 0usize, 0usize, 0usize);
    for peer in &peers {
        enabled += usize::from(peer.enabled);
        if peer.state == PeerState::Running {
            running += 1;
            if let Some(count) = peer.discovered_tools {
                known += 1;
                tools += count;
            }
        }
    }
    write!(
        report,
        "MCP servers: {} saved, {enabled} enabled for manual start, {running} running at last check.\nMCP tools at last check: ",
        peers.len()
    )
    .unwrap();
    if running == 0 {
        report.push_str("unknown. No servers were running.");
    } else if known == 0 {
        report.push_str("unknown. No discovery results from running servers.");
    } else if known < running {
        write!(
            report,
            "total unknown. {tools} discovered on {known} of {running} running servers."
        )
        .unwrap();
    } else {
        write!(report, "{tools} discovered.").unwrap();
    }
    report.push_str(" These are not tool permissions.");
    Ok(())
}

pub(in crate::onboarding) fn inspect(s: &mut State, step: Step) {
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
                runtime.provider_listing().await.ok()
            };
            let chat_status = account(&runtime, rows.as_ref(), &chat, step).await;
            let mut failed = chat_status.is_err();
            let mut report = format!(
                "Conversation: {}\n",
                chat_status.unwrap_or_else(|error| error)
            );
            if let Some(image) = image {
                let preference = if image == chat {
                    chat_status
                } else {
                    account(&runtime, rows.as_ref(), &image, step).await
                };
                failed |= preference.is_err();
                report.push_str("Image preference only: ");
                report.push_str(preference.unwrap_or_else(|error| error));
            } else if let Err(error) = append_servers(&runtime, &mut report).await {
                failed = true;
                report.push_str(error);
            }
            if failed {
                Preview::Failed(report)
            } else {
                Preview::Checked(report)
            }
        },
        move |s, preview| {
            if active(s, step) && generation == s.setup.preview_generation {
                s.setup.tools = preview;
            }
        },
    );
}

fn check(s: &State, step: Step) -> El {
    let t = &s.theme;
    let help = if step == Step::Tools {
        "Read saved accounts and server status on this device. Only previous Browse tools results count. No connections, new discovery or permissions."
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
        Preview::Checked(report) | Preview::Failed(report) => group.child(
            theme::hint(t, report)
                .key("setup-capability-result")
                .role("status"),
        ),
    }
}

const INTERESTS: [(&str, &str, &str, &str); 3] = [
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

pub(super) fn interest_summary(s: &State) -> String {
    let mut labels = [""; INTERESTS.len()];
    let mut selected = 0;
    for (_, label, field, _) in INTERESTS {
        if s.setup.draft[field] == true {
            labels[selected] = label;
            selected += 1;
        }
    }
    let mut summary = format!(
        "Tool interests: {selected} of {} selected. No permissions granted.",
        INTERESTS.len()
    );
    if let Some((first, rest)) = labels[..selected].split_first() {
        summary.push_str(" Selected: ");
        summary.push_str(first);
        for label in rest {
            summary.push_str(", ");
            summary.push_str(label);
        }
        summary.push('.');
    }
    summary
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let mut body = page(s, "Helpful tools, on your terms")
        .child(theme::hint(t, "Remember your interests only. Tools need separate configuration and permission. Setup does not launch a process, grant filesystem access, or start a tool."))
        .child(theme::hint(t, &interest_summary(s)).key("setup-tool-count").role("status"));
    for (key, label, field, help) in INTERESTS {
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
    if is_retired_provider_id(current) {
        body = body.child(
            theme::hint(
                t,
                "This image provider is unavailable. Choose another before launching.",
            )
            .role("alert"),
        );
    } else if is_reserved_on_device(current) {
        body = body.child(theme::hint(
            t,
            "This on-device engine is unavailable in this build.",
        ));
    }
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
            "Cloud · Groq",
            "groq",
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
