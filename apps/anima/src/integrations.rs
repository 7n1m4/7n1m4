// SPDX-License-Identifier: MIT

//! Local integration preferences, explicit external-peer consent and single-use approvals.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anima_core::providers::MCP_SECRET_MASK;
use anima_core::settings::DiscordSettingsView;
use anima_runtime::integrations::{
    AcpCloseOutcome, AcpEdit, AcpSessionView, DiscordEdit, DiscordStatus, IntegrationError,
    IntegrationKind, McpCallView, McpEdit, McpToolView, McpTransport, PeerState, PeerView,
    PermissionDecision, PermissionView, RegistryEntry, SecretUpdate, SessionConfigValue,
    StartConsent,
};
use rune::{Cx, El, ScrollSpec, TextEdit, TextStyle, col, el, row, text, text_input};
use zeroize::Zeroize;

use crate::theme::Selected;
use crate::{State, theme};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Mcp,
    Acp,
    Discord,
}

struct PermissionCard {
    permission: PermissionView,
    busy: Option<u64>,
    error: Option<&'static str>,
}

struct Answer {
    id: String,
    operation: u64,
    decision: PermissionDecision,
}

#[derive(Default)]
struct PermissionQueue {
    rows: Vec<PermissionCard>,
    operation: u64,
    notice: Option<&'static str>,
}

impl PermissionQueue {
    fn replace(&mut self, permissions: Vec<PermissionView>) {
        let mut previous = std::mem::take(&mut self.rows);
        for permission in permissions {
            if permission.id.is_empty()
                || self
                    .rows
                    .iter()
                    .any(|row| row.permission.id == permission.id)
            {
                continue;
            }
            if let Some(index) = previous
                .iter()
                .position(|row| row.permission.id == permission.id)
            {
                let mut card = previous.swap_remove(index);
                card.permission = permission;
                self.rows.push(card);
            } else {
                self.rows.push(PermissionCard {
                    permission,
                    busy: None,
                    error: None,
                });
            }
        }
        // Keep in-flight cards and local delivery-error feedback across snapshots.
        // A later explicit answer still submits the same ID to the authoritative runtime.
        self.rows.extend(
            previous
                .into_iter()
                .filter(|card| card.busy.is_some() || card.error.is_some()),
        );
    }

    fn begin(&mut self, id: &str, decision: PermissionDecision) -> Option<Answer> {
        let card = self.rows.iter_mut().find(|card| card.permission.id == id)?;
        if card.busy.is_some()
            || (matches!(decision, PermissionDecision::AllowOnce)
                && !card.permission.can_allow_once)
        {
            return None;
        }
        self.operation = self.operation.wrapping_add(1);
        card.busy = Some(self.operation);
        card.error = None;
        self.notice = None;
        Some(Answer {
            id: id.to_owned(),
            operation: self.operation,
            decision,
        })
    }

    fn finish(&mut self, answer: Answer, result: Result<(), IntegrationError>) {
        let Some(index) = self.rows.iter().position(|card| {
            card.permission.id == answer.id && card.busy == Some(answer.operation)
        }) else {
            return;
        };
        match result {
            Ok(()) => {
                self.rows.remove(index);
                self.notice = Some(match answer.decision {
                    PermissionDecision::AllowOnce => "Request allowed once.",
                    PermissionDecision::Reject => "Request rejected.",
                });
            }
            Err(IntegrationError::Expired) => {
                self.rows.remove(index);
                self.notice = Some("That request was already answered or timed out.");
            }
            Err(_) => {
                self.rows[index].busy = None;
                self.rows[index].error = Some(
                    "Your answer couldn’t be delivered. The request is still here; try again.",
                );
            }
        }
    }
}

struct PeerForm {
    kind: IntegrationKind,
    existing: bool,
    name: TextEdit,
    enabled: bool,
    transport: McpTransport,
    command: TextEdit,
    cwd: TextEdit,
    url: TextEdit,
    token: TextEdit,
    args: TextEdit,
    env: TextEdit,
    headers: TextEdit,
    clear_token: bool,
    clear_cwd: bool,
    clear_args: bool,
    clear_env: bool,
    clear_headers: bool,
}

impl PeerForm {
    fn new(kind: IntegrationKind) -> Self {
        Self {
            kind,
            existing: false,
            name: TextEdit::default(),
            enabled: false,
            transport: McpTransport::Stdio,
            command: private_edit(),
            cwd: private_edit(),
            url: private_edit(),
            token: private_edit(),
            args: private_edit(),
            env: private_edit(),
            headers: private_edit(),
            clear_token: false,
            clear_cwd: false,
            clear_args: false,
            clear_env: false,
            clear_headers: false,
        }
    }

    fn saved(kind: IntegrationKind, peer: &PeerView) -> Self {
        let mut form = Self::new(kind);
        form.existing = true;
        form.name.replace_text(peer.name.clone());
        form.enabled = peer.enabled;
        if let Some(transport) = peer.transport {
            form.transport = transport;
        }
        form
    }

    fn prepare(&mut self, peers: &[PeerView]) -> Result<Change, &'static str> {
        let name = if self.existing {
            self.name.text.clone()
        } else {
            self.name.text.trim().to_owned()
        };
        if name.trim().is_empty() {
            return Err("Give this integration a name first.");
        }
        if !self.existing {
            if peers.iter().any(|peer| peer.name == name) {
                return Err(
                    "That name already exists. Edit the saved integration or choose another name.",
                );
            }
            match (self.kind, self.transport) {
                (IntegrationKind::Mcp, McpTransport::Http) if self.url.text.trim().is_empty() => {
                    return Err("Enter a service endpoint first.");
                }
                (IntegrationKind::Mcp, McpTransport::Stdio) | (IntegrationKind::Acp, _)
                    if self.command.text.trim().is_empty() =>
                {
                    return Err("Enter the external program to run first.");
                }
                _ => {}
            }
        }
        let args = if self.clear_args {
            Some(Vec::new())
        } else {
            argument_lines(&self.args.text)
        };
        let env = if self.clear_env {
            Some(BTreeMap::new())
        } else {
            assignments(&self.env.text)?
        };
        let headers = if self.clear_headers {
            Some(BTreeMap::new())
        } else {
            assignments(&self.headers.text)?
        };
        let command = take_secret(&mut self.command, false);
        let cwd = take_secret(&mut self.cwd, self.clear_cwd);
        let url = take_secret(&mut self.url, false);
        let token = take_secret(&mut self.token, self.clear_token);
        self.args = private_edit();
        self.env = private_edit();
        self.headers = private_edit();
        Ok(match self.kind {
            IntegrationKind::Mcp => Change::Mcp(McpEdit {
                name,
                create_only: !self.existing,
                enabled: self.enabled,
                transport: self.transport,
                command,
                cwd,
                url,
                token,
                args,
                env,
                headers,
            }),
            IntegrationKind::Acp => Change::Acp(AcpEdit {
                name,
                create_only: !self.existing,
                enabled: self.enabled,
                command,
                cwd,
                args,
                env,
            }),
            IntegrationKind::Discord => unreachable!("Discord has its own typed form"),
        })
    }
}

enum Change {
    Mcp(McpEdit),
    Acp(AcpEdit),
    Remove(IntegrationKind, String),
    StopMcp(String),
    StopAcp(String),
}

enum Confirmation {
    Start(IntegrationKind, String),
    Test(String, StartConsent),
    Remove(IntegrationKind, String),
    Call {
        peer: String,
        tool: String,
        arguments: serde_json::Value,
    },
}

struct ConnectionTest {
    peer: String,
    operation: u64,
    // Dropping the sender wakes select!, which drops the actual mcp_test future.
    // A discarded UI receipt alone would leave external work running.
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    result: Option<Result<usize, &'static str>>,
}

struct SessionClose {
    id: String,
    peer: String,
    operation: u64,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    result: Option<Result<AcpCloseOutcome, &'static str>>,
}

struct SessionSettingChange {
    id: String,
    operation: u64,
    generation: u64,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    result: Option<Result<(), &'static str>>,
}

struct RegistryListing {
    operation: u64,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    result: Option<Result<Vec<RegistryEntry>, &'static str>>,
}

fn registry_route(s: &State) -> bool {
    s.screen == crate::Screen::Integrations
        && s.integrations.page == Page::Mcp
        && s.integrations.editor.is_none()
        && s.integrations.tools.is_none()
}

pub(crate) fn leave(s: &mut State) {
    s.integrations.registry_epoch = s.integrations.registry_epoch.wrapping_add(1);
    s.integrations.registry = None;
    s.integrations.discard_close();
}

fn acp_route(s: &State) -> bool {
    s.screen == crate::Screen::Integrations
        && s.integrations.page == Page::Acp
        && s.integrations.editor.is_none()
        && s.integrations.tools.is_none()
}

fn close_session(s: &mut State, id: String, visit: u64, expected: Option<u64>) {
    if !s.ready()
        || !acp_route(s)
        || s.integrations.close_visit != visit
        || s.integrations.busy.is_some()
        || s.integrations.confirmation.is_some()
        || s.integrations.close.as_ref().map(|close| close.operation) != expected
    {
        return;
    }
    let Some(session) = s
        .integrations
        .sessions
        .iter_mut()
        .find(|session| session.id == id && !session.busy)
    else {
        return;
    };
    let peer = session.peer.clone();
    session.busy = true;
    s.integrations.close_serial = s.integrations.close_serial.wrapping_add(1);
    let operation = s.integrations.close_serial;
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    s.integrations.close = Some(SessionClose {
        id: id.clone(),
        peer,
        operation,
        cancel: Some(cancel),
        result: None,
    });
    s.task(
        move |runtime| async move {
            tokio::select! {
                biased;
                _ = cancelled => None,
                result = runtime.acp_close_session(&id) => Some(result),
            }
        },
        move |s, result| {
            if !acp_route(s)
                || s.integrations.close_visit != visit
                || s.integrations.close.as_ref().map(|close| close.operation) != Some(operation)
            {
                return;
            }
            let Some(result) = result else {
                return;
            };
            let close = s.integrations.close.as_mut().unwrap();
            if matches!(&result, Ok(AcpCloseOutcome::Closed)) {
                // Closed certifies exact-handle retirement and child teardown.
                // Publish that removal with the receipt, before async refresh.
                s.integrations
                    .sessions
                    .retain(|session| session.id != close.id);
            }
            close.cancel = None;
            close.result = Some(result.map_err(|error| error_message(&error)));
            refresh(s);
        },
    );
}

fn set_session_mode(s: &mut State, id: String, visit: u64, generation: u64, expected: Option<u64>) {
    if !s.ready()
        || !acp_route(s)
        || s.integrations.close_visit != visit
        || s.integrations.mode_generation != generation
        || s.integrations.session.text.trim() != id
        || s.integrations
            .mode_change
            .as_ref()
            .map(|change| change.operation)
            != expected
        || s.integrations.start_blocked(IntegrationKind::Acp)
        || s.integrations.confirmation.is_some()
        || s.integrations
            .mode_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
        || s.integrations
            .close
            .as_ref()
            .is_some_and(|close| close.id == id && close.result.is_none())
    {
        return;
    }
    let Some(session) = s
        .integrations
        .sessions
        .iter()
        .find(|session| session.id == id && !session.busy)
    else {
        return;
    };
    let id = session.id.clone();
    s.integrations.mode_serial = s.integrations.mode_serial.wrapping_add(1);
    let operation = s.integrations.mode_serial;
    if s.integrations.mode_id.text.trim().is_empty() {
        s.integrations.mode_change = Some(SessionSettingChange {
            id,
            operation,
            generation,
            cancel: None,
            result: Some(Err("Enter a mode id first.")),
        });
        return;
    }
    let mode = s.integrations.mode_id.text.clone();
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    s.integrations.mode_change = Some(SessionSettingChange {
        id: id.clone(),
        operation,
        generation,
        cancel: Some(cancel),
        result: None,
    });
    s.integrations
        .sessions
        .iter_mut()
        .find(|session| session.id == id)
        .unwrap()
        .busy = true;
    s.integrations.load_generation = s.integrations.load_generation.wrapping_add(1);
    s.integrations.loading = false;
    s.integrations.poll_due = Instant::now();
    let target = id.clone();
    s.task(
        move |runtime| async move {
            let result = tokio::select! {
                biased;
                _ = cancelled => None,
                result = runtime.acp_set_mode(&id, mode) => Some(result),
            };
            // This read follows dropping the admitted future, including when
            // cancellation won before its first poll. No later admission can
            // race a draining snapshot from this operation.
            (result, runtime.acp_sessions().await)
        },
        move |s, (result, sessions)| {
            if !s
                .integrations
                .mode_change
                .as_ref()
                .is_some_and(|change| change.operation == operation)
            {
                return;
            }
            let current = acp_route(s)
                && s.integrations.close_visit == visit
                && s.integrations.mode_generation == generation
                && s.integrations.session.text.trim() == target;
            if !current || result.is_none() {
                s.integrations.mode_change = None;
                if let Ok(sessions) = sessions {
                    if let Some(actual) = sessions.iter().find(|session| session.id == target) {
                        if let Some(cached) = s
                            .integrations
                            .sessions
                            .iter_mut()
                            .find(|session| session.id == target)
                        {
                            cached.busy = actual.busy;
                        }
                    } else {
                        s.integrations
                            .sessions
                            .retain(|session| session.id != target);
                    }
                }
                s.integrations.load_generation = s.integrations.load_generation.wrapping_add(1);
                s.integrations.loading = false;
                s.integrations.poll_due = Instant::now();
                refresh(s);
                return;
            }
            let change = s.integrations.mode_change.as_mut().unwrap();
            change.cancel = None;
            change.result = Some(result.unwrap().map_err(|error| match error {
                IntegrationError::Unavailable => {
                    "This agent does not support session mode changes."
                }
                _ => error_message(&error),
            }));
            if let Ok(sessions) = sessions {
                s.integrations.replace_sessions(sessions);
            }
            refresh(s);
        },
    );
}

fn set_session_config(
    s: &mut State,
    id: String,
    visit: u64,
    generation: u64,
    expected: Option<u64>,
) {
    if !s.ready()
        || !acp_route(s)
        || s.integrations.close_visit != visit
        || s.integrations.config_generation != generation
        || s.integrations.session.text.trim() != id
        || s.integrations
            .config_change
            .as_ref()
            .map(|change| change.operation)
            != expected
        || s.integrations.start_blocked(IntegrationKind::Acp)
        || s.integrations.confirmation.is_some()
        || s.integrations
            .config_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
        || s.integrations
            .mode_change
            .as_ref()
            .is_some_and(|change| change.id == id && change.result.is_none())
        || s.integrations
            .close
            .as_ref()
            .is_some_and(|close| close.id == id && close.result.is_none())
    {
        return;
    }
    let Some(session) = s
        .integrations
        .sessions
        .iter()
        .find(|session| session.id == id && !session.busy)
    else {
        return;
    };
    let id = session.id.clone();
    s.integrations.config_serial = s.integrations.config_serial.wrapping_add(1);
    let operation = s.integrations.config_serial;
    // Parse only at deliberate admission. The edit generation identifies the
    // exact raw id/value/type draft, including edits away and back to its value.
    let config_id = s.integrations.config_id.text.trim();
    let input = if config_id.is_empty() {
        Err("Enter a config id first.")
    } else {
        let raw = s.integrations.config_value.text.trim();
        if s.integrations.config_boolean {
            if raw.eq_ignore_ascii_case("true") {
                Ok(SessionConfigValue::Boolean(true))
            } else if raw.eq_ignore_ascii_case("false") {
                Ok(SessionConfigValue::Boolean(false))
            } else {
                Err("Enter true or false for a boolean config value.")
            }
        } else if raw.is_empty() {
            Err("Enter a config value first.")
        } else {
            Ok(SessionConfigValue::ValueId(raw.to_owned()))
        }
    };
    let value = match input {
        Ok(value) => value,
        Err(error) => {
            s.integrations.config_change = Some(SessionSettingChange {
                id,
                operation,
                generation,
                cancel: None,
                result: Some(Err(error)),
            });
            return;
        }
    };
    let config_id = config_id.to_owned();
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    s.integrations.config_change = Some(SessionSettingChange {
        id: id.clone(),
        operation,
        generation,
        cancel: Some(cancel),
        result: None,
    });
    s.integrations
        .sessions
        .iter_mut()
        .find(|session| session.id == id)
        .unwrap()
        .busy = true;
    s.integrations.load_generation = s.integrations.load_generation.wrapping_add(1);
    s.integrations.loading = false;
    s.integrations.poll_due = Instant::now();
    let target = id.clone();
    s.task(
        move |runtime| async move {
            let result = tokio::select! {
                biased;
                _ = cancelled => None,
                result = runtime.acp_set_config_option(&id, config_id, value) => Some(result),
            };
            // Observe ownership after the admitted future has been dropped.
            (result, runtime.acp_sessions().await)
        },
        move |s, (result, sessions)| {
            if !s
                .integrations
                .config_change
                .as_ref()
                .is_some_and(|change| change.operation == operation)
            {
                return;
            }
            let current = acp_route(s)
                && s.integrations.close_visit == visit
                && s.integrations.config_generation == generation
                && s.integrations.session.text.trim() == target;
            if !current || result.is_none() {
                s.integrations.config_change = None;
                if let Ok(sessions) = sessions {
                    if let Some(actual) = sessions.iter().find(|session| session.id == target) {
                        if let Some(cached) = s
                            .integrations
                            .sessions
                            .iter_mut()
                            .find(|session| session.id == target)
                        {
                            cached.busy = actual.busy;
                        }
                    } else {
                        s.integrations
                            .sessions
                            .retain(|session| session.id != target);
                    }
                }
                s.integrations.load_generation = s.integrations.load_generation.wrapping_add(1);
                s.integrations.loading = false;
                s.integrations.poll_due = Instant::now();
                refresh(s);
                return;
            }
            let change = s.integrations.config_change.as_mut().unwrap();
            change.cancel = None;
            change.result = Some(result.unwrap().map_err(|error| match error {
                IntegrationError::Unavailable => {
                    "This agent does not support session config changes."
                }
                _ => error_message(&error),
            }));
            if let Ok(sessions) = sessions {
                s.integrations.replace_sessions(sessions);
            }
            refresh(s);
        },
    );
}

fn search_registry(s: &mut State, epoch: u64, receipt: Option<u64>) {
    if !s.ready()
        || !registry_route(s)
        || s.integrations.busy.is_some()
        || s.integrations.registry_epoch != epoch
        || s.integrations
            .registry
            .as_ref()
            .map(|listing| listing.operation)
            != receipt
        || s.integrations
            .registry
            .as_ref()
            .is_some_and(|listing| listing.result.is_none())
    {
        return;
    }
    s.integrations.registry_epoch = s.integrations.registry_epoch.wrapping_add(1);
    let operation = s.integrations.registry_epoch;
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    s.integrations.registry = Some(RegistryListing {
        operation,
        cancel: Some(cancel),
        result: None,
    });
    s.task(
        move |runtime| async move {
            tokio::select! {
                biased;
                _ = cancelled => None,
                result = runtime.mcp_registry() => Some(result),
            }
        },
        move |s, result| {
            if !registry_route(s) {
                return;
            }
            let Some(listing) = s
                .integrations
                .registry
                .as_mut()
                .filter(|listing| listing.operation == operation)
            else {
                return;
            };
            if let Some(result) = result {
                listing.cancel = None;
                listing.result = Some(result.map_err(|error| match error {
                    IntegrationError::Busy => {
                        "A registry request is still finishing. Wait, then retry."
                    }
                    _ => "The registry could not be read. Retry when you are ready.",
                }));
            }
        },
    );
}

struct ToolBrowser {
    peer: String,
    generation: u64,
    loading: bool,
    tools: Vec<McpToolView>,
    selected: Option<String>,
    arguments: TextEdit,
    result: Option<McpCallView>,
    error: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiscordSave {
    Idle,
    Saving,
    Failed(&'static str),
    // A committed write is never retried, even if its subsequent read fails.
    Committed,
    Saved,
}

struct DiscordForm {
    base: DiscordSettingsView,
    value: DiscordSettingsView,
    owner: TextEdit,
    owner_id: TextEdit,
    token: TextEdit,
    clear_token: bool,
    retry_token: bool,
}

impl DiscordForm {
    fn new(value: DiscordSettingsView) -> Self {
        Self {
            owner: TextEdit::new(&value.owner_username),
            owner_id: TextEdit::new(&value.owner_user_id),
            base: value.clone(),
            value,
            token: private_edit(),
            clear_token: false,
            retry_token: false,
        }
    }

    fn dirty(&self) -> bool {
        self.value != self.base
            || self.owner.text != self.base.owner_username
            || self.owner_id.text != self.base.owner_user_id
            || !self.token.text.is_empty()
            || self.clear_token
            || self.retry_token
    }

    fn needs_token_choice(&self) -> bool {
        self.retry_token
            && !self.clear_token
            && matches!(self.token.text.trim(), "" | MCP_SECRET_MASK)
    }

    fn can_save(&self) -> bool {
        !self.needs_token_choice() && DiscordEdit::choices_valid(&self.value)
    }

    // Merge at delivery, not when the read starts: an edit may have arrived
    // meanwhile. A token-only draft must not roll back a new owner or mode.
    fn rebase(&mut self, next: DiscordSettingsView) {
        if self.owner.text == self.base.owner_username && self.owner.text != next.owner_username {
            self.owner.replace_text(next.owner_username.clone());
        }
        if self.owner_id.text == self.base.owner_user_id && self.owner_id.text != next.owner_user_id
        {
            self.owner_id.replace_text(next.owner_user_id.clone());
        }
        let old = std::mem::replace(&mut self.value, next.clone());
        if old.enabled != self.base.enabled {
            self.value.enabled = old.enabled;
        }
        if old.vision_enabled != self.base.vision_enabled {
            self.value.vision_enabled = old.vision_enabled;
        }
        if old.dms_enabled != self.base.dms_enabled {
            self.value.dms_enabled = old.dms_enabled;
        }
        if old.execution_mode != self.base.execution_mode {
            self.value.execution_mode = old.execution_mode;
        }
        if old.chat_mode != self.base.chat_mode {
            self.value.chat_mode = old.chat_mode;
        }
        if old.voice_mode != self.base.voice_mode {
            self.value.voice_mode = old.voice_mode;
        }
        if old.voice_call != self.base.voice_call {
            self.value.voice_call = old.voice_call;
        }
        if self.clear_token {
            // A previous choice to forget a token does not authorize clearing
            // a replacement that arrived in a later snapshot.
            self.clear_token = false;
            self.retry_token = next.has_token;
        }
        self.base = next;
    }
}

/// View-owned drafts and secret-free snapshots. Saved peers are never started by reading them.
pub struct Integrations {
    page: Page,
    mcp: Vec<PeerView>,
    acp: Vec<PeerView>,
    sessions: Vec<AcpSessionView>,
    close: Option<SessionClose>,
    close_visit: u64,
    close_serial: u64,
    mode_id: TextEdit,
    mode_change: Option<SessionSettingChange>,
    mode_generation: u64,
    mode_serial: u64,
    config_id: TextEdit,
    config_value: TextEdit,
    config_boolean: bool,
    config_change: Option<SessionSettingChange>,
    config_generation: u64,
    config_serial: u64,
    mcp_loaded: bool,
    acp_loaded: bool,
    loading: bool,
    load_generation: u64,
    operation: u64,
    busy: Option<u64>,
    editor: Option<PeerForm>,
    confirmation: Option<Confirmation>,
    confirmation_serial: u64,
    test: Option<ConnectionTest>,
    registry: Option<RegistryListing>,
    registry_epoch: u64,
    #[cfg(feature = "ui-test")]
    fixture_review_pending: bool,
    tools: Option<ToolBrowser>,
    permissions: PermissionQueue,
    permission_revision: u64,
    permission_polling: bool,
    poll_due: Instant,
    session: TextEdit,
    prompt: TextEdit,
    prompting: Option<(u64, String)>,
    prompt_generation: u64,
    cancelling: bool,
    draining: Option<String>,
    answer: Option<(String, String)>,
    discord: Option<DiscordForm>,
    discord_status: Option<DiscordStatus>,
    discord_revision: u64,
    discord_save: DiscordSave,
    discord_read_failed: bool,
    error: Option<&'static str>,
    status: Option<&'static str>,
}

impl Default for Integrations {
    fn default() -> Self {
        Self {
            page: Page::Mcp,
            mcp: Vec::new(),
            acp: Vec::new(),
            sessions: Vec::new(),
            close: None,
            close_visit: 0,
            close_serial: 0,
            mode_id: TextEdit::default(),
            mode_change: None,
            mode_generation: 0,
            mode_serial: 0,
            config_id: TextEdit::default(),
            config_value: TextEdit::default(),
            config_boolean: false,
            config_change: None,
            config_generation: 0,
            config_serial: 0,
            mcp_loaded: false,
            acp_loaded: false,
            loading: false,
            load_generation: 0,
            operation: 0,
            busy: None,
            editor: None,
            confirmation: None,
            confirmation_serial: 0,
            test: None,
            registry: None,
            registry_epoch: 0,
            #[cfg(feature = "ui-test")]
            fixture_review_pending: false,
            tools: None,
            permissions: PermissionQueue::default(),
            permission_revision: 0,
            permission_polling: false,
            poll_due: Instant::now(),
            session: TextEdit::default(),
            prompt: TextEdit::default(),
            prompting: None,
            prompt_generation: 0,
            cancelling: false,
            draining: None,
            answer: None,
            discord: None,
            discord_status: None,
            discord_revision: 0,
            discord_save: DiscordSave::Idle,
            discord_read_failed: false,
            error: None,
            status: None,
        }
    }
}

impl Integrations {
    #[cfg(feature = "ui-test")]
    pub(crate) fn discord_ready(&self) -> bool {
        self.page == Page::Discord
            && !self.loading
            && !self.discord_read_failed
            && self.discord.is_some()
            && self.discord_status.is_some()
    }

    fn begin(&mut self) -> Option<u64> {
        if self.busy.is_some() {
            return None;
        }
        self.operation = self.operation.wrapping_add(1);
        self.busy = Some(self.operation);
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = false;
        self.error = None;
        self.status = None;
        Some(self.operation)
    }

    fn discard_close(&mut self) {
        self.close_visit = self.close_visit.wrapping_add(1);
        self.close = None;
        self.discard_mode();
        self.discard_config();
    }

    fn discard_mode(&mut self) {
        self.mode_generation = self.mode_generation.wrapping_add(1);
        if let Some(change) = &mut self.mode_change
            && change.result.is_none()
        {
            self.load_generation = self.load_generation.wrapping_add(1);
            self.loading = false;
            // Keep the admission identity until its task confirms cancellation.
            // The worker, not this receipt, owns any already-dispatched RPC.
            change.cancel.take();
        } else {
            self.mode_change = None;
        }
    }

    fn discard_config(&mut self) {
        self.config_generation = self.config_generation.wrapping_add(1);
        if let Some(change) = &mut self.config_change
            && change.result.is_none()
        {
            self.load_generation = self.load_generation.wrapping_add(1);
            self.loading = false;
            change.cancel.take();
        } else {
            self.config_change = None;
        }
    }

    fn replace_sessions(&mut self, mut sessions: Vec<AcpSessionView>) {
        for change in self.mode_change.iter().chain(self.config_change.iter()) {
            if change.result.is_none()
                && let Some(session) = sessions.iter_mut().find(|session| session.id == change.id)
            {
                // A read can precede the task's first poll. Preserve each local
                // admission until that exact task receipts or confirms cancellation.
                session.busy = true;
            }
        }
        self.sessions = sessions;
    }

    fn select_session(&mut self, id: String) {
        self.discard_close();
        self.session.replace_text(id);
        self.answer = None;
        self.error = None;
        self.status = None;
    }

    fn start_blocked(&self, kind: IntegrationKind) -> bool {
        self.busy.is_some()
            || (kind == IntegrationKind::Acp
                && (self.prompting.is_some() || self.cancelling || self.draining.is_some()))
    }

    fn ephemeral(&self) -> bool {
        self.config_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
            || self.prompting.is_some()
            || !self.permissions.rows.is_empty()
            || self
                .mode_change
                .as_ref()
                .is_some_and(|change| change.result.is_none())
            || self.sessions.iter().any(|session| session.busy)
            || (self.page == Page::Acp && self.draining.is_some())
    }
}

#[cfg(feature = "ui-test")]
pub(crate) fn fixture_registry(s: &mut State, results: bool) {
    s.integrations.page = Page::Mcp;
    s.integrations.registry_epoch = s.integrations.registry_epoch.wrapping_add(1);
    s.integrations.registry = if results {
        Some(RegistryListing {
            operation: s.integrations.registry_epoch,
            cancel: None,
            result: Some(Ok(vec![RegistryEntry {
                name: "io.example/community-research-library".into(),
                description: "A public directory listing for a community research library. This deliberately long description remains plain selectable text, wraps within the card, and grants no permission to install, start, or call a server.".into(),
                url: "https://example.invalid/community/research/library/documentation/a-deliberately-long-address-for-narrow-layout-review".into(),
                version: Some("1.2.3".into()),
            }])),
        })
    } else {
        None
    };
}

#[cfg(feature = "ui-test")]
pub(crate) fn registry_fixture_ready(s: &State, results: bool) -> bool {
    registry_route(s)
        && s.integrations.mcp_loaded
        && !s.integrations.loading
        && s.integrations.error.is_none()
        && if results {
            s.integrations.registry.as_ref().is_some_and(|listing|
                listing.cancel.is_none() && matches!(&listing.result, Some(Ok(entries))
                    if entries.len() == 1 && entries[0].name == "io.example/community-research-library"))
        } else {
            s.integrations.registry.is_none()
        }
}

#[cfg(feature = "ui-test")]
pub(crate) fn fixture_review(s: &mut State) {
    s.integrations.fixture_review_pending = true;
    open_fixture_review(s);
}

#[cfg(feature = "ui-test")]
fn open_fixture_review(s: &mut State) {
    if s.integrations.fixture_review_pending && s.integrations.mcp_loaded {
        s.integrations.fixture_review_pending = false;
        // Exercise the real review-opening path, never the confirmation handler.
        request_test(s, "Local tools".into());
    }
}

#[cfg(feature = "ui-test")]
pub(crate) fn fixture_ready(s: &State, review: bool) -> bool {
    let ui = &s.integrations;
    ui.mcp_loaded
        && !ui.loading
        && ui.error.is_none()
        && ui.test.is_none()
        && ui.mcp.iter().any(|peer| {
            peer.name == "Local tools"
                && !peer.enabled
                && peer.state == PeerState::Stopped
                && peer.discovered_tools.is_none()
        })
        && if review {
            matches!(&ui.confirmation, Some(Confirmation::Test(name, _)) if name == "Local tools")
        } else {
            ui.confirmation.is_none()
        }
}

fn private_edit() -> TextEdit {
    TextEdit::new("").secure()
}

fn take_secret(value: &mut TextEdit, clear: bool) -> SecretUpdate {
    let mut previous = std::mem::replace(value, private_edit());
    let mut text = std::mem::take(&mut previous.text);
    if clear {
        text.zeroize();
        SecretUpdate::Clear
    } else if matches!(text.trim(), "" | MCP_SECRET_MASK) {
        text.zeroize();
        SecretUpdate::Keep
    } else {
        SecretUpdate::Set(text)
    }
}

fn argument_lines(value: &str) -> Option<Vec<String>> {
    if value.trim().is_empty() {
        return None;
    }
    Some(value.lines().map(str::to_owned).collect())
}

fn assignments(value: &str) -> Result<Option<BTreeMap<String, String>>, &'static str> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let mut map = BTreeMap::new();
    for line in value.lines().filter(|line| !line.trim().is_empty()) {
        let (key, value) = line
            .split_once('=')
            .ok_or("Use one NAME=value per line for environment variables and headers.")?;
        let key = key.trim();
        if key.is_empty() || map.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err("Give each environment variable or header a unique, non-empty name.");
        }
    }
    Ok(Some(map))
}

fn tool_arguments(value: &str) -> Result<serde_json::Value, &'static str> {
    let value: serde_json::Value = serde_json::from_str(value)
        .map_err(|_| "Enter valid JSON object arguments before running this tool.")?;
    if !value.is_object() {
        return Err("Tool arguments must be a JSON object, not an array or a single value.");
    }
    Ok(value)
}

fn error_message(error: &IntegrationError) -> &'static str {
    match error {
        IntegrationError::Disabled => {
            "This integration is disabled. Enable it in its settings before starting it."
        }
        IntegrationError::ConsentRequired | IntegrationError::ConsentExpired => {
            "Start approval expired or the settings changed. Review the integration and confirm again."
        }
        IntegrationError::NotFound => {
            "That integration or session is no longer available. Refresh and choose it again."
        }
        IntegrationError::Busy => {
            "This integration is already working. Wait for it to finish or cancel its current request."
        }
        IntegrationError::Unavailable => {
            "This integration isn’t available on this device. Your settings are still saved."
        }
        IntegrationError::Expired => "That request was already answered or timed out.",
        IntegrationError::Invalid => {
            "Some integration settings are invalid. Check the fields and try again."
        }
        IntegrationError::Stale => {
            "Discord preferences changed elsewhere. Review the latest settings before saving again."
        }
        IntegrationError::AlreadyExists => {
            "That name already exists. Go back to edit it, or choose a different name and re-enter the private fields."
        }
        IntegrationError::UnmatchedMask => {
            "A masked header or environment variable has no matching saved value. Re-enter the private fields."
        }
        IntegrationError::Storage => {
            "Couldn’t read or save integration settings. Check the local profile and refresh to try again."
        }
        IntegrationError::Failed => {
            "The integration failed. Check that the program is installed or the service is accessible, then try again."
        }
        IntegrationError::Runtime(_) => "The local profile is unavailable. Reopen it to try again.",
    }
}

fn peer_error(error: &IntegrationError, http: bool) -> &'static str {
    if http && matches!(error, IntegrationError::Invalid) {
        "Check the name and service endpoint. Use HTTPS except for HTTP on localhost, 127.0.0.1 or [::1]."
    } else {
        error_message(error)
    }
}

/// Settings may resume an MCP edit, but must not discard another editor or approval.
pub(crate) fn can_show_mcp(s: &State) -> bool {
    let ui = &s.integrations;
    s.interactive()
        && ui.busy.is_none()
        && !discord_failed(s)
        && ui.confirmation.is_none()
        && ui.tools.is_none()
        && ui
            .editor
            .as_ref()
            .is_none_or(|form| form.kind == IntegrationKind::Mcp)
}

/// Select before navigating; the shell refreshes the list unless an editor is open.
pub(crate) fn show_mcp(s: &mut State) -> bool {
    if !can_show_mcp(s) {
        return false;
    }
    let ui = &mut s.integrations;
    ui.page = Page::Mcp;
    if ui.editor.is_none() {
        ui.error = None;
        ui.status = None;
    }
    true
}

#[cfg(feature = "ui-test")]
pub(crate) fn show_discord(s: &mut State) {
    select_page(s, Page::Discord);
}

pub(crate) fn committing(s: &State) -> bool {
    s.integrations.discord_save == DiscordSave::Saving
}

pub(crate) fn discord_failed(s: &State) -> bool {
    matches!(s.integrations.discord_save, DiscordSave::Failed(_))
}

pub(crate) fn recover_discord(s: &mut State) {
    s.integrations.page = Page::Discord;
}

fn select_page(s: &mut State, page: Page) {
    if s.integrations.busy.is_some() || (page != Page::Discord && discord_failed(s)) {
        return;
    }
    leave(s);
    s.integrations.test = None;
    s.integrations.page = page;
    s.integrations.editor = None;
    s.integrations.tools = None;
    s.integrations.confirmation = None;
    s.integrations.error = None;
    s.integrations.status = None;
    refresh(s);
}

/// Read only local metadata; opening or refreshing this page never connects to a peer.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() || s.integrations.busy.is_some() || s.integrations.editor.is_some() {
        return;
    }
    s.integrations.test = None;
    s.integrations.load_generation = s.integrations.load_generation.wrapping_add(1);
    let generation = s.integrations.load_generation;
    let revision = s.integrations.permission_revision;
    let page = s.integrations.page;
    s.integrations.loading = true;
    match page {
        Page::Mcp => s.task(
            |runtime| async move { runtime.mcp_peers().await },
            move |s, result| {
                if generation != s.integrations.load_generation { return; }
                s.integrations.loading = false;
                match result {
                    Ok(peers) => {
                        s.integrations.mcp = peers;
                        s.integrations.mcp_loaded = true;
                        #[cfg(feature = "ui-test")]
                        open_fixture_review(s);
                    }
                    Err(error) => {
                        s.integrations.mcp_loaded = false;
                        s.integrations.error = Some(error_message(&error));
                    }
                }
            },
        ),
        Page::Acp => s.task(
            |runtime| async move { tokio::join!(runtime.acp_peers(), runtime.acp_sessions(), runtime.acp_permissions()) },
            move |s, (peers, sessions, permissions)| {
                if generation != s.integrations.load_generation { return; }
                s.integrations.loading = false;
                match peers {
                    Ok(peers) => { s.integrations.acp = peers; s.integrations.acp_loaded = true; }
                    Err(error) => {
                        s.integrations.acp_loaded = false;
                        s.integrations.error = Some(error_message(&error));
                    }
                }
                match sessions {
                    Ok(sessions) => {
                        if s.integrations.answer.as_ref().is_some_and(|(id, _)| !sessions.iter().any(|session| &session.id == id)) {
                            s.integrations.answer = None;
                        }
                        if let Some(id) = &s.integrations.draining
                            && !sessions.iter().any(|session| &session.id == id && session.busy)
                        {
                            s.integrations.draining = None;
                        }
                        s.integrations.replace_sessions(sessions);
                    }
                    Err(error) => s.integrations.error = Some(error_message(&error)),
                }
                if revision == s.integrations.permission_revision {
                    match permissions {
                        Ok(permissions) => s.integrations.permissions.replace(permissions),
                        Err(_) => s.integrations.error = Some("Approval requests couldn’t be read. Refresh to try again; no permission has been granted."),
                    }
                }
            },
        ),
        Page::Discord => s.task(
            |runtime| async move { runtime.discord_snapshot().await },
            move |s, result| {
                let ui = &mut s.integrations;
                if generation != ui.load_generation {
                    return;
                }
                ui.loading = false;
                let retry = ui.discord_read_failed;
                ui.discord_read_failed = result.is_err();
                match result {
                    Ok((settings, status)) => {
                        let changed = ui.discord_status.as_ref() != Some(&status);
                        ui.discord_status = Some(status);
                        match &mut ui.discord {
                            Some(form) if changed || form.base != settings => {
                                form.rebase(settings);
                                discord_changed(s);
                            }
                            Some(_) => {}
                            None => {
                                ui.discord = Some(DiscordForm::new(settings));
                                if ui.discord_save == DiscordSave::Committed {
                                    // A newer commit may have won before the readback.
                                    // Don't label its values as the ones we just saved.
                                    ui.discord_save = if retry || changed {
                                        DiscordSave::Idle
                                    } else {
                                        DiscordSave::Saved
                                    };
                                }
                            }
                        }
                    }
                    Err(_) => {
                        if ui.discord_save == DiscordSave::Saved {
                            ui.discord_save = DiscordSave::Idle;
                        }
                    }
                }
            },
        ),
    }
}

fn manual_refresh(s: &mut State) {
    s.integrations.error = None;
    refresh(s);
}

/// Poll while a prompt, approval, cancellation or session lifecycle operation is outstanding.
pub(crate) fn poll(s: &mut State) -> bool {
    if !s.ready()
        || !s.integrations.ephemeral()
        || s.integrations.permission_polling
        || Instant::now() < s.integrations.poll_due
    {
        return false;
    }
    s.integrations.poll_due = Instant::now() + Duration::from_millis(500);
    if s.integrations.page != Page::Acp
        && (s.integrations.sessions.iter().any(|session| session.busy)
            || s.integrations
                .mode_change
                .as_ref()
                .is_some_and(|change| change.result.is_none())
            || s.integrations
                .config_change
                .as_ref()
                .is_some_and(|change| change.result.is_none()))
    {
        s.integrations.permission_polling = true;
        let generation = s.integrations.load_generation;
        s.task(
            |runtime| async move { runtime.acp_sessions().await },
            move |s, result| {
                s.integrations.permission_polling = false;
                if generation == s.integrations.load_generation
                    && let Ok(sessions) = result
                {
                    s.integrations.replace_sessions(sessions);
                }
            },
        );
        return true;
    }
    if s.integrations.page == Page::Acp
        && (s
            .integrations
            .config_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
            || s.integrations.draining.is_some()
            || s.integrations
                .mode_change
                .as_ref()
                .is_some_and(|change| change.result.is_none())
            || s.integrations.sessions.iter().any(|session| session.busy))
    {
        if !s.integrations.loading {
            refresh(s);
        }
        return true;
    }
    s.integrations.permission_polling = true;
    let revision = s.integrations.permission_revision;
    s.task(
        |runtime| async move { runtime.acp_permissions().await },
        move |s, result| {
            s.integrations.permission_polling = false;
            if revision != s.integrations.permission_revision { return; }
            match result {
                Ok(permissions) => s.integrations.permissions.replace(permissions),
                Err(_) => s.integrations.error = Some("Approval requests couldn’t be read. Refresh to try again; no permission has been granted."),
            }
        },
    );
    true
}

fn open_form(s: &mut State, kind: IntegrationKind, name: Option<String>) {
    if s.integrations.busy.is_some() {
        return;
    }
    leave(s);
    s.integrations.test = None;
    s.integrations.confirmation = None;
    let peer = name.as_deref().and_then(|name| {
        let peers = match kind {
            IntegrationKind::Mcp => &s.integrations.mcp,
            _ => &s.integrations.acp,
        };
        peers.iter().find(|peer| peer.name == name)
    });
    s.integrations.editor = Some(match peer {
        Some(peer) => PeerForm::saved(kind, peer),
        None => PeerForm::new(kind),
    });
    s.integrations.error = None;
    s.integrations.status = None;
}

fn close_form(s: &mut State) {
    if s.integrations.busy.is_some() {
        return;
    }
    s.integrations.editor = None;
    s.integrations.error = None;
    // An edit can outlive a change in another window. Refreshes were suspended while it was open.
    refresh(s);
}

fn save_peer(s: &mut State) {
    if !s.ready() || s.integrations.busy.is_some() {
        return;
    }
    let Some(form) = s.integrations.editor.as_mut() else {
        return;
    };
    let peers = if form.kind == IntegrationKind::Mcp {
        &s.integrations.mcp
    } else {
        &s.integrations.acp
    };
    match form.prepare(peers) {
        Ok(change) => change_peer(s, change),
        Err(error) => s.integrations.error = Some(error),
    }
}

fn change_peer(s: &mut State, change: Change) {
    if !s.ready() {
        return;
    }
    let Some(operation) = s.integrations.begin() else {
        return;
    };
    s.integrations.test = None;
    if let Change::StopAcp(id) = &change
        && s.integrations
            .config_change
            .as_ref()
            .is_some_and(|config| &config.id == id)
    {
        s.integrations.discard_config();
    }
    if let Change::StopAcp(id) = &change
        && s.integrations
            .mode_change
            .as_ref()
            .is_some_and(|mode| &mode.id == id)
    {
        s.integrations.discard_mode();
    }
    if let Change::StopAcp(id) = &change
        && s.integrations
            .close
            .as_ref()
            .is_some_and(|close| &close.id == id)
    {
        s.integrations.close = None;
    }
    let http = matches!(&change, Change::Mcp(edit) if edit.transport == McpTransport::Http);
    s.task(
        move |runtime| async move {
            match change {
                Change::Mcp(edit) => runtime.save_mcp(edit).await,
                Change::Acp(edit) => runtime.save_acp(edit).await,
                Change::Remove(IntegrationKind::Mcp, name) => runtime.remove_mcp(&name).await,
                Change::Remove(IntegrationKind::Acp, name) => runtime.remove_acp(&name).await,
                Change::StopMcp(name) => runtime.mcp_stop(&name).await,
                Change::StopAcp(id) => runtime.acp_stop(&id).await,
                Change::Remove(IntegrationKind::Discord, _) => {
                    unreachable!("Discord has no peer entry")
                }
            }
        },
        move |s, result| {
            if s.integrations.busy != Some(operation) {
                return;
            }
            s.integrations.busy = None;
            match result {
                Ok(()) => {
                    s.integrations.editor = None;
                    s.integrations.status = Some("Integration updated.");
                    refresh(s);
                }
                Err(error) => s.integrations.error = Some(peer_error(&error, http)),
            }
        },
    );
}

fn request_start(s: &mut State, kind: IntegrationKind, name: String) {
    if !s.ready() || s.integrations.start_blocked(kind) {
        return;
    }
    s.integrations.confirmation_serial = s.integrations.confirmation_serial.wrapping_add(1);
    s.integrations.confirmation = Some(Confirmation::Start(kind, name));
}

fn request_test(s: &mut State, name: String) {
    if !s.ready() || s.integrations.busy.is_some() {
        return;
    }
    let Some(runtime) = s.runtime_handle() else {
        return;
    };
    // Bind the review to this saved revision. Confirmation consumes this exact
    // token, never a freshly minted approval for settings changed behind it.
    let consent = match runtime.confirm_integration_start(IntegrationKind::Mcp, &name) {
        Ok(consent) => consent,
        Err(error) => {
            s.integrations.error = Some(error_message(&error));
            return;
        }
    };
    s.integrations.test = None;
    s.integrations.confirmation_serial = s.integrations.confirmation_serial.wrapping_add(1);
    s.integrations.confirmation = Some(Confirmation::Test(name, consent));
}

fn test_connection(s: &mut State, name: String, consent: StartConsent) {
    s.integrations.operation = s.integrations.operation.wrapping_add(1);
    let operation = s.integrations.operation;
    let http = s
        .integrations
        .mcp
        .iter()
        .any(|peer| peer.name == name && peer.transport == Some(McpTransport::Http));
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    s.integrations.test = Some(ConnectionTest {
        peer: name.clone(),
        operation,
        cancel: Some(cancel),
        result: None,
    });
    s.task(
        move |runtime| async move {
            tokio::select! {
                biased;
                _ = cancelled => None,
                result = runtime.mcp_test(&name, consent) => Some(result),
            }
        },
        move |s, result| {
            let Some(test) = s
                .integrations
                .test
                .as_mut()
                .filter(|test| test.operation == operation)
            else {
                return;
            };
            if let Some(result) = result {
                test.result = Some(result.map_err(|error| peer_error(&error, http)));
                test.cancel = None;
            }
        },
    );
}

fn confirm(s: &mut State, review: u64) {
    if s.integrations.confirmation_serial != review {
        return;
    }
    if !s.ready() || s.integrations.busy.is_some() {
        return;
    }
    let Some(confirmation) = s.integrations.confirmation.take() else {
        return;
    };
    match confirmation {
        Confirmation::Test(name, consent) => test_connection(s, name, consent),
        Confirmation::Remove(kind, name) => change_peer(s, Change::Remove(kind, name)),
        Confirmation::Call {
            peer,
            tool,
            arguments,
        } => call_tool(s, peer, tool, arguments),
        Confirmation::Start(kind, name) => {
            if s.integrations.start_blocked(kind) {
                return;
            }
            let Some(runtime) = s.runtime_handle() else {
                return;
            };
            let http = kind == IntegrationKind::Mcp
                && s.integrations
                    .mcp
                    .iter()
                    .any(|peer| peer.name == name && peer.transport == Some(McpTransport::Http));
            // This is the local confirmation button handler, not a load, model action or import.
            let consent = match runtime.confirm_integration_start(kind, &name) {
                Ok(consent) => consent,
                Err(error) => {
                    s.integrations.error = Some(error_message(&error));
                    return;
                }
            };
            let Some(operation) = s.integrations.begin() else {
                return;
            };
            s.task(
                move |runtime| async move {
                    match kind {
                        IntegrationKind::Mcp => {
                            runtime.mcp_start(&name, consent).await.map(|()| None)
                        }
                        IntegrationKind::Acp => runtime.acp_start(&name, consent).await.map(Some),
                        IntegrationKind::Discord => {
                            runtime.discord_start(consent).await.map(|()| None)
                        }
                    }
                },
                move |s, result| {
                    if s.integrations.busy != Some(operation) {
                        return;
                    }
                    s.integrations.busy = None;
                    match result {
                        Ok(session) => {
                            if let Some(session) = session {
                                s.integrations.select_session(session.id);
                            }
                            s.integrations.status =
                                Some("Integration started for this app session.");
                        }
                        Err(error) => s.integrations.error = Some(peer_error(&error, http)),
                    }
                    refresh(s);
                },
            );
        }
    }
}

fn discover_tools(s: &mut State, peer: String) {
    if !s.ready() || s.integrations.busy.is_some() {
        return;
    }
    leave(s);
    s.integrations.operation = s.integrations.operation.wrapping_add(1);
    let generation = s.integrations.operation;
    s.integrations.tools = Some(ToolBrowser {
        peer: peer.clone(),
        generation,
        loading: true,
        tools: Vec::new(),
        selected: None,
        arguments: private_edit(),
        result: None,
        error: None,
    });
    s.task(
        move |runtime| async move { runtime.mcp_tools(&peer).await },
        move |s, result| {
            let Some(browser) = s
                .integrations
                .tools
                .as_mut()
                .filter(|browser| browser.generation == generation)
            else {
                return;
            };
            browser.loading = false;
            match result {
                Ok(tools) => browser.tools = tools,
                Err(error) => browser.error = Some(error_message(&error)),
            }
        },
    );
}

fn prepare_tool(s: &mut State) {
    if s.integrations.busy.is_some() {
        return;
    }
    let Some(browser) = s.integrations.tools.as_mut() else {
        return;
    };
    let Some(tool) = browser
        .selected
        .as_ref()
        .filter(|tool| !tool.trim().is_empty())
    else {
        return;
    };
    match tool_arguments(&browser.arguments.text) {
        Ok(arguments) => {
            s.integrations.confirmation_serial = s.integrations.confirmation_serial.wrapping_add(1);
            s.integrations.confirmation = Some(Confirmation::Call {
                peer: browser.peer.clone(),
                tool: tool.clone(),
                arguments,
            });
            browser.error = None;
        }
        Err(error) => browser.error = Some(error),
    }
}

fn call_tool(s: &mut State, peer: String, tool: String, arguments: serde_json::Value) {
    let Some(browser) = s.integrations.tools.as_mut() else {
        return;
    };
    let generation = browser.generation;
    browser.arguments = private_edit();
    browser.result = None;
    browser.error = None;
    let Some(operation) = s.integrations.begin() else {
        return;
    };
    s.task(
        move |runtime| async move { runtime.mcp_call(&peer, &tool, arguments).await },
        move |s, result| {
            if s.integrations.busy != Some(operation) {
                return;
            }
            s.integrations.busy = None;
            let Some(browser) = s
                .integrations
                .tools
                .as_mut()
                .filter(|browser| browser.generation == generation)
            else {
                return;
            };
            match result {
                Ok(result) => browser.result = Some(result),
                Err(error) => browser.error = Some(error_message(&error)),
            }
        },
    );
}

fn prompt_session(s: &mut State) {
    if !s.ready()
        || s.integrations.start_blocked(IntegrationKind::Acp)
        || s.integrations.confirmation.is_some()
    {
        return;
    }
    let id = s.integrations.session.text.trim().to_owned();
    if id.is_empty() {
        s.integrations.error = Some("Enter a session id first.");
        return;
    }
    if s.integrations
        .sessions
        .iter()
        .any(|session| session.id == id && session.busy)
        || s.integrations
            .config_change
            .as_ref()
            .is_some_and(|change| change.id == id && change.result.is_none())
        || s.integrations
            .mode_change
            .as_ref()
            .is_some_and(|change| change.id == id && change.result.is_none())
        || s.integrations
            .close
            .as_ref()
            .is_some_and(|close| close.id == id && close.result.is_none())
    {
        return;
    }
    if s.integrations.prompt.text.trim().is_empty() {
        s.integrations.error = Some("Enter a prompt first.");
        return;
    }
    let prompt = s.integrations.prompt.text.clone();
    s.integrations.prompt_generation = s.integrations.prompt_generation.wrapping_add(1);
    let generation = s.integrations.prompt_generation;
    s.integrations.prompting = Some((generation, id.clone()));
    s.integrations.answer = None;
    s.integrations.error = None;
    s.integrations.status = None;
    s.integrations.poll_due = Instant::now();
    s.task(
        move |runtime| async move { runtime.acp_prompt(&id, prompt).await },
        move |s, result| {
            if !s
                .integrations
                .prompting
                .as_ref()
                .is_some_and(|(version, _)| *version == generation)
            {
                return;
            }
            let (_, session) = s.integrations.prompting.take().unwrap();
            s.integrations.permission_revision = s.integrations.permission_revision.wrapping_add(1);
            if s.integrations.session.text.trim() != session {
                refresh(s);
                return;
            }
            match result {
                Ok(answer) => {
                    if answer.is_empty() {
                        s.integrations.status =
                            Some("Agent finished without reply text or a stop reason.");
                    } else {
                        s.integrations.answer = Some((session, answer));
                        s.integrations.status = Some("Agent turn finished.");
                    }
                }
                Err(IntegrationError::Expired) => {
                    s.integrations.draining = Some(session);
                    s.integrations.status = Some("The prompt was cancelled, stopped or timed out.");
                }
                Err(error) => s.integrations.error = Some(error_message(&error)),
            }
            refresh(s);
        },
    );
}

fn cancel_prompt(s: &mut State) {
    if !s.ready() || s.integrations.cancelling {
        return;
    }
    let Some((generation, id)) = s.integrations.prompting.clone() else {
        return;
    };
    s.integrations.cancelling = true;
    s.task(
        move |runtime| async move { runtime.acp_cancel(&id).await },
        move |s, result| {
            if s.integrations.prompt_generation != generation {
                return;
            }
            // Even if the response won the race, a queued cancel must finish
            // before a new turn in this session becomes admissible.
            s.integrations.cancelling = false;
            if s.integrations.prompting.is_none() {
                return;
            }
            match result {
                Ok(()) => s.integrations.status = Some("Cancellation requested."),
                Err(error) => s.integrations.error = Some(error_message(&error)),
            }
        },
    );
}

fn answer_permission(s: &mut State, id: &str, decision: PermissionDecision) {
    if !s.ready() {
        return;
    }
    let Some(answer) = s.integrations.permissions.begin(id, decision) else {
        return;
    };
    s.integrations.permission_revision = s.integrations.permission_revision.wrapping_add(1);
    let request_id = answer.id.clone();
    let decision = answer.decision;
    s.task(
        move |runtime| async move { runtime.acp_answer(&request_id, decision).await },
        move |s, result| {
            s.integrations.permission_revision = s.integrations.permission_revision.wrapping_add(1);
            s.integrations.permissions.finish(answer, result);
        },
    );
}

fn discord_changed(s: &mut State) {
    s.integrations.discord_revision = s.integrations.discord_revision.wrapping_add(1);
    if s.integrations.discord_save == DiscordSave::Saved {
        s.integrations.discord_save = DiscordSave::Idle;
    }
}

fn discard_discord(s: &mut State) {
    if s.integrations.busy.is_some() {
        return;
    }
    if let Some(form) = &mut s.integrations.discord {
        form.token.text.zeroize();
        *form = DiscordForm::new(form.base.clone());
        s.integrations.discord_save = DiscordSave::Idle;
        discord_changed(s);
    }
}

fn save_discord(s: &mut State) {
    if !s.interactive() || s.integrations.busy.is_some() || s.integrations.discord_read_failed {
        return;
    }
    let Some(base) = s.integrations.discord_status.clone() else {
        return;
    };
    let Some(form) = s
        .integrations
        .discord
        .as_mut()
        .filter(|form| form.can_save())
    else {
        return;
    };
    let mut settings = form.value.clone();
    settings.owner_username.clone_from(&form.owner.text);
    settings.owner_user_id.clone_from(&form.owner_id.text);
    let token = take_secret(&mut form.token, std::mem::take(&mut form.clear_token));
    form.retry_token = !matches!(token, SecretUpdate::Keep);
    let edit = DiscordEdit { settings, token };
    let Some(operation) = s.integrations.begin() else {
        return;
    };
    s.integrations.discord_save = DiscordSave::Saving;
    s.task(
        move |runtime| async move { runtime.save_discord_if_current(base, edit).await },
        move |s, result| {
            if s.integrations.busy != Some(operation) {
                return;
            }
            s.integrations.busy = None;
            s.integrations.discord_save = match result {
                Ok(committed) => {
                    s.integrations.discord = None;
                    s.integrations.discord_status = Some(committed);
                    DiscordSave::Committed
                }
                Err(IntegrationError::Stale) => {
                    DiscordSave::Failed(error_message(&IntegrationError::Stale))
                }
                Err(_) => DiscordSave::Failed(
                    "Couldn’t save Discord preferences. Review your edits and try again.",
                ),
            };
            // Include changes that arrived during the write, even on failure.
            refresh(s);
        },
    );
}

fn private_field(
    s: &State,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut State) -> &mut TextEdit,
    multiline: bool,
) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(theme::hint(&s.theme, label))
        .child(
            text_input(value, TextStyle::new(14.0, 400.0))
                .key(key)
                .label(label)
                .secure()
                .w_full()
                .h(if multiline { 96.0 } else { 48.0 })
                .px(12.0)
                .color(s.theme.text)
                .fill(s.theme.surface)
                .radius(8.0)
                .border(1.0, s.theme.border)
                .focus_border(s.theme.accent)
                .return_inserts_newline(multiline)
                .on_edit(edit)
                .on_input_change(|s: &mut State, _| {
                    if s.integrations.page == Page::Discord {
                        if let Some(form) = &mut s.integrations.discord {
                            form.clear_token = false;
                        }
                        discord_changed(s);
                    }
                })
                .disabled(s.integrations.busy.is_some()),
        )
}

fn toggle(
    s: &State,
    key: &str,
    label: &str,
    checked: bool,
    press: impl Fn(&mut State) + 'static,
) -> El {
    theme::button(&s.theme, key, label, press)
        .role("switch")
        .label(label)
        .checked(checked)
        .disabled(s.integrations.busy.is_some() || !s.ready())
}

fn form_view(s: &State, form: &PeerForm) -> El {
    let t = &s.theme;
    let locked = s.integrations.busy.is_some();
    let mcp = matches!(form.kind, IntegrationKind::Mcp);
    let mut body = col().key("integration-editor").w_full().gap(16.0)
        .child(theme::button(t, "integration-editor-cancel", "Back to integrations", close_form).disabled(locked))
        .child(theme::title(t, if form.existing { "Edit integration" } else { "Add an integration" }))
        .child(theme::hint(t, "Saving only stores settings on this device. It does not start a program, connect to a service or enable tools in chat."))
        .child(theme::field(t, "integration-name", "Name", &form.name, |s| &mut s.integrations.editor.as_mut().unwrap().name).disabled(locked || form.existing))
        .child(toggle(s, "integration-enabled", "Available to start", form.enabled, |s| {
            if let Some(form) = s.integrations.editor.as_mut() { form.enabled = !form.enabled; }
        }));
    if mcp {
        body = body.child(
            row()
                .gap(16.0)
                .child(
                    theme::button(t, "integration-stdio", "Local program (stdio)", |s| {
                        if let Some(form) = s.integrations.editor.as_mut() {
                            form.transport = McpTransport::Stdio;
                        }
                    })
                    .role("radio")
                    .checked(matches!(form.transport, McpTransport::Stdio))
                    .disabled(locked),
                )
                .child(
                    theme::button(t, "integration-http", "Web service", |s| {
                        if let Some(form) = s.integrations.editor.as_mut() {
                            form.transport = McpTransport::Http;
                        }
                    })
                    .role("radio")
                    .checked(matches!(form.transport, McpTransport::Http))
                    .disabled(locked),
                ),
        );
    }
    body = body.child(theme::hint(t, "Saved commands, arguments, endpoints and credentials are never read back. Leave replacement fields blank to keep them. New values are concealed and cleared when submitted."));
    if !mcp || matches!(form.transport, McpTransport::Stdio) {
        body = body
            .child(private_field(
                s,
                "integration-command",
                "External program (write-only, no shell)",
                &form.command,
                |s| &mut s.integrations.editor.as_mut().unwrap().command,
                false,
            ))
            .child(private_field(
                s,
                "integration-args",
                "Arguments (write-only, one argument per line)",
                &form.args,
                |s| &mut s.integrations.editor.as_mut().unwrap().args,
                true,
            ))
            .child(toggle(
                s,
                "integration-clear-args",
                "Clear saved arguments",
                form.clear_args,
                |s| {
                    if let Some(form) = s.integrations.editor.as_mut() {
                        form.clear_args = !form.clear_args;
                    }
                },
            ))
            .child(private_field(
                s,
                "integration-cwd",
                "Working directory (write-only)",
                &form.cwd,
                |s| &mut s.integrations.editor.as_mut().unwrap().cwd,
                false,
            ))
            .child(toggle(
                s,
                "integration-clear-cwd",
                "Clear saved working directory",
                form.clear_cwd,
                |s| {
                    if let Some(form) = s.integrations.editor.as_mut() {
                        form.clear_cwd = !form.clear_cwd;
                    }
                },
            ))
            .child(private_field(
                s,
                "integration-env",
                "Environment (write-only, one NAME=value per line)",
                &form.env,
                |s| &mut s.integrations.editor.as_mut().unwrap().env,
                true,
            ))
            .child(toggle(
                s,
                "integration-clear-env",
                "Clear saved environment",
                form.clear_env,
                |s| {
                    if let Some(form) = s.integrations.editor.as_mut() {
                        form.clear_env = !form.clear_env;
                    }
                },
            ));
    } else {
        body = body
            .child(theme::hint(
                t,
                "Use HTTPS for remote services. HTTP is limited to localhost, 127.0.0.1 and [::1].",
            ))
            .child(private_field(
                s,
                "integration-url",
                "Service endpoint (write-only)",
                &form.url,
                |s| &mut s.integrations.editor.as_mut().unwrap().url,
                false,
            ))
            .child(private_field(
                s,
                "integration-headers",
                "Headers (write-only, one NAME=value per line)",
                &form.headers,
                |s| &mut s.integrations.editor.as_mut().unwrap().headers,
                true,
            ))
            .child(toggle(
                s,
                "integration-clear-headers",
                "Clear saved headers",
                form.clear_headers,
                |s| {
                    if let Some(form) = s.integrations.editor.as_mut() {
                        form.clear_headers = !form.clear_headers;
                    }
                },
            ));
    }
    if mcp {
        body = body
            .child(private_field(
                s,
                "integration-token",
                "Bearer token (write-only)",
                &form.token,
                |s| &mut s.integrations.editor.as_mut().unwrap().token,
                false,
            ))
            .child(toggle(
                s,
                "integration-clear-token",
                "Forget saved bearer token",
                form.clear_token,
                |s| {
                    if let Some(form) = s.integrations.editor.as_mut() {
                        form.clear_token = !form.clear_token;
                    }
                },
            ));
    } else {
        body = body.child(theme::hint(t, "Agents always ask before tool access. Only a single-use approval can be granted; there is no blanket or session-wide permission."));
    }
    body.child(
        theme::primary(
            t,
            "integration-save",
            if locked {
                "Saving…"
            } else {
                "Save integration"
            },
            save_peer,
        )
        .disabled(locked || !s.ready()),
    )
}

fn registry_view(s: &State) -> El {
    let t = &s.theme;
    let listing = s.integrations.registry.as_ref();
    let receipt = listing.map(|listing| listing.operation);
    let epoch = s.integrations.registry_epoch;
    let pending = listing.is_some_and(|listing| listing.result.is_none());
    let failed = listing.is_some_and(|listing| matches!(listing.result, Some(Err(_))));
    let mut body = col().key(format!("mcp-registry-lifetime-{epoch}")).w_full().gap(12.0)
        .child(theme::title(t, "Registry"))
        .child(theme::hint(t, "Search contacts the public MCP registry for its latest listings. It does not add or start servers."))
        .child(theme::button(t,
            if failed { "mcp-registry-retry" } else { "mcp-registry-search" },
            if failed { "Retry" } else { "Search" },
            move |s| search_registry(s, epoch, receipt))
            .disabled(pending || !s.ready() || s.integrations.busy.is_some()));
    match listing.and_then(|listing| listing.result.as_ref()) {
        None if pending => {
            body = body.child(
                theme::hint(t, "Reading the public registry…")
                    .key("mcp-registry-pending")
                    .role("status"),
            )
        }
        None => {
            body = body.child(
                theme::hint(t, "No registry request has been made.")
                    .key("mcp-registry-not-requested"),
            )
        }
        Some(Err(error)) => {
            body = body.child(
                text(*error)
                    .wrap()
                    .color(t.danger)
                    .key("mcp-registry-error")
                    .role("alert"),
            )
        }
        Some(Ok(entries)) if entries.is_empty() => {
            body = body.child(
                theme::hint(t, "The registry returned no listings.")
                    .key("mcp-registry-empty")
                    .role("status"),
            )
        }
        Some(Ok(entries)) => {
            let mut results = col().key("mcp-registry-results").w_full().gap(12.0);
            for (index, entry) in entries.iter().enumerate() {
                let mut card = col()
                    .key(format!("mcp-registry-entry-{index}"))
                    .w_full()
                    .min_w(0.0)
                    .gap(8.0)
                    .padding(16.0)
                    .radius(16.0)
                    .fill(t.surface)
                    .border(1.0, t.border);
                for (field, value) in [
                    ("name", entry.name.as_str()),
                    ("description", entry.description.as_str()),
                    ("url", entry.url.as_str()),
                    ("version", entry.version.as_deref().unwrap_or("")),
                ] {
                    if !value.is_empty() {
                        card = card.child(
                            text(value.to_owned())
                                .key(format!("mcp-registry-entry-{index}-{field}"))
                                .wrap_anywhere()
                                .selectable(true)
                                .w_full()
                                .min_w(0.0)
                                .color(t.text),
                        );
                    }
                }
                results = results.child(card);
            }
            body = body.child(results);
        }
    }
    body
}

fn peer_list(s: &State, kind: IntegrationKind) -> El {
    let t = &s.theme;
    let mcp = matches!(kind, IntegrationKind::Mcp);
    let prefix = if mcp { "mcp" } else { "acp" };
    let peers = if mcp {
        &s.integrations.mcp
    } else {
        &s.integrations.acp
    };
    let loaded = if mcp {
        s.integrations.mcp_loaded
    } else {
        s.integrations.acp_loaded
    };
    let locked = s.integrations.busy.is_some() || !s.ready();
    let mut body = col().w_full().gap(16.0)
        .child(theme::title(t, if mcp { "MCP tools" } else { "ACP agents" }))
        .child(theme::hint(t, if mcp {
            "Connect tools you trust. Saved peers stay stopped until you explicitly start one. Tool calls require another confirmation."
        } else {
            "Work with an external agent you choose. New sessions require explicit start approval, and tool access is always permission-gated."
        }))
        .child(theme::button(t, &format!("{prefix}-add"), if mcp { "Add tool server" } else { "Add agent" }, move |s| open_form(s, kind, None))
            .disabled(locked || !loaded || s.integrations.loading));
    if peers.is_empty() && loaded && !s.integrations.loading {
        body = body.child(
            theme::hint(
                t,
                if mcp {
                    "No MCP server is configured on this device."
                } else {
                    "No ACP agent is registered on this device."
                },
            )
            .key(format!("{prefix}-empty")),
        );
    }
    for peer in peers {
        let name = peer.name.clone();
        let edit_name = name.clone();
        let remove_name = name.clone();
        let start_name = name.clone();
        let stop_name = name.clone();
        let state = match peer.state {
            PeerState::Stopped => "Stopped",
            PeerState::Starting => "Starting…",
            PeerState::Running => "Running",
        };
        let mut card = col()
            .key(format!("{prefix}-peer-{name}"))
            .w_full()
            .gap(8.0)
            .padding(16.0)
            .radius(16.0)
            .fill(t.surface)
            .border(1.0, t.border)
            .child(text(&name).color(t.text).font(TextStyle::new(16.0, 500.0)))
            .child(theme::hint(
                t,
                &format!(
                    "{state} · {}",
                    if peer.enabled {
                        "Available to start"
                    } else {
                        "Disabled"
                    }
                ),
            ))
            .child(theme::hint(
                t,
                match peer.transport {
                    Some(McpTransport::Stdio) => "Local program (stdio)",
                    Some(McpTransport::Http) => "Web service",
                    None => "External agent · Ask before tool access",
                },
            ))
            .child(theme::hint(
                t,
                if peer.has_secrets {
                    "Private configuration is stored. Its values are never displayed."
                } else {
                    "No private credential is recorded."
                },
            ))
            .child(
                theme::button(
                    t,
                    &format!("{prefix}-edit-{name}"),
                    "Edit settings",
                    move |s| open_form(s, kind, Some(edit_name.clone())),
                )
                .disabled(locked),
            )
            .child(
                theme::button(
                    t,
                    &format!("{prefix}-remove-{name}"),
                    "Remove…",
                    move |s| {
                        s.integrations.confirmation_serial =
                            s.integrations.confirmation_serial.wrapping_add(1);
                        s.integrations.confirmation =
                            Some(Confirmation::Remove(kind, remove_name.clone()));
                    },
                )
                .disabled(locked),
            );
        if matches!(peer.state, PeerState::Stopped) {
            card = card.child(
                theme::primary(
                    t,
                    &format!("{prefix}-start-{name}"),
                    if mcp {
                        "Start…"
                    } else {
                        "Start agent session…"
                    },
                    move |s| request_start(s, kind, start_name.clone()),
                )
                .disabled(!s.ready() || s.integrations.start_blocked(kind) || !peer.enabled),
            );
        } else if mcp {
            card = card.child(
                theme::button(t, &format!("mcp-stop-{name}"), "Stop server", move |s| {
                    change_peer(s, Change::StopMcp(stop_name.clone()))
                })
                .disabled(locked),
            );
        }
        if mcp {
            let test_name = name.clone();
            let test = s
                .integrations
                .test
                .as_ref()
                .filter(|test| test.peer == name);
            let testing = test.is_some_and(|test| test.result.is_none());
            card = card.child(
                theme::button(
                    t,
                    &format!("mcp-test-{name}"),
                    if test.is_some_and(|test| matches!(test.result, Some(Err(_)))) {
                        "Retry test…"
                    } else {
                        "Test connection…"
                    },
                    move |s| request_test(s, test_name.clone()),
                )
                .min_h(48.0)
                .min_w(48.0)
                .disabled(locked || testing),
            );
            if let Some(test) = test {
                match &test.result {
                    None => {
                        let operation = test.operation;
                        card = card.child(
                            col()
                                .key(format!("mcp-test-attempt-{operation}"))
                                .w_full()
                                .gap(8.0)
                                .child(
                                    theme::hint(t, "Testing connection…")
                                        .key(format!("mcp-testing-{name}"))
                                        .role("status"),
                                )
                                .child(theme::button(
                                    t,
                                    &format!("mcp-test-cancel-{name}"),
                                    "Cancel test",
                                    move |s| {
                                        if s.integrations
                                            .test
                                            .as_ref()
                                            .is_some_and(|test| test.operation == operation)
                                        {
                                            s.integrations.test = None;
                                        }
                                    },
                                )),
                        );
                    }
                    Some(result) => {
                        let label = match result {
                            Ok(count) => format!("OK · {count} tool(s)"),
                            Err(error) => format!("Connection test failed. {error}"),
                        };
                        card = card.child(
                            theme::hint(t, &label)
                                .key(format!("mcp-test-result-{name}"))
                                .role(if result.is_ok() { "status" } else { "alert" }),
                        );
                    }
                }
            }
        }
        if mcp && matches!(peer.state, PeerState::Running) {
            let tools_name = name.clone();
            card = card.child(
                theme::button(t, &format!("mcp-tools-{name}"), "Browse tools", move |s| {
                    discover_tools(s, tools_name.clone())
                })
                .disabled(locked),
            );
        }
        body = body.child(card);
    }
    body
}

fn permissions_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0);
    if !s.integrations.permissions.rows.is_empty() {
        body = body
            .child(theme::title(t, "Permission requests"))
            .child(theme::hint(
                t,
                "Check the agent and session before approving. Rejecting never grants access.",
            ));
    }
    for card in &s.integrations.permissions.rows {
        let id = card.permission.id.clone();
        let reject_id = id.clone();
        let mut view = col()
            .key(format!("permission-{id}"))
            .w_full()
            .gap(8.0)
            .padding(16.0)
            .radius(16.0)
            .fill(t.surface)
            .border(1.0, t.border);
        if let Some(session) = s
            .integrations
            .sessions
            .iter()
            .find(|session| session.id == card.permission.session_id)
        {
            view = view.child(theme::hint(t, &format!("Agent: {}", session.peer)));
        }
        view = view
            .child(theme::hint(
                t,
                &format!(
                    "Session {} · {}",
                    card.permission.session_id, card.permission.tool
                ),
            ))
            .child(
                theme::primary(
                    t,
                    &format!("permission-allow-{id}"),
                    "Allow once",
                    move |s| answer_permission(s, &id, PermissionDecision::AllowOnce),
                )
                .disabled(!s.ready() || card.busy.is_some() || !card.permission.can_allow_once),
            )
            .child(
                theme::button(
                    t,
                    &format!("permission-reject-{reject_id}"),
                    "Reject",
                    move |s| answer_permission(s, &reject_id, PermissionDecision::Reject),
                )
                .disabled(!s.ready() || card.busy.is_some()),
            );
        if !card.permission.can_allow_once {
            view = view.child(theme::hint(
                t,
                "No one-time approval offered. Only Reject is available.",
            ));
        }
        if card.busy.is_some() {
            view = view.child(theme::hint(t, "Sending your answer…").role("status"));
        }
        if let Some(error) = card.error {
            view = view.child(text(error).color(t.danger).wrap().role("alert"));
        }
        body = body.child(view);
    }
    if let Some(notice) = s.integrations.permissions.notice {
        body = body.child(
            theme::hint(t, notice)
                .key("permission-notice")
                .role("status"),
        );
    }
    body
}

fn acp_view(s: &State) -> El {
    let t = &s.theme;
    let prompting = s.integrations.prompting.is_some();
    let locked = s.integrations.start_blocked(IntegrationKind::Acp)
        || s.integrations.confirmation.is_some()
        || !s.ready();
    let selected_busy = s
        .integrations
        .sessions
        .iter()
        .any(|session| session.id == s.integrations.session.text.trim() && session.busy)
        || s.integrations.close.as_ref().is_some_and(|close| {
            close.id == s.integrations.session.text.trim() && close.result.is_none()
        })
        || s.integrations.mode_change.as_ref().is_some_and(|change| {
            change.id == s.integrations.session.text.trim() && change.result.is_none()
        })
        || s.integrations.config_change.as_ref().is_some_and(|change| {
            change.id == s.integrations.session.text.trim() && change.result.is_none()
        });
    let mut body = col()
        .key("integrations-acp-content")
        .w_full()
        .gap(16.0)
        .child(permissions_view(s))
        .child(peer_list(s, IntegrationKind::Acp))
        .child(theme::title(t, "Agent sessions"));
    for session in &s.integrations.sessions {
        let id = session.id.clone();
        let stop_id = id.clone();
        let close_id = id.clone();
        let visit = s.integrations.close_visit;
        let expected = s.integrations.close.as_ref().map(|close| close.operation);
        let closing = s
            .integrations
            .close
            .as_ref()
            .is_some_and(|close| close.id == id && close.result.is_none());
        let mut card = col()
            .key(format!("acp-session-{visit}-{id}"))
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .padding(16.0)
            .radius(16.0)
            .fill(t.surface)
            .child(theme::hint(
                t,
                &format!(
                    "{} · {}{}",
                    session.peer,
                    session.id,
                    if session.busy { " · Working" } else { "" }
                ),
            ))
            .child(
                theme::button(
                    t,
                    &format!("acp-select-{id}"),
                    "Use this session",
                    move |s| s.integrations.select_session(id.clone()),
                )
                .disabled(locked),
            );
        card = card
            .child(
                col()
                    .key(format!("acp-close-action-{}", expected.unwrap_or(0)))
                    .w_full()
                    .min_w(0.0)
                    .child(
                        theme::button(
                            t,
                            &format!("acp-close-{close_id}"),
                            if closing {
                                "Closing session…"
                            } else {
                                "Close session"
                            },
                            move |s| close_session(s, close_id.clone(), visit, expected),
                        )
                        .disabled(
                            closing
                                || session.busy
                                || s.integrations.busy.is_some()
                                || s.integrations.confirmation.is_some()
                                || !s.ready(),
                        ),
                    ),
            )
            .child(
                theme::button(
                    t,
                    &format!("acp-stop-{stop_id}"),
                    "Force stop agent",
                    move |s| change_peer(s, Change::StopAcp(stop_id.clone())),
                )
                .disabled(s.integrations.busy.is_some() || !s.ready()),
            );
        body = body.child(card);
    }
    if let Some(close) = &s.integrations.close {
        let (message, error) = match &close.result {
            None => (
                format!(
                    "Waiting for {} to acknowledge session closure. Force stop remains available.",
                    close.peer
                ),
                false,
            ),
            Some(Ok(AcpCloseOutcome::Closed)) => {
                (format!("Closed session for {}.", close.peer), false)
            }
            Some(Ok(AcpCloseOutcome::Refused { reason })) => (
                format!(
                    "The agent {} refused to close its session: {reason}",
                    close.peer
                ),
                true,
            ),
            Some(Err(error)) => (
                format!(
                    "Session closure for {} was not confirmed. {error}",
                    close.peer
                ),
                true,
            ),
        };
        body = body.child(
            col()
                .key("acp-close-receipt")
                .w_full()
                .min_w(0.0)
                .padding(16.0)
                .radius(16.0)
                .fill(t.surface)
                .child(
                    text(message)
                        .key("acp-close-result")
                        .w_full()
                        .min_w(0.0)
                        .wrap_anywhere()
                        .color(if error { t.danger } else { t.muted })
                        .role(if error { "alert" } else { "status" }),
                ),
        );
    }
    let mode_target = s.integrations.session.text.trim().to_owned();
    let mode_visit = s.integrations.close_visit;
    let mode_generation = s.integrations.mode_generation;
    let mode_expected = s
        .integrations
        .mode_change
        .as_ref()
        .map(|change| change.operation);
    let mode_disabled = locked
        || selected_busy
        || s.integrations
            .mode_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
        || !s
            .integrations
            .sessions
            .iter()
            .any(|session| session.id == mode_target);
    let mode_controls = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(theme::field_changed(
            t,
            "acp-mode-id",
            "Mode id",
            &s.integrations.mode_id,
            |s| &mut s.integrations.mode_id,
            |s, _| s.integrations.discard_mode(),
        ))
        .child(
            col()
                .key(format!(
                    "acp-mode-action-{mode_visit}-{mode_generation}-{}",
                    mode_expected.unwrap_or(0)
                ))
                .w_full()
                .min_w(0.0)
                .child(
                    theme::button(t, "acp-set-mode", "Apply mode", move |s| {
                        set_session_mode(
                            s,
                            mode_target.clone(),
                            mode_visit,
                            mode_generation,
                            mode_expected,
                        )
                    })
                    .disabled(mode_disabled),
                ),
        );
    body = body.child(mode_controls);
    if let Some(change) = s
        .integrations
        .mode_change
        .as_ref()
        .filter(|change| change.generation == s.integrations.mode_generation)
    {
        let (message, failed) = match &change.result {
            None => (
                "Waiting for the agent to acknowledge the mode change. Force stop remains available.",
                false,
            ),
            Some(Ok(())) => ("Mode change acknowledged.", false),
            Some(Err(error)) => (*error, true),
        };
        body = body.child(
            col()
                .key(format!("acp-mode-receipt-{}", change.id))
                .w_full()
                .min_w(0.0)
                .padding(16.0)
                .radius(16.0)
                .fill(t.surface)
                .child(
                    text(message)
                        .w_full()
                        .min_w(0.0)
                        .wrap_anywhere()
                        .color(if failed { t.danger } else { t.muted })
                        .role(if failed { "alert" } else { "status" }),
                ),
        );
    }
    let config_target = s.integrations.session.text.trim().to_owned();
    let config_visit = s.integrations.close_visit;
    let config_generation = s.integrations.config_generation;
    let config_expected = s
        .integrations
        .config_change
        .as_ref()
        .map(|change| change.operation);
    let config_disabled = locked
        || selected_busy
        || s.integrations
            .config_change
            .as_ref()
            .is_some_and(|change| change.result.is_none())
        || !s
            .integrations
            .sessions
            .iter()
            .any(|session| session.id == config_target);
    let mut config_section = col()
        .key("acp-config-section")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(theme::field_changed(
            t,
            "acp-config-id",
            "Config id",
            &s.integrations.config_id,
            |s| &mut s.integrations.config_id,
            |s, _| s.integrations.discard_config(),
        ))
        .child(theme::field_changed(
            t,
            "acp-config-value",
            "Config value",
            &s.integrations.config_value,
            |s| &mut s.integrations.config_value,
            |s, _| s.integrations.discard_config(),
        ))
        .child(toggle(
            s,
            "acp-config-boolean",
            "Boolean value",
            s.integrations.config_boolean,
            |s| {
                s.integrations.config_boolean = !s.integrations.config_boolean;
                s.integrations.discard_config();
            },
        ))
        .child(
            col()
                // Session selections/edits advance visit and generation too;
                // bind their lifetime without putting input text in a key.
                .key(format!(
                    "acp-config-action-{config_visit}-{config_generation}-{}",
                    config_expected.unwrap_or(0)
                ))
                .w_full()
                .min_w(0.0)
                .child(
                    theme::button(t, "acp-set-config", "Apply config", move |s| {
                        set_session_config(
                            s,
                            config_target.clone(),
                            config_visit,
                            config_generation,
                            config_expected,
                        )
                    })
                    .disabled(config_disabled),
                ),
        );
    if let Some(change) = s
        .integrations
        .config_change
        .as_ref()
        .filter(|change| change.generation == s.integrations.config_generation)
    {
        let (message, failed) = match &change.result {
            None => (
                "Waiting for the agent to acknowledge the config change. Force stop remains available.",
                false,
            ),
            Some(Ok(())) => ("Config change acknowledged.", false),
            Some(Err(error)) => (*error, true),
        };
        config_section = config_section.child(
            col()
                .key(format!("acp-config-receipt-{}", change.id))
                .w_full()
                .min_w(0.0)
                .padding(16.0)
                .radius(16.0)
                .fill(t.surface)
                .child(
                    text(message)
                        .w_full()
                        .min_w(0.0)
                        .wrap_anywhere()
                        .color(if failed { t.danger } else { t.muted })
                        .role(if failed { "alert" } else { "status" }),
                ),
        );
    }
    body = body.child(config_section);
    body = body
        .child(
            theme::field_changed(
                t,
                "acp-session-id",
                "Session id",
                &s.integrations.session,
                |s| &mut s.integrations.session,
                |s, _| {
                    s.integrations.discard_close();
                    s.integrations.answer = None;
                    s.integrations.status = None;
                },
            )
            .disabled(locked),
        )
        .child(
            theme::area(
                t,
                "acp-prompt-text",
                "Message to this agent",
                &s.integrations.prompt,
                |s| &mut s.integrations.prompt,
            )
            .disabled(locked),
        )
        .child(
            theme::primary(
                t,
                "acp-prompt",
                if s.integrations.draining.is_some() || s.integrations.cancelling {
                    "Waiting for the previous prompt to end…"
                } else if prompting {
                    "Waiting for the agent…"
                } else {
                    "Prompt session"
                },
                prompt_session,
            )
            .disabled(locked || selected_busy),
        );
    if prompting {
        body = body.child(theme::hint(t, "The agent may be waiting for your permission above. Requests remain answerable while a reply is pending.").role("status"))
            .child(theme::button(t, "acp-cancel", if s.integrations.cancelling { "Requesting cancellation…" } else { "Cancel current prompt" }, cancel_prompt).disabled(s.integrations.cancelling));
    }
    if let Some((session, answer)) = &s.integrations.answer
        && s.integrations.session.text.trim() == session
    {
        body = body.child(text(answer).key("acp-answer").color(t.text).wrap_anywhere());
    }
    body
}

fn tools_view(s: &State, browser: &ToolBrowser) -> El {
    let t = &s.theme;
    let locked = s.integrations.busy.is_some();
    let mut body = col().key("integration-tools").w_full().gap(16.0)
        .child(theme::button(t, "mcp-tools-back", "Back to servers", |s| s.integrations.tools = None).disabled(locked))
        .child(theme::title(t, &format!("{} tools", browser.peer)))
        .child(theme::hint(t, "Discovery lists tools only. Nothing runs until you select a tool, provide arguments and confirm."));
    if browser.loading {
        body = body.child(theme::hint(t, "Reading available tools…").role("status"));
    }
    if browser.tools.is_empty() && !browser.loading && browser.error.is_none() {
        body = body.child(theme::hint(t, "This server didn’t advertise any tools."));
    }
    for (index, tool) in browser
        .tools
        .iter()
        .enumerate()
        .filter(|(_, tool)| !tool.name.trim().is_empty())
    {
        let name = tool.name.clone();
        body = body.child(
            col()
                .w_full()
                .gap(8.0)
                .child(
                    theme::button(t, &format!("mcp-tool-{index}"), &tool.name, move |s| {
                        if let Some(browser) = s.integrations.tools.as_mut() {
                            browser.selected = Some(name.clone());
                            browser.arguments = TextEdit::new("{}").secure();
                            browser.result = None;
                            browser.error = None;
                        }
                    })
                    .disabled(locked),
                )
                .child(theme::hint(t, &tool.description)),
        );
    }
    if let Some(tool) = &browser.selected {
        body = body
            .child(theme::hint(t, &format!("Selected tool: {tool}")))
            .child(private_field(
                s,
                "mcp-tool-arguments",
                "Tool arguments (JSON object, concealed)",
                &browser.arguments,
                |s| &mut s.integrations.tools.as_mut().unwrap().arguments,
                true,
            ))
            .child(
                theme::primary(
                    t,
                    "mcp-tool-run",
                    if locked {
                        "Running tool…"
                    } else {
                        "Review and run…"
                    },
                    prepare_tool,
                )
                .disabled(locked),
            );
    }
    if let Some(result) = &browser.result {
        let result_body = if result.text.is_empty() {
            text(format!("{} content item(s)", result.content_items))
        } else {
            text(&result.text)
        };
        body = body
            .child(
                theme::hint(
                    t,
                    if result.is_error {
                        "The tool reported an error."
                    } else {
                        "Tool result"
                    },
                )
                .role(if result.is_error { "alert" } else { "status" }),
            )
            .child(
                result_body
                    .key("mcp-tool-result")
                    .color(t.text)
                    .wrap_anywhere(),
            );
    }
    if let Some(error) = browser.error {
        body = body.child(text(error).color(t.danger).role("alert").wrap());
    }
    body
}

fn discord_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(theme::title(t, "Discord"));
    if s.integrations
        .discord_status
        .as_ref()
        .is_some_and(|status| !status.available)
    {
        body = body.child(theme::hint(t, "Discord messaging and voice are not available in this app. These preferences are stored locally; saving does not sign in or connect.")
            .key("discord-unavailable"));
    }
    let ui = &s.integrations;
    let locked = ui.busy.is_some() || !s.interactive();
    if discord_failed(s) {
        body = body.child(theme::hint(
            t,
            "Retry or discard the unsaved changes to switch integration tabs.",
        ));
    }
    if ui.discord_read_failed {
        let message = if ui.discord_save == DiscordSave::Committed {
            "Your changes were written, but the saved preferences couldn’t be read. Retry reading them."
        } else {
            "Couldn’t read Discord preferences. Retry before saving changes."
        };
        body = body
            .child(
                text(message)
                    .key("discord-read-error")
                    .color(t.danger)
                    .role("alert")
                    .wrap(),
            )
            .child(
                theme::button(
                    t,
                    "discord-retry",
                    "Retry reading preferences",
                    manual_refresh,
                )
                .disabled(locked || ui.loading),
            );
    } else if ui.discord_save == DiscordSave::Committed {
        body = body.child(
            theme::hint(t, "Reading saved preferences…")
                .key("discord-saving")
                .role("status"),
        );
    }
    let Some(form) = &ui.discord else {
        return body;
    };
    if !ui.discord_read_failed {
        body = body.child(theme::hint(
            t,
            if form.base.has_token {
                "Bot token configured."
            } else {
                "No bot token configured."
            },
        ));
    }
    body = body
        .child(
            theme::field_changed(
                t,
                "discord-owner-name",
                "Owner username",
                &form.owner,
                |s| &mut s.integrations.discord.as_mut().unwrap().owner,
                |s, _| discord_changed(s),
            )
            .disabled(locked),
        )
        .child(
            theme::field_changed(
                t,
                "discord-owner-id",
                "Owner user id",
                &form.owner_id,
                |s| &mut s.integrations.discord.as_mut().unwrap().owner_id,
                |s, _| discord_changed(s),
            )
            .disabled(locked),
        )
        .child(private_field(
            s,
            "discord-token",
            "Bot token (write-only)",
            &form.token,
            |s| &mut s.integrations.discord.as_mut().unwrap().token,
            false,
        ));
    if form.needs_token_choice() && !locked {
        body = body
            .child(
                theme::hint(t, "The token change wasn’t applied. Enter it again or choose what to do with the saved token.")
                    .key("discord-token-choice")
                    .role("alert"),
            )
            .child(theme::button(t, "discord-keep-token", "Leave token unchanged", |s| {
                if let Some(form) = &mut s.integrations.discord {
                    form.retry_token = false;
                    discord_changed(s);
                }
            }));
    } else {
        body = body.child(theme::hint(t, "Leave the token blank to keep it. Tokens are never displayed or returned by the settings service."));
    }
    let revision = ui.discord_revision;
    let mut switches = col().w_full().gap(8.0);
    for (key, label, checked) in [
        (
            "discord-clear-token",
            "Forget saved bot token",
            form.clear_token,
        ),
        (
            "discord-enabled",
            "Enabled preference (does not connect)",
            form.value.enabled,
        ),
        (
            "discord-vision",
            "Image processing preference",
            form.value.vision_enabled,
        ),
        (
            "discord-dms",
            "Direct message preference",
            form.value.dms_enabled,
        ),
    ] {
        let blocked = key == "discord-clear-token"
            && (!form.base.has_token || !form.token.text.is_empty() || ui.discord_read_failed);
        let label = format!("{label}: {}", if checked { "On" } else { "Off" });
        switches = switches.child(
            toggle(s, key, &label, checked, move |s| {
                if s.integrations.discord_revision != revision || s.integrations.busy.is_some() {
                    return;
                }
                if let Some(form) = &mut s.integrations.discord {
                    match key {
                        "discord-clear-token" => form.clear_token = !checked,
                        "discord-enabled" => form.value.enabled = !checked,
                        "discord-vision" => form.value.vision_enabled = !checked,
                        _ => form.value.dms_enabled = !checked,
                    }
                    discord_changed(s);
                }
            })
            .disabled(locked || blocked),
        );
    }
    body = body.child(switches.key(format!("discord-options-{revision}")));
    for (label, key, values, current) in [
        (
            "Execution preference (saved locally only; does not connect)",
            "execution",
            DiscordEdit::EXECUTION_MODES,
            form.value.execution_mode.as_str(),
        ),
        (
            "Message handling",
            "chat",
            DiscordEdit::CHAT_MODES,
            form.value.chat_mode.as_str(),
        ),
        (
            "Voice handling",
            "voice",
            DiscordEdit::VOICE_MODES,
            form.value.voice_mode.as_str(),
        ),
        (
            "Voice calls",
            "call",
            DiscordEdit::VOICE_CALLS,
            form.value.voice_call.as_str(),
        ),
    ] {
        let mut choices = col().w_full().gap(8.0).child(theme::hint(t, label));
        if !values.contains(&current) {
            choices = choices.child(
                text("Unsupported saved choice. Select a replacement before saving.")
                    .key(format!("discord-{key}-invalid"))
                    .color(t.danger)
                    .role("alert")
                    .wrap(),
            );
        }
        for &value in values {
            choices = choices.child(
                theme::button(t, &format!("discord-{key}-{value}"), value, move |s| {
                    if let Some(form) = s.integrations.discord.as_mut() {
                        match key {
                            "execution" => form.value.execution_mode = value.to_owned(),
                            "chat" => form.value.chat_mode = value.to_owned(),
                            "voice" => form.value.voice_mode = value.to_owned(),
                            _ => form.value.voice_call = value.to_owned(),
                        }
                    }
                    discord_changed(s);
                })
                .role("radio")
                .checked(current == value)
                .border(2.0, if current == value { t.accent } else { t.border })
                .disabled(locked),
            );
        }
        body = body.child(choices);
    }
    let mut actions = col()
        .key(format!("discord-actions-{revision}"))
        .w_full()
        .gap(8.0);
    if !locked && (form.dirty() || discord_failed(s)) {
        actions = actions
            .child(theme::hint(t, "Unsaved changes").key("discord-dirty"))
            .child(theme::button(
                t,
                "discord-discard",
                "Discard edits",
                discard_discord,
            ));
    }
    actions = actions.child(
        theme::primary(
            t,
            "discord-save",
            if committing(s) {
                "Saving…"
            } else if discord_failed(s) {
                "Retry saving preferences"
            } else {
                "Save Discord preferences"
            },
            save_discord,
        )
        .disabled(locked || ui.discord_read_failed || !form.can_save()),
    );
    body = body.child(actions);
    match ui.discord_save {
        DiscordSave::Saving => body.child(
            theme::hint(t, "Saving preferences…")
                .key("discord-saving")
                .role("status"),
        ),
        DiscordSave::Saved => body.child(
            theme::hint(t, "Discord settings saved.")
                .key("discord-saved")
                .role("status"),
        ),
        DiscordSave::Failed(message) => body.child(
            text(message)
                .key("discord-save-error")
                .color(t.danger)
                .role("alert")
                .wrap(),
        ),
        DiscordSave::Idle | DiscordSave::Committed => body,
    }
}

pub(crate) fn back(s: &mut State, tx: &mut rune::Tx) -> bool {
    let Some(confirmation) = s.integrations.confirmation.take() else {
        return false;
    };
    let focus = review_focus(&confirmation);
    tx.return_focus(focus, tx.focus_visible());
    true
}

fn review_focus(confirmation: &Confirmation) -> String {
    match confirmation {
        Confirmation::Test(name, _) => format!("mcp-test-{name}"),
        Confirmation::Start(kind, name) => format!(
            "{}-start-{name}",
            if *kind == IntegrationKind::Mcp {
                "mcp"
            } else {
                "acp"
            }
        ),
        Confirmation::Remove(kind, name) => format!(
            "{}-remove-{name}",
            if *kind == IntegrationKind::Mcp {
                "mcp"
            } else {
                "acp"
            }
        ),
        Confirmation::Call { .. } => "mcp-tool-run".into(),
    }
}

fn confirmation_view(s: &State, confirmation: &Confirmation, height: f32) -> El {
    let t = &s.theme;
    let review = s.integrations.confirmation_serial;
    let focus = review_focus(confirmation);
    let (title, detail, action) = match confirmation {
        Confirmation::Test(name, _) => (
            "Test this connection?",
            format!(
                "Test {name} using its saved external program or service and stored credentials? This performs one initialize and tool-list request, then closes the temporary connection. It does not keep the server started, admit discovered tools, or grant tool-call permission. HTTP cancellation waits for the current bounded request to finish. Only continue if you trust this peer."
            ),
            "Test connection",
        ),
        Confirmation::Start(_, name) => (
            "Start this integration?",
            format!(
                "Starting {name} may run a saved external program or contact its configured service with stored credentials. Only continue if you trust it. This approval applies to this start only."
            ),
            "Start integration",
        ),
        Confirmation::Remove(_, name) => (
            "Remove this integration?",
            format!("Remove the saved settings for {name}? This cannot be undone."),
            "Remove integration",
        ),
        Confirmation::Call { peer, tool, .. } => (
            "Run this tool?",
            format!(
                "Run {tool} on {peer} with the arguments you just entered? The tool can change files or contact services. Cancel if you don’t trust it."
            ),
            "Run tool",
        ),
    };
    let dialog = col()
        .key("integration-confirmation")
        .role("dialog")
        .label(title)
        .w_full()
        .max_w(440.0)
        .max_h((height - 32.0).max(48.0))
        .padding(24.0)
        .gap(16.0)
        .radius(24.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_unmount(move |s: &mut State, tx| {
            if s.integrations.confirmation_serial == review && s.integrations.confirmation.is_none()
            {
                tx.return_focus(focus.clone(), tx.focus_visible());
            }
        })
        .modal_tx(true, |s: &mut State, _| s.integrations.confirmation = None)
        .on_escape(|s: &mut State, _| s.integrations.confirmation = None)
        .child(theme::title(t, title))
        .child(theme::hint(t, &detail))
        .child(
            theme::button(t, "integration-confirm-cancel", "Cancel", |s| {
                s.integrations.confirmation = None
            })
            .min_h(48.0)
            .min_w(48.0),
        )
        .child(
            theme::primary(t, "integration-confirm-accept", action, move |s| {
                confirm(s, review)
            })
            .min_h(48.0)
            .min_w(48.0),
        );
    el().key(format!("integration-review-{review}"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(16.0)
        .center()
        .fill(rune::Color::BLACK.alpha(0.35))
        .child(dialog)
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    if s.integrations.ephemeral() {
        let next = cx.unix_ms() + 500;
        cx.wake_at_unix(next);
    }
    let t = &s.theme;
    let locked = s.integrations.busy.is_some();
    let mut body = col().w_full().gap(16.0).child(
        row()
            .min_h(44.0)
            .gap(16.0)
            .center_y()
            .child(theme::back(t).disabled(locked && !committing(s)))
            .child(theme::title(t, "Integrations")),
    );
    if let Some(form) = &s.integrations.editor {
        body = body.child(form_view(s, form));
    } else if let Some(browser) = &s.integrations.tools {
        body = body.child(tools_view(s, browser));
    } else {
        body = body
            .child(
                theme::button(t, "integrations-mcp", "MCP tools", |s| {
                    select_page(s, Page::Mcp)
                })
                .role("tab")
                .selected(s.integrations.page == Page::Mcp)
                .disabled(locked || discord_failed(s)),
            )
            .child(
                theme::button(
                    t,
                    "integrations-acp",
                    if s.integrations.permissions.rows.is_empty() {
                        "ACP agents"
                    } else {
                        "ACP agents · Approval needed"
                    },
                    |s| select_page(s, Page::Acp),
                )
                .role("tab")
                .selected(s.integrations.page == Page::Acp)
                .disabled(locked || discord_failed(s)),
            )
            .child(
                theme::button(t, "integrations-discord", "Discord preferences", |s| {
                    select_page(s, Page::Discord)
                })
                .role("tab")
                .selected(s.integrations.page == Page::Discord)
                .disabled(locked),
            )
            .child(
                theme::button(
                    t,
                    "integrations-refresh",
                    "Refresh saved state",
                    manual_refresh,
                )
                .disabled(locked || s.integrations.loading || !s.ready()),
            );
        if s.integrations.loading {
            body = body.child(
                theme::hint(t, "Reading saved integration settings…")
                    .key("integrations-loading")
                    .role("status"),
            );
        }
        body = body.child(match s.integrations.page {
            Page::Mcp => col()
                .w_full()
                .gap(24.0)
                .child(peer_list(s, IntegrationKind::Mcp))
                .child(registry_view(s)),
            Page::Acp => acp_view(s),
            Page::Discord => discord_view(s),
        });
    }
    if let Some(error) = s.integrations.error {
        body = body.child(
            text(error)
                .key("integration-error")
                .font(TextStyle::new(14.0, 400.0))
                .color(t.danger)
                .wrap()
                .role("alert"),
        );
    }
    if let Some(status) = s.integrations.status {
        body = body.child(theme::hint(t, status).role("status"));
    }
    let mut root = col()
        .key("integrations-page")
        .on_unmount(|s: &mut State, _| {
            leave(s);
            s.integrations.test = None;
            s.integrations.confirmation = None;
        })
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.bg)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(16.0)
                .key("integrations-scroll")
                .scroll(ScrollSpec::default())
                .child(body),
        );
    if let Some(confirmation) = &s.integrations.confirmation {
        root = root.child(confirmation_view(s, confirmation, cx.window_size().1));
    }
    root
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;

    fn permission(id: &str, single_use: bool) -> PermissionView {
        PermissionView {
            id: id.into(),
            session_id: "session-a".into(),
            tool: "edit_file".into(),
            can_allow_once: single_use,
        }
    }

    #[test]
    fn repeated_permission_snapshots_preserve_one_independently_busy_card_per_request() {
        let mut queue = PermissionQueue::default();
        queue.replace(vec![permission("ordinary-request", true)]);
        queue.replace(Vec::new());
        assert!(queue.rows.is_empty());
        queue.replace(vec![
            permission("request-a", true),
            permission("request-a", true),
            permission("request-b", true),
            permission("", true),
        ]);
        assert_eq!(queue.rows.len(), 2);
        let first = queue
            .begin("request-a", PermissionDecision::Reject)
            .unwrap();
        assert!(
            queue
                .begin("request-a", PermissionDecision::AllowOnce)
                .is_none()
        );
        queue.replace(vec![
            permission("request-a", true),
            permission("request-b", true),
        ]);
        assert!(
            queue
                .begin("request-a", PermissionDecision::Reject)
                .is_none()
        );
        let second = queue
            .begin("request-b", PermissionDecision::AllowOnce)
            .unwrap();
        assert!(matches!(second.decision, PermissionDecision::AllowOnce));
        queue.finish(second, Ok(()));
        assert_eq!(queue.rows[0].permission.id, "request-a");
        queue.finish(first, Err(IntegrationError::Failed));
        assert_eq!(queue.rows.len(), 1);
        assert!(queue.rows[0].error.is_some());
        assert!(queue.rows[0].busy.is_none());
        assert!(
            queue
                .begin("request-a", PermissionDecision::Reject)
                .is_some()
        );
    }

    #[test]
    fn permission_without_single_use_approval_cannot_be_allowed_but_can_be_rejected() {
        let mut queue = PermissionQueue::default();
        queue.replace(vec![permission("always-only", false)]);
        assert!(
            queue
                .begin("always-only", PermissionDecision::AllowOnce)
                .is_none()
        );
        let answer = queue
            .begin("always-only", PermissionDecision::Reject)
            .unwrap();
        assert!(matches!(answer.decision, PermissionDecision::Reject));
        queue.finish(answer, Ok(()));
        assert!(queue.rows.is_empty());
        assert_eq!(queue.notice, Some("Request rejected."));
    }

    #[test]
    fn expired_permission_is_removed_with_explanation_without_affecting_the_next_request() {
        let mut queue = PermissionQueue::default();
        queue.replace(vec![permission("expired", true), permission("next", true)]);
        let expired = queue
            .begin("expired", PermissionDecision::AllowOnce)
            .unwrap();
        queue.finish(expired, Err(IntegrationError::Expired));
        assert_eq!(
            queue.notice,
            Some("That request was already answered or timed out.")
        );
        assert_eq!(queue.rows.len(), 1);
        assert_eq!(queue.rows[0].permission.id, "next");
        let next = queue.begin("next", PermissionDecision::AllowOnce).unwrap();
        queue.finish(next, Ok(()));
        assert!(queue.rows.is_empty());
        assert_eq!(queue.notice, Some("Request allowed once."));
    }

    #[test]
    fn rejecting_one_permission_does_not_disable_a_second_queued_approval() {
        let mut queue = PermissionQueue::default();
        queue.replace(vec![permission("first", true), permission("second", true)]);
        let first = queue.begin("first", PermissionDecision::Reject).unwrap();
        queue.finish(first, Ok(()));
        assert_eq!(queue.rows.len(), 1);
        let second = queue
            .begin("second", PermissionDecision::AllowOnce)
            .unwrap();
        assert_eq!(second.id, "second");
        queue.finish(second, Ok(()));
        assert!(queue.rows.is_empty());
    }

    #[test]
    fn permission_in_flight_keeps_its_card_until_expiry_result_even_after_leaving_the_service_queue()
     {
        let mut queue = PermissionQueue::default();
        queue.replace(vec![permission("being-answered", true)]);
        let answer = queue
            .begin("being-answered", PermissionDecision::AllowOnce)
            .unwrap();
        queue.replace(Vec::new());
        assert_eq!(queue.rows.len(), 1);
        assert!(queue.rows[0].busy.is_some());
        queue.finish(answer, Err(IntegrationError::Expired));
        assert!(queue.rows.is_empty());
        assert_eq!(
            queue.notice,
            Some("That request was already answered or timed out.")
        );
    }

    fn discord_until(rt: &mut rune::Runtime<State>, ready: impl Fn(&rune::Runtime<State>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready(rt) {
            assert!(Instant::now() < deadline, "Discord action did not settle");
            std::thread::yield_now();
            rt.frame(1. / 60.);
        }
    }

    fn discord_fixture() -> (
        tempfile::TempDir,
        rusqlite::Connection,
        rune::Runtime<State>,
    ) {
        use anima_runtime::{ProfilePaths, Runtime};
        use rune::Env;

        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let profile = Runtime::open(paths.clone()).unwrap();
        let handle = profile.handle();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        executor.block_on(handle.skip_onboarding()).unwrap();
        executor
            .block_on(handle.save_discord(DiscordEdit {
                token: SecretUpdate::Set("old-test-token".into()),
                ..Default::default()
            }))
            .unwrap();
        let size = (960., 2200.);
        let mut rt = crate::test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        rt.frame(0.);
        discord_until(&mut rt, |rt| rt.state.integrations.mcp_loaded);
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        (dir, db, rt)
    }

    #[test]
    fn selecting_discord_reads_the_current_preferences_without_a_prefetched_form() {
        let (_dir, db, mut rt) = discord_fixture();
        let ui = &rt.state.integrations;
        assert!(ui.discord.is_none() && ui.discord_status.is_none() && !ui.discord_read_failed);
        assert!(rt.find("integrations-discord").is_some());
        assert!(rt.find("discord-token").is_none() && rt.find("discord-save").is_none());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Bot token configured.")
        );
        // No change event: opening the tab must read the row as it is now,
        // rather than serve a projection retained from opening Integrations.
        db.execute_batch(
            "UPDATE settings SET value=json_set(value, '$.ownerUsername', json('false'))
             WHERE key='settings/discord';",
        )
        .unwrap();
        rt.click("integrations-discord");
        discord_until(&mut rt, |rt| rt.find("discord-read-error").is_some());
        assert!(rt.find("discord-save").is_none() && rt.find("discord-token").is_none());
        db.execute_batch(
            "UPDATE settings SET value=json_set(value, '$.ownerUsername', 'repaired owner')
             WHERE key='settings/discord';",
        )
        .unwrap();
        rt.click("discord-retry");
        discord_until(&mut rt, |rt| rt.state.integrations.discord_ready());
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("repaired owner") && tree.contains("Bot token configured."));
        assert!(!tree.contains("old-test-token"));
        assert!(rt.find("discord-read-error").is_none() && rt.find("discord-save").is_some());
    }

    #[test]
    fn theme_change_keeps_the_unsaved_discord_mode_and_private_draft() {
        use anima_core::settings::ThemeSettings;
        use rune::{Key, KeyEvent};

        let (_dir, db, mut rt) = discord_fixture();
        let handle = rt.state.runtime_handle().unwrap();
        rt.click("integrations-discord");
        discord_until(&mut rt, |rt| rt.state.integrations.discord_ready());
        rt.click("discord-chat-steer");
        rt.update(|_, tx| tx.focus("discord-token", true));
        rt.frame(1. / 60.);
        rt.key(KeyEvent::from(Key::Text("MT-LOCAL-DRAFT".into())));
        rt.frame(1. / 60.);
        let generation = rt.state.integrations.load_generation;
        let dark = rt.state.theme_settings.dark;
        rt.state
            .executor
            .block_on(handle.update::<ThemeSettings>(move |theme| theme.dark = !dark))
            .unwrap();
        discord_until(&mut rt, |rt| rt.state.theme_settings.dark != dark);
        assert_eq!(rt.state.integrations.load_generation, generation);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Bot token configured."));
        assert!(!tree.contains("MT-LOCAL-DRAFT") && !tree.contains("old-test-token"));
        assert!(rt.find("discord-dirty").is_some());
        rt.click("discord-save");
        discord_until(&mut rt, |rt| rt.find("discord-saved").is_some());
        let saved = rt
            .state
            .executor
            .block_on(handle.discord_settings())
            .unwrap();
        assert_eq!(saved.chat_mode, "steer");
        // Check the synthetic credential only in the isolated fixture; the
        // editor and its accessibility tree never receive the stored value.
        let kept: bool = db
            .query_row(
                "SELECT json_extract(value, '$.token') = ?1 FROM settings WHERE key='settings/discord'",
                ["MT-LOCAL-DRAFT"],
                |row| row.get(0),
            )
            .unwrap();
        assert!(kept);
    }

    #[test]
    fn blank_or_masked_write_only_fields_preserve_credentials_and_retire_the_edit_model() {
        for value in ["", " ", "   ", "\t", "\n", " \t\n ", "  \t \n", "********"] {
            let mut draft = TextEdit::new(value).secure();
            assert!(matches!(take_secret(&mut draft, false), SecretUpdate::Keep));
            assert!(draft.text.is_empty());
        }
        let mut draft = TextEdit::new("new-private-value").secure();
        assert!(
            matches!(take_secret(&mut draft, false), SecretUpdate::Set(value) if value == "new-private-value")
        );
        assert!(draft.text.is_empty());
        let mut draft = TextEdit::new("discarded-private-value").secure();
        assert!(matches!(take_secret(&mut draft, true), SecretUpdate::Clear));
        assert!(draft.text.is_empty());
    }

    #[test]
    fn stale_permission_card_cannot_grant_unsupported_access_and_expiry_is_visible_in_the_real_view()
     {
        use rune::Env;
        use rune::rune_json::Value;

        fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
            if tree.get("key").and_then(Value::as_str) == Some(key) {
                return Some(tree);
            }
            tree.get("children")?
                .as_array()?
                .iter()
                .find_map(|child| node(child, key))
        }
        fn disabled(node: &Value) -> bool {
            node.get("states")
                .and_then(Value::as_array)
                .is_some_and(|states| {
                    states
                        .iter()
                        .any(|state| state.as_str() == Some("disabled"))
                })
        }

        let size = (960.0, 1800.0);
        let mut rt = crate::test_app("integrations", size)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.state.runtime_handle().is_none() || rt.state.integrations.loading {
            assert!(Instant::now() < deadline, "local profile did not open");
            std::thread::yield_now();
            rt.frame(1.0 / 60.0);
        }
        rt.update(|s, _| {
            s.integrations.page = Page::Acp;
            s.integrations
                .permissions
                .replace(vec![permission("stale", false)]);
            s.integrations.poll_due = Instant::now() + Duration::from_secs(60);
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json();
        assert!(disabled(node(&tree, "permission-allow-stale").unwrap()));
        assert!(!disabled(node(&tree, "permission-reject-stale").unwrap()));
        assert!(tree.to_string().contains("No one-time approval offered"));
        rt.click("permission-allow-stale");
        assert!(node(&rt.accessibility_json(), "permission-stale").is_some());
        rt.click("permission-reject-stale");
        while node(&rt.accessibility_json(), "permission-stale").is_some() {
            assert!(
                Instant::now() < deadline,
                "expired permission answer did not settle"
            );
            std::thread::yield_now();
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("already answered or timed out")
        );
    }

    #[test]
    fn stale_permission_allow_once_removes_card_and_renders_exact_notice_on_desktop_and_phone() {
        use anima_runtime::{ProfilePaths, Runtime as Profile};
        use rune::Env;
        use rune::rune_json::Value;

        const DT: f64 = 1.0 / 60.0;
        const CARD: &str = "permission-tc48-stale";
        const ALLOW: &str = "permission-allow-tc48-stale";
        const REJECT: &str = "permission-reject-tc48-stale";
        const NOTICE: &str = "That request was already answered or timed out.";

        fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
            if tree.get("key").and_then(Value::as_str) == Some(key) {
                return Some(tree);
            }
            tree.get("children")?
                .as_array()?
                .iter()
                .find_map(|child| node(child, key))
        }

        fn until(rt: &mut rune::Runtime<State>, ready: impl Fn(&rune::Runtime<State>) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !ready(rt) {
                assert!(
                    Instant::now() < deadline,
                    "stale permission action did not settle"
                );
                std::thread::yield_now();
                rt.frame(DT);
            }
        }

        fn reveal(rt: &mut rune::Runtime<State>, key: &str) {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            rt.settle_all();
            rt.frame(0.0);
        }

        fn visible_subject(
            rt: &rune::Runtime<State>,
            key: &str,
            expected: &str,
            size: (f32, f32),
            action: bool,
        ) {
            let elements = rt.elements();
            let (index, subject) = elements
                .iter()
                .enumerate()
                .find(|(_, element)| {
                    !element.exiting && !element.flying && element.key.as_deref() == Some(key)
                })
                .unwrap();
            assert!((subject.scale - 1.0).abs() < 0.001);
            if action {
                assert!(!subject.disabled);
                assert!(subject.visible[2] >= 48.0 && subject.visible[3] >= 48.0);
            }
            for (visible, raw) in subject.visible.into_iter().zip(subject.rect) {
                assert!((visible - raw).abs() < 0.5, "{key} is ancestor-clipped");
            }
            let [x, y, width, height] = subject.visible;
            assert!(x >= 0.0 && y >= 0.0);
            assert!(x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
            let text = elements
                .iter()
                .find(|element| {
                    !element.exiting
                        && !element.flying
                        && element.text.as_deref() == Some(expected)
                        && (element.key.as_deref() == Some(key)
                            || std::iter::successors(element.parent, |parent| {
                                elements[*parent].parent
                            })
                            .any(|parent| parent == index))
                })
                .unwrap();
            assert_eq!(text.text.as_deref(), Some(expected));
            assert!((text.scale - 1.0).abs() < 0.001 && !text.text_cut && !text.truncate);
            let [width, height] = text.text_size.unwrap();
            assert!(width > 0.0 && height > 0.0);
            let font_size = text.text_style.as_ref().unwrap().size;
            assert!(font_size.is_finite() && font_size > 0.0);
            let [x, y, visible_width, visible_height] = text.visible;
            assert!(x >= 0.0 && y >= 0.0);
            assert!(x + visible_width <= size.0 + 0.5 && y + visible_height <= size.1 + 0.5);
            let left = text.rect[0] + text.inset[0];
            let top = text.rect[1] + text.inset[1];
            assert!(left >= x - 0.5 && top >= y - 0.5);
            assert!(left + width <= x + visible_width + 0.5);
            assert!(top + height <= y + visible_height + 0.5);
        }

        fn capture(rt: &mut rune::Runtime<State>, name: &str) {
            let Some(directory) = std::env::var_os("ANIMA_TC48_CAPTURE_DIR") else {
                return;
            };
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory).unwrap();
            let frame_time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            let mut tree: serde_json::Value = serde_json::from_str(
                &rune::tooling::tree_json_core(rt.core(), frame_time).to_string(),
            )
            .unwrap();
            let pixels = rt.capture_subtree_pixels("integrations-page").unwrap();
            let (width, height) = pixels
                .with_rgba(|width, height, bytes| {
                    image::save_buffer(
                        directory.join(format!("{name}.png")),
                        bytes,
                        width,
                        height,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                    (width, height)
                })
                .expect("stale permission capture must be CPU readable");
            // Keep Rune's actual viewport, scale, animating and warnings metadata.
            tree["capture_pixels"] = serde_json::json!([width, height]);
            std::fs::write(directory.join(format!("{name}.json")), tree.to_string()).unwrap();
        }

        for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
            let root = tempfile::tempdir().unwrap();
            let paths = ProfilePaths::preview(root.path()).unwrap();
            let profile = Profile::open(paths.clone()).unwrap();
            let handle = profile.handle();
            let executor = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            executor.block_on(handle.skip_onboarding()).unwrap();
            executor
                .block_on(
                    handle.update::<anima_core::settings::GeneralSettings>(|general| {
                        general.disable_transitions = true;
                    }),
                )
                .unwrap();
            let mut rt = crate::test_app_with_runtime("integrations", size, profile)
                .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
            rt.frame(0.0);
            until(&mut rt, |rt| {
                rt.state.runtime_handle().is_some()
                    && rt.state.integrations.mcp_loaded
                    && !rt.state.integrations.loading
            });
            reveal(&mut rt, "integrations-acp");
            rt.click("integrations-acp");
            until(&mut rt, |rt| {
                rt.state.integrations.page == Page::Acp
                    && rt.state.integrations.acp_loaded
                    && !rt.state.integrations.loading
                    && !rt.state.integrations.permission_polling
            });
            assert!(rt.reduced_motion());
            assert!(
                executor
                    .block_on(handle.acp_permissions())
                    .unwrap()
                    .is_empty()
            );
            assert!(executor.block_on(handle.acp_sessions()).unwrap().is_empty());
            rt.update(|s, _| {
                assert!(s.integrations.permissions.rows.is_empty());
                // Only the view retains this stale snapshot; the runtime has no request.
                s.integrations
                    .permissions
                    .replace(vec![permission("tc48-stale", true)]);
                s.integrations.poll_due = Instant::now() + Duration::from_secs(60);
            });
            rt.frame(DT);
            reveal(&mut rt, CARD);
            let tree = rt.accessibility_json();
            let card = node(&tree, CARD).unwrap();
            assert!(node(card, ALLOW).is_some() && node(card, REJECT).is_some());
            assert!(node(&tree, "permission-notice").is_none());
            visible_subject(&rt, CARD, "Session session-a · edit_file", size, false);
            visible_subject(&rt, ALLOW, "Allow once", size, true);
            visible_subject(&rt, REJECT, "Reject", size, true);
            capture(&mut rt, &format!("tc48-{label}-stale-permission-pending"));

            rt.click(ALLOW);
            until(&mut rt, |rt| {
                let tree = rt.accessibility_json();
                node(&tree, CARD).is_none() && node(&tree, "permission-notice").is_some()
            });
            reveal(&mut rt, "permission-notice");
            let tree = rt.accessibility_json();
            let rendered = rt.elements();
            for key in [CARD, ALLOW, REJECT] {
                assert!(node(&tree, key).is_none());
                assert!(!rendered.iter().any(|element| {
                    !element.exiting && !element.flying && element.key.as_deref() == Some(key)
                }));
            }
            visible_subject(&rt, "permission-notice", NOTICE, size, false);
            let visible = tree.to_string();
            for wrong in [
                "Request allowed once.",
                "Your answer couldn’t be delivered. The request is still here; try again.",
            ] {
                assert!(!visible.contains(wrong));
                assert!(!rendered.iter().any(|element| {
                    !element.exiting && !element.flying && element.text.as_deref() == Some(wrong)
                }));
            }
            assert!(
                executor
                    .block_on(handle.acp_permissions())
                    .unwrap()
                    .is_empty()
            );
            assert!(executor.block_on(handle.acp_sessions()).unwrap().is_empty());
            capture(&mut rt, &format!("tc48-{label}-stale-permission-expired"));

            let ownership = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(paths.data.join("anima.lock"))
                .unwrap();
            assert!(matches!(
                ownership.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            drop(handle);
            rt.request_quit(rune::QuitReason::User);
            until(&mut rt, |rt| {
                assert!(
                    rt.find("retry-close").is_none(),
                    "permission test could not shut down"
                );
                if rt.state.runtime_handle().is_some() {
                    return false;
                }
                match ownership.try_lock() {
                    Ok(()) => true,
                    Err(std::fs::TryLockError::WouldBlock) => false,
                    Err(error) => {
                        panic!("permission test could not observe profile release: {error:?}")
                    }
                }
            });
            drop(ownership);
            let reopened =
                Profile::open(paths).expect("permission test retained profile ownership");
            drop(rt);
            assert!(
                executor
                    .block_on(reopened.handle().acp_permissions())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                executor
                    .block_on(reopened.handle().acp_sessions())
                    .unwrap()
                    .is_empty()
            );
            executor.block_on(reopened.shutdown()).unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failed_permission_delivery_survives_fresh_poll_and_same_id_retry_expires_on_desktop_and_phone()
     {
        failed_permission_delivery_exercise(PermissionDeliveryFailure::ClosedStdinAllowOnce);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejected_permission_write_timeout_retains_local_card_after_retirement_on_desktop_and_phone()
    {
        failed_permission_delivery_exercise(PermissionDeliveryFailure::UnreadStdinReject);
    }

    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy)]
    enum PermissionDeliveryFailure {
        ClosedStdinAllowOnce,
        UnreadStdinReject,
    }

    #[cfg(target_os = "linux")]
    fn failed_permission_delivery_exercise(case: PermissionDeliveryFailure) {
        use anima_runtime::{ProfilePaths, Runtime as Profile};
        use rune::Env;
        use rune::rune_json::Value;
        use std::future::Future;
        use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
        use std::path::Path;

        let (peer, private_detail, private_env, capture_env, capture_prefix) = match case {
            PermissionDeliveryFailure::ClosedStdinAllowOnce => (
                "tc49-delivery-fixture",
                "TC49_PRIVATE_AGENT_DETAIL",
                "ANIMA_TC49_PRIVATE",
                "ANIMA_TC49_CAPTURE_DIR",
                "tc49",
            ),
            PermissionDeliveryFailure::UnreadStdinReject => (
                "tc52-timeout-fixture",
                "TC52_PRIVATE_AGENT_DETAIL",
                "ANIMA_TC52_PRIVATE",
                "ANIMA_TC52_CAPTURE_DIR",
                "tc52",
            ),
        };
        let timeout_case = matches!(case, PermissionDeliveryFailure::UnreadStdinReject);
        let fixture_mode = if timeout_case {
            "unread-stdin"
        } else {
            "closed-stdin"
        };
        const DT: f64 = 1.0 / 60.0;
        // Exercise the real ACP DEFAULT_REQUEST_TIMEOUT, without shortening it for the UI.
        const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
        const TOOL: &str = "Read fixture document";
        const DELIVERY: &str =
            "Your answer couldn’t be delivered. The request is still here; try again.";
        const EXPIRED: &str = "That request was already answered or timed out.";
        const AGENT: &str = r#"import fcntl
import json
import os
from pathlib import Path
import signal
import sys

root = Path(sys.argv[1])
mode = sys.argv[3]
assert mode in ("closed-stdin", "unread-stdin")
private = os.environ["ANIMA_TC49_PRIVATE" if mode == "closed-stdin" else "ANIMA_TC52_PRIVATE"]
assert sys.argv[2] == private
log = (root / "requests.jsonl").open("a", buffering=1)
log.write(json.dumps({"event": "startup"}) + "\n")
alive = (root / "alive").open("a+")
fcntl.flock(alive.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
alive.seek(0)
alive.truncate()
alive.write(str(os.getpid()))
alive.flush()
sys.stderr.write(private + "-stderr\n")
sys.stderr.flush()
remote = private + "-session"

def send(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()

for line in sys.stdin.buffer:
    request = json.loads(line)
    method = request.get("method")
    log.write(json.dumps({"event": "request", "method": method}) + "\n")
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {}}
    elif method == "session/new":
        result = {"sessionId": remote}
    elif method == "session/prompt":
        reject = private + "-reject"
        if mode == "unread-stdin":
            fcntl.fcntl(0, fcntl.F_SETPIPE_SZ, 4096)
            capacity = fcntl.fcntl(0, fcntl.F_GETPIPE_SZ)
            assert 0 < capacity <= 65536
            reject += "-" + "r" * (capacity * 2)
        send({"jsonrpc": "2.0", "id": private + "-permission",
              "method": "session/request_permission", "params": {
                  "sessionId": remote,
                  "toolCall": {"title": "Read fixture document",
                               "rawInput": {"private": private}},
                  "options": [
                      {"optionId": private + "-once", "kind": "allow_once",
                       "name": "Allow once"},
                      {"optionId": reject, "kind": "reject_once",
                       "name": "Reject"}]}})
        if mode == "closed-stdin":
            # sys.stdin uses the original fd 0; no duplicate pipe reader exists.
            os.close(0)
            (root / "stdin-closed").touch(exist_ok=False)
        else:
            os.fstat(0)
            (root / "pipe.json").write_text(json.dumps({
                "capacity": capacity,
                "reject_option_bytes": len(json.dumps(reject).encode()),
                "allow_option_bytes": len(json.dumps(private + "-once").encode())}))
            (root / "stdin-unread").touch(exist_ok=False)
        # Keep stdout and the lifetime lock open until the owned client retires us.
        # In unread-stdin mode fd 0 also stays open, without another read.
        while True:
            signal.pause()
    elif "id" not in request:
        continue
    else:
        result = {}
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})
"#;

        fn bounded<T>(executor: &tokio::runtime::Runtime, future: impl Future<Output = T>) -> T {
            executor.block_on(async {
                tokio::time::timeout(Duration::from_secs(3), future)
                    .await
                    .expect("permission fixture service operation did not settle")
            })
        }

        fn until(rt: &mut rune::Runtime<State>, ready: impl Fn(&rune::Runtime<State>) -> bool) {
            until_for(rt, Duration::from_secs(3), ready);
        }

        fn until_for(
            rt: &mut rune::Runtime<State>,
            wait: Duration,
            ready: impl Fn(&rune::Runtime<State>) -> bool,
        ) {
            let deadline = Instant::now() + wait;
            while !ready(rt) {
                assert!(
                    Instant::now() < deadline,
                    "permission fixture view did not settle"
                );
                std::thread::yield_now();
                rt.frame(DT);
            }
        }

        fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
            if tree.get("key").and_then(Value::as_str) == Some(key) {
                return Some(tree);
            }
            tree.get("children")?
                .as_array()?
                .iter()
                .find_map(|child| node(child, key))
        }

        fn reveal(rt: &mut rune::Runtime<State>, key: &str) {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            rt.settle_all();
            rt.frame(0.0);
        }

        fn visible_subject(
            rt: &rune::Runtime<State>,
            key: &str,
            expected: &str,
            size: (f32, f32),
            action: bool,
        ) {
            let elements = rt.elements();
            let (index, subject) = elements
                .iter()
                .enumerate()
                .find(|(_, element)| {
                    !element.exiting && !element.flying && element.key.as_deref() == Some(key)
                })
                .expect("permission subject was not rendered");
            assert!((subject.scale - 1.0).abs() < 0.001);
            if action {
                assert!(!subject.disabled, "permission action remained disabled");
                assert!(subject.visible[2] >= 48.0 && subject.visible[3] >= 48.0);
            }
            for (visible, raw) in subject.visible.into_iter().zip(subject.rect) {
                assert!(
                    (visible - raw).abs() < 0.5,
                    "permission subject is ancestor-clipped"
                );
            }
            let [x, y, width, height] = subject.visible;
            assert!(x >= 0.0 && y >= 0.0);
            assert!(x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
            let text = elements
                .iter()
                .find(|element| {
                    !element.exiting
                        && !element.flying
                        && element.text.as_deref() == Some(expected)
                        && (element.key.as_deref() == Some(key)
                            || std::iter::successors(element.parent, |parent| {
                                elements[*parent].parent
                            })
                            .any(|parent| parent == index))
                })
                .expect("permission subject did not contain its expected visible text");
            assert!((text.scale - 1.0).abs() < 0.001 && !text.text_cut && !text.truncate);
            let [width, height] = text.text_size.unwrap();
            assert!(width > 0.0 && height > 0.0);
            let font_size = text.text_style.as_ref().unwrap().size;
            assert!(font_size.is_finite() && font_size > 0.0);
            let [x, y, visible_width, visible_height] = text.visible;
            assert!(x >= 0.0 && y >= 0.0);
            assert!(x + visible_width <= size.0 + 0.5 && y + visible_height <= size.1 + 0.5);
            let left = text.rect[0] + text.inset[0];
            let top = text.rect[1] + text.inset[1];
            assert!(left >= x - 0.5 && top >= y - 0.5);
            assert!(left + width <= x + visible_width + 0.5);
            assert!(top + height <= y + visible_height + 0.5);
        }

        fn public_only(rt: &rune::Runtime<State>, private: &[&str]) {
            let tree = rt.accessibility_json().to_string();
            let elements = rt.elements();
            for &secret in private {
                assert!(
                    !tree.contains(secret),
                    "private fixture detail reached the view"
                );
                assert!(
                    !elements.iter().any(|element| {
                        !element.exiting
                            && !element.flying
                            && element
                                .text
                                .as_deref()
                                .is_some_and(|text| text.contains(secret))
                    }),
                    "private fixture detail reached rendered text"
                );
            }
        }

        fn capture(rt: &mut rune::Runtime<State>, name: &str, private: &[&str], capture_env: &str) {
            public_only(rt, private);
            let Some(directory) = std::env::var_os(capture_env) else {
                return;
            };
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory).unwrap();
            let frame_time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            let mut tree: serde_json::Value = serde_json::from_str(
                &rune::tooling::tree_json_core(rt.core(), frame_time).to_string(),
            )
            .unwrap();
            let serialized = tree.to_string();
            for &secret in private {
                assert!(
                    !serialized.contains(secret),
                    "private fixture detail reached capture metadata"
                );
            }
            let pixels = rt.capture_subtree_pixels("integrations-page").unwrap();
            let (width, height) = pixels
                .with_rgba(|width, height, bytes| {
                    image::save_buffer(
                        directory.join(format!("{name}.png")),
                        bytes,
                        width,
                        height,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                    (width, height)
                })
                .expect("permission fixture capture must be CPU readable");
            tree["capture_pixels"] = serde_json::json!([width, height]);
            std::fs::write(directory.join(format!("{name}.json")), tree.to_string()).unwrap();
        }

        fn events(path: &Path) -> Vec<serde_json::Value> {
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }

        for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
            let root = tempfile::tempdir().unwrap();
            let fixture = root.path().join("peer");
            std::fs::create_dir(&fixture).unwrap();
            let script = fixture.join("agent.py");
            std::fs::write(&script, AGENT).unwrap();
            let script_text = script.to_str().unwrap();
            let fixture_text = fixture.to_str().unwrap();
            let remote = format!("{private_detail}-session");
            let private = [private_detail, script_text, fixture_text, remote.as_str()];
            let ready = fixture.join(if timeout_case {
                "stdin-unread"
            } else {
                "stdin-closed"
            });
            let log = fixture.join("requests.jsonl");
            let paths = ProfilePaths::preview(root.path()).unwrap();
            let profile = Profile::open(paths.clone()).unwrap();
            let handle = profile.handle();
            let executor = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            bounded(&executor, handle.skip_onboarding()).unwrap();
            bounded(
                &executor,
                handle.update::<anima_core::settings::GeneralSettings>(|general| {
                    general.disable_transitions = true;
                }),
            )
            .unwrap();
            bounded(
                &executor,
                handle.save_acp(AcpEdit {
                    name: peer.into(),
                    create_only: true,
                    enabled: true,
                    command: SecretUpdate::Set("/usr/bin/python3".into()),
                    cwd: SecretUpdate::Set(fixture_text.into()),
                    args: Some(vec![
                        "-I".into(),
                        "-S".into(),
                        "-u".into(),
                        script_text.into(),
                        fixture_text.into(),
                        private_detail.into(),
                        fixture_mode.into(),
                    ]),
                    env: Some([(private_env.into(), private_detail.into())].into()),
                }),
            )
            .unwrap();
            let mut rt = crate::test_app_with_runtime("integrations", size, profile)
                .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
            rt.frame(0.0);
            let mut session: Option<String> = None;
            let mut prompt: Option<tokio::task::JoinHandle<Result<String, IntegrationError>>> =
                None;
            let mut lifetime: Option<std::fs::File> = None;
            let mut fixture_process = None;

            // Keep the actual UI owner alive while an assertion panic is caught, stopped,
            // drained and taken through Quit. RED must not strand the paused fixture.
            let exercise = catch_unwind(AssertUnwindSafe(|| {
                until(&mut rt, |rt| {
                    rt.state.runtime_handle().is_some()
                        && rt.state.integrations.mcp_loaded
                        && !rt.state.integrations.loading
                });
                let consent = handle
                    .confirm_integration_start(IntegrationKind::Acp, peer)
                    .unwrap();
                let started = bounded(&executor, handle.acp_start(peer, consent)).unwrap();
                let session_id = started.id;
                session = Some(session_id.clone());
                let prompt_handle = handle.clone();
                let prompt_session = session_id.clone();
                // This real setup prompt has no UI completion callback to refresh the page.
                let prompt_started = Instant::now();
                prompt = Some(executor.spawn(async move {
                    prompt_handle
                        .acp_prompt(&prompt_session, "Read the fixture document".into())
                        .await
                }));
                let pending = bounded(&executor, async {
                    loop {
                        let permissions = handle.acp_permissions().await.unwrap();
                        let sessions = handle.acp_sessions().await.unwrap();
                        if ready.try_exists().unwrap()
                            && permissions.len() == 1
                            && permissions[0].can_allow_once
                            && sessions
                                .iter()
                                .any(|live| live.id == session_id && live.busy)
                        {
                            break permissions.into_iter().next().unwrap();
                        }
                        assert!(
                            !prompt.as_ref().unwrap().is_finished(),
                            "fixture prompt ended before its real permission was pending"
                        );
                        tokio::task::yield_now().await;
                    }
                });
                assert_eq!(pending.session_id, session_id);
                assert_eq!(pending.tool, TOOL);
                lifetime = Some(
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(fixture.join("alive"))
                        .unwrap(),
                );
                assert!(matches!(
                    lifetime.as_ref().unwrap().try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
                if timeout_case {
                    let pipe: serde_json::Value = serde_json::from_str(
                        &std::fs::read_to_string(fixture.join("pipe.json")).unwrap(),
                    )
                    .unwrap();
                    let capacity = pipe["capacity"].as_u64().unwrap();
                    let reject_bytes = pipe["reject_option_bytes"].as_u64().unwrap();
                    assert!((4096..=65536).contains(&capacity));
                    assert!(reject_bytes > capacity);
                    assert!(reject_bytes <= capacity * 2 + 256);
                    assert!(pipe["allow_option_bytes"].as_u64().unwrap() < capacity / 2);
                    let pid = std::fs::read_to_string(fixture.join("alive"))
                        .unwrap()
                        .parse::<u32>()
                        .unwrap();
                    let process = std::path::PathBuf::from(format!("/proc/{pid}"));
                    assert!(
                        process.exists(),
                        "unread-stdin fixture exited before Reject"
                    );
                    fixture_process = Some(process);
                }
                let before_answer = events(&log);
                assert_eq!(
                    before_answer
                        .iter()
                        .filter(|event| event["event"] == "startup")
                        .count(),
                    1
                );
                assert_eq!(
                    before_answer
                        .iter()
                        .filter(|event| event["method"] == "session/prompt")
                        .count(),
                    1
                );
                reveal(&mut rt, "integrations-acp");
                rt.click("integrations-acp");
                until(&mut rt, |rt| {
                    rt.state.integrations.page == Page::Acp
                        && rt.state.integrations.acp_loaded
                        && !rt.state.integrations.loading
                        && !rt.state.integrations.permission_polling
                        && rt.state.integrations.permissions.rows.iter().any(|card| {
                            card.permission.id == pending.id
                                && card.permission.can_allow_once
                                && card.busy.is_none()
                                && card.error.is_none()
                        })
                });
                assert!(rt.reduced_motion());
                let card_key = format!("permission-{}", pending.id);
                let allow_key = format!("permission-allow-{}", pending.id);
                let reject_key = format!("permission-reject-{}", pending.id);
                reveal(&mut rt, &card_key);
                visible_subject(
                    &rt,
                    &card_key,
                    &format!("Session {session_id} · {TOOL}"),
                    size,
                    false,
                );
                visible_subject(&rt, &allow_key, "Allow once", size, true);
                visible_subject(&rt, &reject_key, "Reject", size, true);
                assert!(ready.try_exists().unwrap());
                let permissions = bounded(&executor, handle.acp_permissions()).unwrap();
                assert!(
                    permissions
                        .iter()
                        .any(|request| { request.id == pending.id && request.can_allow_once })
                );
                assert!(
                    bounded(&executor, handle.acp_sessions())
                        .unwrap()
                        .iter()
                        .any(|live| { live.id == session_id && live.busy })
                );
                assert!(!prompt.as_ref().unwrap().is_finished());
                capture(
                    &mut rt,
                    &format!("{capture_prefix}-{label}-permission-pending"),
                    &private,
                    capture_env,
                );

                // The two revisions synchronize this keyed action and its real receipt;
                // no setup-prompt UI task can contribute another revision here.
                let revision = rt.state.integrations.permission_revision;
                let action_key = if timeout_case {
                    &reject_key
                } else {
                    &allow_key
                };
                let answered = Instant::now();
                rt.click(action_key);
                if timeout_case {
                    until(&mut rt, |rt| {
                        rt.state.integrations.permission_revision == revision.wrapping_add(1)
                            && rt.state.integrations.permissions.rows.iter().any(|card| {
                                card.permission.id == pending.id
                                    && card.busy.is_some()
                                    && card.error.is_none()
                            })
                    });
                    let elements = rt.elements();
                    for key in [&allow_key, &reject_key] {
                        let action = elements
                            .iter()
                            .find(|element| {
                                !element.exiting
                                    && !element.flying
                                    && element.key.as_deref() == Some(key.as_str())
                            })
                            .unwrap();
                        assert!(
                            action.disabled,
                            "permission action stayed enabled during its write"
                        );
                    }
                    assert!(!prompt.as_ref().unwrap().is_finished());
                    assert!(fixture_process.as_ref().unwrap().exists());
                    assert!(matches!(
                        lifetime.as_ref().unwrap().try_lock(),
                        Err(std::fs::TryLockError::WouldBlock)
                    ));
                }
                let receipt_wait = if timeout_case {
                    WRITE_TIMEOUT + Duration::from_secs(3)
                } else {
                    Duration::from_secs(3)
                };
                until_for(&mut rt, receipt_wait, |rt| {
                    rt.state.integrations.permission_revision == revision.wrapping_add(2)
                });
                if timeout_case {
                    assert!(
                        answered.elapsed() >= WRITE_TIMEOUT,
                        "Reject failed before the real write timeout"
                    );
                    assert!(
                        prompt_started.elapsed() < Duration::from_secs(60),
                        "permission TTL expired instead of its response write"
                    );
                }
                assert!(
                    bounded(&executor, handle.acp_permissions())
                        .unwrap()
                        .is_empty()
                );
                let terminal = bounded(&executor, prompt.as_mut().unwrap());
                prompt = None;
                assert!(matches!(
                    terminal.expect("fixture prompt task panicked"),
                    Err(IntegrationError::Failed)
                ));
                bounded(&executor, async {
                    while !handle.acp_sessions().await.unwrap().is_empty() {
                        tokio::task::yield_now().await;
                    }
                });
                until(&mut rt, |rt| {
                    !rt.state.integrations.loading && !rt.state.integrations.permission_polling
                });
                rt.update(|s, _| {
                    // Advance to an ordinary due poll, never hold or postpone snapshots.
                    s.integrations.poll_due = Instant::now();
                    if poll(s) {
                        assert!(s.integrations.loading || s.integrations.permission_polling);
                    } else {
                        // On RED, an earlier ordinary refresh may already have removed
                        // both the failed card and its retired session, ending polling.
                        assert!(s.integrations.permissions.rows.is_empty());
                        assert!(s.integrations.sessions.is_empty());
                    }
                });
                until(&mut rt, |rt| {
                    !rt.state.integrations.loading && !rt.state.integrations.permission_polling
                });
                let card = rt
                    .state
                    .integrations
                    .permissions
                    .rows
                    .iter()
                    .find(|card| card.permission.id == pending.id);
                assert!(
                    card.is_some(),
                    "a failed permission card must survive a fresh ordinary empty runtime snapshot"
                );
                let card = card.unwrap();
                assert!(card.busy.is_none());
                assert_eq!(card.error, Some(DELIVERY));
                assert!(card.permission.can_allow_once);
                assert_eq!(rt.state.integrations.permissions.rows.len(), 1);
                reveal(&mut rt, &card_key);
                let tree = rt.accessibility_json();
                let card = node(&tree, &card_key).unwrap();
                assert!(node(card, &allow_key).is_some() && node(card, &reject_key).is_some());
                visible_subject(&rt, &card_key, DELIVERY, size, false);
                visible_subject(&rt, &allow_key, "Allow once", size, true);
                visible_subject(&rt, &reject_key, "Reject", size, true);
                let rendered = rt.elements();
                let visible = tree.to_string();
                for wrong in ["Request allowed once.", "Request rejected.", EXPIRED] {
                    assert!(!visible.contains(wrong));
                    assert!(!rendered.iter().any(|element| {
                        !element.exiting
                            && !element.flying
                            && element.text.as_deref() == Some(wrong)
                    }));
                }
                assert!(
                    bounded(&executor, handle.acp_permissions())
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    events(&log) == before_answer,
                    "delivery failure started another request"
                );
                capture(
                    &mut rt,
                    &format!("{capture_prefix}-{label}-permission-failed-after-fresh-poll"),
                    &private,
                    capture_env,
                );

                // This is a new user action on the same local ID, not a backend retry
                // or a promise that the consumed authoritative request still exists.
                let revision = rt.state.integrations.permission_revision;
                rt.click(action_key);
                until(&mut rt, |rt| {
                    rt.state.integrations.permission_revision == revision.wrapping_add(2)
                });
                reveal(&mut rt, "permission-notice");
                let tree = rt.accessibility_json();
                let rendered = rt.elements();
                for key in [&card_key, &allow_key, &reject_key] {
                    assert!(node(&tree, key).is_none());
                    assert!(!rendered.iter().any(|element| {
                        !element.exiting
                            && !element.flying
                            && element.key.as_deref() == Some(key.as_str())
                    }));
                }
                assert!(rt.state.integrations.permissions.rows.is_empty());
                visible_subject(&rt, "permission-notice", EXPIRED, size, false);
                let visible = tree.to_string();
                for wrong in ["Request allowed once.", "Request rejected.", DELIVERY] {
                    assert!(!visible.contains(wrong));
                    assert!(!rendered.iter().any(|element| {
                        !element.exiting
                            && !element.flying
                            && element.text.as_deref() == Some(wrong)
                    }));
                }
                assert!(
                    bounded(&executor, handle.acp_permissions())
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    bounded(&executor, handle.acp_sessions())
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    events(&log) == before_answer,
                    "fresh action relaunched or prompted the peer"
                );
                capture(
                    &mut rt,
                    &format!("{capture_prefix}-{label}-permission-retry-expired"),
                    &private,
                    capture_env,
                );
            }));

            // This finally path also runs after the intended RED assertion, before
            // resuming its panic. No strong profile owner is retained outside Rune.
            if let Some(id) = session.as_deref() {
                match bounded(&executor, handle.acp_stop(id)) {
                    Ok(()) | Err(IntegrationError::NotFound) => {}
                    Err(_) => panic!("permission fixture could not stop its owned agent"),
                }
                if let Some(task) = prompt.as_mut() {
                    let terminal = bounded(&executor, task);
                    let _ =
                        terminal.expect("permission fixture prompt task panicked during cleanup");
                }
                bounded(&executor, async {
                    while !handle.acp_sessions().await.unwrap().is_empty() {
                        tokio::task::yield_now().await;
                    }
                });
                assert!(
                    bounded(&executor, handle.acp_permissions())
                        .unwrap()
                        .is_empty()
                );
                let alive = lifetime.get_or_insert_with(|| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(fixture.join("alive"))
                        .unwrap()
                });
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    match alive.try_lock() {
                        Ok(()) => break,
                        Err(std::fs::TryLockError::WouldBlock) => {
                            assert!(
                                Instant::now() < deadline,
                                "permission fixture retained its process lifetime lock"
                            );
                            std::thread::yield_now();
                        }
                        Err(_) => panic!("permission fixture lifetime lock could not be inspected"),
                    }
                }
                drop(lifetime.take());
            }
            if let Some(process) = fixture_process {
                assert!(!process.exists(), "permission fixture was not reaped");
            }
            let ownership = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(paths.data.join("anima.lock"))
                .unwrap();
            assert!(matches!(
                ownership.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            drop(handle);
            rt.request_quit(rune::QuitReason::User);
            until(&mut rt, |rt| {
                assert!(
                    rt.find("retry-close").is_none(),
                    "permission fixture could not shut down"
                );
                if rt.state.runtime_handle().is_some() {
                    return false;
                }
                match ownership.try_lock() {
                    Ok(()) => true,
                    Err(std::fs::TryLockError::WouldBlock) => false,
                    Err(_) => panic!("permission fixture could not observe profile release"),
                }
            });
            drop(ownership);
            let reopened =
                Profile::open(paths).expect("permission fixture retained profile ownership");
            drop(rt);
            assert!(
                bounded(&executor, reopened.handle().acp_permissions())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                bounded(&executor, reopened.handle().acp_sessions())
                    .unwrap()
                    .is_empty()
            );
            bounded(&executor, reopened.shutdown()).unwrap();
            if let Err(panic) = exercise {
                resume_unwind(panic);
            }
        }
    }

    #[test]
    fn credential_assignment_values_keep_equals_and_bad_lines_do_not_disappear() {
        let parsed = assignments("TOKEN=abc=def\nEMPTY=\n NAME = spaced value ")
            .unwrap()
            .unwrap();
        assert_eq!(parsed.get("TOKEN").map(String::as_str), Some("abc=def"));
        assert_eq!(parsed.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(
            parsed.get("NAME").map(String::as_str),
            Some(" spaced value ")
        );
        assert!(assignments("TOKEN=one\nnot-an-assignment").is_err());
        assert!(assignments("=missing-name").is_err());
        assert!(assignments("TOKEN=one\nTOKEN=two").is_err());
        assert_eq!(
            argument_lines("--file\na path with spaces\n--key=value"),
            Some(vec![
                "--file".into(),
                "a path with spaces".into(),
                "--key=value".into()
            ])
        );
        assert_eq!(argument_lines("  \n"), None);
    }

    #[test]
    fn tool_arguments_must_be_an_object_before_confirmation_can_be_requested() {
        assert!(tool_arguments("[]").is_err());
        assert!(tool_arguments("null").is_err());
        assert!(tool_arguments("{broken").is_err());
        assert_eq!(tool_arguments("{\"count\":2}").unwrap()["count"], 2);
    }
}
