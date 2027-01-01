// SPDX-License-Identifier: MIT

//! Provider accounts and the persisted chat selection. Credentials are write-only.

use std::collections::HashSet;
use std::sync::Arc;

use anima_core::settings::ChatProviderSettings;
use anima_runtime::provider_tools::{
    Availability, EngineState, EngineStatus, ProviderCapabilities, ProviderCatalog,
    ProviderCategory, ProviderDefinition, ProviderModel, ValidationResult, VoiceCatalog,
    chat_eligible,
};
use anima_runtime::providers::{ProviderEdit, ProviderError, ProviderListing, ProviderValidation};
use anima_runtime::settings::{ModelFavoritesSettings, SettingsError};
use anima_types::ProviderInfo;
use rune::{Cx, El, ScrollSpec, TextEdit, TextStyle, col, el, row, text, text_input};
use zeroize::Zeroize;

use crate::{State, theme};

const CHAT_SAVED: &str = "Chat provider saved.";

// A full account read includes both the chat selection and favorites.
#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
enum Reload {
    #[default]
    Idle,
    Selection,
    Accounts,
}

/// Only the accepted account read may populate the Settings summary.
#[derive(Clone, Copy, Default)]
pub(crate) enum AccountStatus {
    #[default]
    Loading,
    Unavailable,
    Ready {
        enabled: usize,
        total: usize,
    },
}

/// Account drafts, public provider metadata and the explicitly chosen chat model.
#[derive(Default)]
pub struct Providers {
    rows: Vec<ProviderInfo>,
    pub(crate) account_status: AccountStatus,
    blocked_families: HashSet<String>,
    reload: Reload,
    load_generation: u64,
    editor_generation: u64,
    operation: u64,
    busy: Option<u64>,
    editor: Option<Editor>,
    pending_edit: Option<(String, String)>,
    definitions: bool,
    definition_rows: Vec<ProviderDefinition>,
    definitions_generation: u64,
    definitions_loading: bool,
    definitions_error: bool,
    search: TextEdit,
    catalog_open: bool,
    catalog: Option<Arc<ProviderCatalog>>,
    catalog_generation: u64,
    catalog_loading: bool,
    catalog_error: bool,
    catalog_search: TextEdit,
    catalog_visible: usize,
    confirm_delete: Option<u64>,
    saved: ChatProviderSettings,
    favorites: Option<ModelFavoritesSettings>,
    confirm_remove: Option<usize>,
    favorites_generation: u64,
    chosen: String,
    chosen_revision: Option<i64>,
    selection_error: bool,
    model: TextEdit,
    selection_generation: u64,
    selection_dirty: bool,
    models: Vec<ProviderModel>,
    models_generation: u64,
    models_account: String,
    models_loading: bool,
    models_known: bool,
    models_error: bool,
    error: Option<&'static str>,
    load_error: Option<&'static str>,
    status: Option<&'static str>,
}

struct Editor {
    revision: Option<i64>,
    stale: bool,
    saved_enabled: bool,
    id: TextEdit,
    instance_id: String,
    label: TextEdit,
    model: TextEdit,
    base_url: TextEdit,
    original_base_url: Option<String>,
    key: TextEdit,
    enabled: bool,
    primary: bool,
    advanced: bool,
    validation_generation: u64,
    validation_loading: bool,
    validation: Option<ProviderValidation>,
    validation_error: Option<&'static str>,
    probe: Option<ValidationResult>,
    capabilities: Option<ProviderCapabilities>,
    capabilities_error: bool,
    voices: Option<Result<VoiceCatalog, ()>>,
    designs: Option<Vec<serde_json::Value>>,
    design_editing: Option<String>,
    design_name: TextEdit,
    design_prompt: TextEdit,
    design_confirm: Option<String>,
    design_loading: bool,
    design_error: Option<&'static str>,
    engine: Option<EngineStatus>,
    engine_generation: u64,
    engine_loading: bool,
    engine_error: bool,
}

#[derive(Clone, Copy)]
struct LoadTicket {
    generation: u64,
    selection: u64,
    accounts: bool,
}

struct PendingEdit {
    operation: u64,
    editor: u64,
    revision: Option<i64>,
    edit: ProviderEdit,
}

#[derive(Clone)]
struct ModelTicket {
    generation: u64,
    revision: i64,
    account: String,
    id: String,
    instance: String,
}

struct Loaded {
    accounts: Option<ProviderListing>,
    saved: Option<ChatProviderSettings>,
    favorites: Option<ModelFavoritesSettings>,
}

pub(crate) fn identity(row: &ProviderInfo) -> String {
    format!(
        "{}:{}",
        row.id,
        row.instance_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("*")
    )
}

fn account_name(row: &ProviderInfo) -> &str {
    row.label
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&row.id)
}

pub(crate) fn find_selection<'a>(
    rows: &'a [ProviderInfo],
    blocked_families: &HashSet<String>,
    selected: &str,
) -> Option<&'a ProviderInfo> {
    if let Some((family, instance)) = selected.split_once(':') {
        if instance.is_empty() {
            return None;
        }
        let instance = if instance == "*" { "" } else { instance };
        rows.iter().find(|row| {
            row.id == family && row.instance_id.as_deref().unwrap_or_default() == instance
        })
    } else if blocked_families.contains(selected) {
        // Only a bare selector follows the primary. A hidden primary must not
        // promote the visible default, which is still addressable as `id:*`.
        None
    } else {
        rows.iter()
            .filter(|row| {
                row.id == selected
                    && (row.is_primary || row.instance_id.as_deref().unwrap_or("").is_empty())
            })
            .max_by_key(|row| row.is_primary)
    }
}

fn editable_definition(definition: &ProviderDefinition) -> bool {
    matches!(&definition.category, ProviderCategory::Chat)
        && definition.capabilities.chat
        && matches!(
            &definition.capabilities.availability,
            Availability::Supported
        )
        && definition
            .credentials
            .iter()
            .all(|field| field.key == "api_key" || field.key == "model" || field.key == "base_url")
}

impl Editor {
    fn new(id: &str, base_url: &str) -> Self {
        Self {
            revision: None,
            stale: false,
            saved_enabled: false,
            id: TextEdit::new(id),
            instance_id: uuid::Uuid::new_v4().to_string(),
            label: TextEdit::new(""),
            model: TextEdit::new(""),
            base_url: TextEdit::new(base_url),
            original_base_url: None,
            key: TextEdit::new("").secure(),
            enabled: true,
            primary: false,
            advanced: false,
            validation_generation: 0,
            validation_loading: false,
            validation: None,
            validation_error: None,
            probe: None,
            capabilities: None,
            capabilities_error: false,
            voices: None,
            designs: None,
            design_editing: None,
            design_name: TextEdit::new(""),
            design_prompt: TextEdit::new(""),
            design_confirm: None,
            design_loading: false,
            design_error: None,
            engine: None,
            engine_generation: 0,
            engine_loading: false,
            engine_error: false,
        }
    }

    fn from_row(row: ProviderInfo) -> Self {
        let mut editor = Self::new(&row.id, &row.base_url);
        editor.original_base_url = Some(row.base_url);
        editor.revision = Some(row.updated_at);
        editor.saved_enabled = row.enabled;
        editor.instance_id = row.instance_id.unwrap_or_default();
        editor.label.replace_text(row.label.unwrap_or_default());
        editor.model.replace_text(row.model);
        editor.enabled = row.enabled;
        editor.primary = row.is_primary;
        editor
    }

    fn take_key(&mut self) -> Option<String> {
        // Retire the secure editing model too: no undo history may restore a submitted key.
        let mut previous = std::mem::replace(&mut self.key, TextEdit::new("").secure());
        let mut key = std::mem::take(&mut previous.text);
        if key.trim().is_empty() || key.trim() == "********" {
            key.zeroize();
            None
        } else {
            Some(key)
        }
    }
}

impl Providers {
    pub(crate) fn list_active(&self) -> bool {
        self.editor.is_none()
            && !self.definitions
            && !self.catalog_open
            && self.pending_edit.is_none()
            && self.busy.is_none()
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn capture_ready(&self) -> bool {
        self.list_active()
            && matches!(self.account_status, AccountStatus::Ready { .. })
            && self.reload == Reload::Idle
            && self.load_error.is_none()
            && !self.selection_error
            && self.favorites.is_some()
    }

    fn open(&mut self, account: ProviderInfo) {
        self.pending_edit = None;
        self.confirm_remove = None;
        self.editor_generation += 1;
        self.editor = Some(Editor::from_row(account));
        self.definitions = false;
        self.catalog_open = false;
        self.confirm_delete = None;
        self.error = None;
        self.status = None;
    }

    fn create(&mut self, id: &str, base_url: &str) {
        self.pending_edit = None;
        self.editor_generation += 1;
        self.editor = Some(Editor::new(id, base_url));
        self.definitions = false;
        self.catalog_open = false;
        self.confirm_delete = None;
        self.error = None;
        self.status = None;
    }

    fn begin_load(&mut self, request: Reload) -> Option<LoadTicket> {
        // Keep the strongest outstanding invalidation until a current read lands.
        // An operation fences the old ticket, not the need to replace its data.
        self.reload = self.reload.max(request);
        if self.reload == Reload::Idle {
            return None;
        }
        if self.pending_edit.is_some() || self.load_error.is_some() {
            self.reload = Reload::Accounts;
        }
        if self.reload == Reload::Accounts {
            self.account_status = AccountStatus::Loading;
        }
        if self.busy.is_some() {
            return None;
        }
        self.load_generation += 1;
        self.load_error = None;
        let accounts = self.reload == Reload::Accounts;
        if accounts {
            self.reset_models();
        }
        Some(LoadTicket {
            generation: self.load_generation,
            selection: self.selection_generation,
            accounts,
        })
    }

    fn finish_load(&mut self, ticket: LoadTicket, result: Result<Loaded, &'static str>) {
        if ticket.generation != self.load_generation {
            return;
        }
        self.reload = Reload::Idle;
        match result {
            Ok(Loaded {
                accounts,
                saved,
                favorites,
            }) => {
                if let Some(listing) = accounts {
                    self.rows = listing.accounts;
                    self.blocked_families = listing.blocked_families;
                    self.invalidate_stale_editor();
                    // A discovery started while the account refresh was in flight
                    // still belongs to the revision the user saw before the read.
                    if !self.models_account.is_empty() && self.chosen_account().is_none() {
                        self.reset_models();
                    }
                }
                if ticket.accounts || self.favorites != favorites {
                    self.favorites_generation += 1;
                    self.confirm_remove = None;
                }
                self.favorites = favorites;
                self.selection_error = saved.is_none();
                if let Some(saved) = saved {
                    if ticket.selection == self.selection_generation && !self.selection_dirty {
                        if self.saved != saved && self.status == Some(CHAT_SAVED) {
                            self.status = None;
                        }
                        // A bare legacy family is a lookup, not an editable identity.
                        // Never rebind a draft to a newly promoted sibling.
                        let row = find_selection(
                            &self.rows,
                            &self.blocked_families,
                            &saved.active_provider,
                        );
                        let chosen = row
                            .map(identity)
                            .unwrap_or_else(|| saved.active_provider.clone());
                        let revision = row.map(|row| row.updated_at);
                        let model = if saved.active_model.is_empty() {
                            row.map(|row| row.model.as_str()).unwrap_or("")
                        } else {
                            &saved.active_model
                        };
                        if self.chosen != chosen
                            || self.chosen_revision != revision
                            || self.model.text != model
                        {
                            self.selection_generation += 1;
                            self.chosen = chosen;
                            self.chosen_revision = revision;
                            if self.model.text != model {
                                self.model.replace_text(model);
                            }
                        }
                    }
                    self.saved = saved;
                } else {
                    self.status = self.status.filter(|status| *status != CHAT_SAVED);
                    self.reset_models();
                }
                if !self.models_account.is_empty()
                    && (ticket.accounts || self.models_account != self.chosen)
                    && self
                        .chat_account(&self.chosen)
                        .is_none_or(|row| identity(row) != self.models_account)
                {
                    self.reset_models();
                }
                if let Some((id, instance)) = self.pending_edit.take() {
                    if let Some(row) = self
                        .rows
                        .iter()
                        .find(|row| {
                            row.id == id && row.instance_id.as_deref().unwrap_or("") == instance
                        })
                        .cloned()
                    {
                        self.open(row);
                    } else {
                        self.error = Some("That provider account is no longer available.");
                    }
                }
            }
            Err(message) => {
                self.pending_edit = None;
                self.load_error = Some(message);
                self.confirm_delete = None;
                self.confirm_remove = None;
            }
        }
    }

    fn invalidate_stale_editor(&mut self) {
        let Some(editor) = self.editor.as_mut().filter(|e| !e.stale) else {
            return;
        };
        let Some(revision) = editor.revision else {
            return;
        };
        if self.rows.iter().any(|row| {
            row.id == editor.id.text
                && row.instance_id.as_deref().unwrap_or_default() == editor.instance_id
                && row.updated_at == revision
        }) {
            return;
        }
        self.editor_generation += 1;
        self.confirm_delete = None;
        editor.stale = true;
        editor.key = TextEdit::new("").secure();
        editor.advanced = false;
    }

    fn chosen_account(&self) -> Option<&ProviderInfo> {
        let row = self.chat_account(&self.chosen)?;
        (!self.selection_error
            && self.load_error.is_none()
            && self.chosen_revision == Some(row.updated_at))
        .then_some(row)
    }

    fn account(&self, selected: &str) -> Option<&ProviderInfo> {
        find_selection(&self.rows, &self.blocked_families, selected)
    }

    fn chat_account(&self, selected: &str) -> Option<&ProviderInfo> {
        self.account(selected)
            .filter(|row| row.enabled && chat_eligible(row))
    }

    fn choose(&mut self, key: String) {
        let Some(account) = find_selection(&self.rows, &self.blocked_families, &key)
            .filter(|row| row.enabled && chat_eligible(row))
        else {
            return;
        };
        self.pending_edit = None;
        self.chosen = key;
        self.chosen_revision = Some(account.updated_at);
        self.model.replace_text(&account.model);
        self.reset_models();
        self.selection_changed();
    }

    fn selection_changed(&mut self) {
        self.selection_generation += 1;
        self.selection_dirty = true;
        self.error = None;
        self.status = None;
    }

    fn reset_models(&mut self) {
        self.models_generation += 1;
        self.models.clear();
        self.models_account.clear();
        self.models_loading = false;
        self.models_known = false;
        self.models_error = false;
    }

    fn begin_models(&mut self) -> Option<ModelTicket> {
        let account = self.chosen_account()?;
        let revision = account.updated_at;
        let identity = identity(account);
        let id = account.id.clone();
        let instance = account.instance_id.clone().unwrap_or_default();
        if self.models_account != identity {
            self.models.clear();
            self.models_known = false;
        }
        self.error = None;
        self.status = None;
        self.models_generation += 1;
        self.models_account = identity.clone();
        self.models_loading = true;
        self.models_error = false;
        Some(ModelTicket {
            generation: self.models_generation,
            revision,
            account: identity,
            id,
            instance,
        })
    }

    fn finish_models(&mut self, ticket: ModelTicket, result: Result<Vec<ProviderModel>, ()>) {
        if ticket.generation != self.models_generation
            || ticket.account != self.models_account
            || ticket.account != self.chosen
            || Some(ticket.revision) != self.chosen_revision
        {
            return;
        }
        self.models_loading = false;
        match result {
            Ok(models) => {
                self.models = models;
                self.models_known = true;
                self.models_error = false;
            }
            Err(()) => self.models_error = true,
        }
    }

    fn begin_operation(&mut self) -> Option<u64> {
        if self.busy.is_some() {
            return None;
        }
        self.operation += 1;
        self.busy = Some(self.operation);
        self.load_generation += 1;
        self.error = None;
        self.status = None;
        Some(self.operation)
    }

    fn finish_operation(
        &mut self,
        operation: u64,
        apply: impl FnOnce(&mut Self) -> Reload,
    ) -> Option<LoadTicket> {
        if self.busy != Some(operation) {
            return None;
        }
        self.busy = None;
        // Settle drafts and feedback first, even on error. A failed write may
        // emit no event, so it must also resume any read it interrupted.
        let request = apply(self);
        self.begin_load(request)
    }

    fn prepare_save(&mut self) -> Option<PendingEdit> {
        if self.busy.is_some() {
            return None;
        }
        let editor = self.editor.as_mut().filter(|editor| !editor.stale)?;
        if editor.id.text.trim().is_empty() || editor.id.text.contains(':') {
            self.error = Some("Enter a provider ID without a colon.");
            return None;
        }
        if anima_core::providers::is_retired_provider_id(&editor.id.text) {
            // A replacement provider must never inherit the rejected key.
            editor.key = TextEdit::new("").secure();
            self.error = Some(
                "This provider is no longer supported. Choose an OpenAI-compatible or local provider.",
            );
            return None;
        }
        if editor.revision.is_none() && editor.label.text.trim().is_empty() {
            self.error = Some("Give this account a label so you can find it later.");
            return None;
        }
        let operation = self.begin_operation()?;
        let editor = self.editor.as_mut()?;
        let api_key = editor.take_key();
        // A displayed URL omits private parameters. Only send it if the user edited it.
        let base_url = editor.base_url.text.trim();
        Some(PendingEdit {
            operation,
            editor: self.editor_generation,
            revision: editor.revision,
            edit: ProviderEdit {
                id: editor.id.text.trim().to_owned(),
                instance_id: editor.instance_id.clone(),
                label: editor.label.text.trim().to_owned(),
                model: editor.model.text.trim().to_owned(),
                base_url: (editor.original_base_url.as_deref() != Some(base_url))
                    .then(|| base_url.to_owned()),
                api_key,
                enabled: editor.enabled,
                primary: editor.primary,
            },
        })
    }

    fn finish_save(
        &mut self,
        operation: u64,
        editor: u64,
        result: Result<(), ProviderError>,
    ) -> Option<LoadTicket> {
        self.finish_operation(operation, |p| {
            if editor == p.editor_generation {
                if result.is_ok() {
                    p.editor = None;
                    p.editor_generation += 1;
                    p.status = Some("Provider account saved. Use Find models to check availability.");
                } else {
                    p.error = Some(
                        "Could not save this provider account. Your draft is still here; try again.",
                    );
                }
            }
            if result.is_ok() { Reload::Accounts } else { Reload::Idle }
        })
    }

    fn finish_favorite(
        &mut self,
        operation: u64,
        remove: bool,
        result: Result<ModelFavoritesSettings, SettingsError>,
    ) -> Option<LoadTicket> {
        self.finish_operation(operation, |p| {
            match result {
                Ok(settings) => {
                    p.favorites_generation += 1;
                    p.favorites = Some(settings);
                    p.status = Some(if remove {
                        "Favorite removed."
                    } else {
                        "Favorite saved."
                    });
                }
                Err(_) => p.error = Some("Could not update favorites. Refresh and try again."),
            }
            Reload::Idle
        })
    }
}

pub(crate) fn accounts(s: &State) -> &[ProviderInfo] {
    &s.providers.rows
}

/// Only local account, selection and favorite writes use the operation slot.
pub(crate) fn committing(s: &State) -> bool {
    s.providers.busy.is_some()
}

/// Reload public metadata without replacing an open account draft.
pub(crate) fn refresh(s: &mut State) {
    reload(s, Reload::Accounts);
}

/// Selection and favorite changes do not invalidate discovery for the same account.
pub(crate) fn refresh_selection(s: &mut State) {
    reload(s, Reload::Selection);
}

fn reload(s: &mut State, request: Reload) {
    if s.ready() {
        let ticket = s.providers.begin_load(request);
        dispatch_load(s, ticket);
    }
}

fn dispatch_load(s: &mut State, ticket: Option<LoadTicket>) {
    let Some(ticket) = ticket else {
        return;
    };
    s.task(
        move |runtime| async move {
            let mut status = AccountStatus::Loading;
            let accounts = if ticket.accounts {
                let Ok(listing) = runtime.provider_listing().await else {
                    return (
                        AccountStatus::Unavailable,
                        Err("Could not load provider accounts."),
                    );
                };
                status = AccountStatus::Ready {
                    enabled: listing.accounts.iter().filter(|row| row.enabled).count(),
                    total: listing.accounts.len(),
                };
                Some(listing)
            } else {
                None
            };
            let saved = runtime.settings::<ChatProviderSettings>().await.ok();
            let favorites = runtime.settings::<ModelFavoritesSettings>().await.ok();
            (
                status,
                Ok(Loaded {
                    accounts,
                    saved,
                    favorites,
                }),
            )
        },
        move |s, (status, result)| {
            // The summary describes the account table, not the chat selection.
            let accepted = ticket.accounts && ticket.generation == s.providers.load_generation;
            if accepted {
                s.providers.account_status = status;
            }
            let refresh_index = accepted && result.is_ok();
            s.providers.finish_load(ticket, result);
            if refresh_index {
                crate::settings::refresh(s);
            }
        },
    );
}

pub(crate) fn edit_provider(s: &mut State, id: String, instance_id: String) {
    if s.providers.busy.is_some() {
        return;
    }
    s.providers.pending_edit = None;
    if let Some(editor) = &s.providers.editor {
        if editor.id.text != id || editor.instance_id != instance_id {
            s.providers.error = Some("Save or cancel the open account before editing another one.");
        }
        return;
    }
    if let Some(row) = s
        .providers
        .rows
        .iter()
        .find(|row| row.id == id && row.instance_id.as_deref().unwrap_or("") == instance_id)
        .cloned()
    {
        s.providers.open(row);
    } else {
        s.providers.pending_edit = Some((id, instance_id));
        if s.providers.reload != Reload::Accounts {
            refresh(s);
        }
    }
}

fn save(s: &mut State) {
    if !s.ready() {
        s.providers.error = Some("Your profile is not ready yet.");
        return;
    }
    let Some(PendingEdit {
        operation,
        editor,
        revision,
        edit,
    }) = s.providers.prepare_save()
    else {
        return;
    };
    s.task(
        move |runtime| async move { runtime.save_provider_if_current(edit, revision).await },
        move |s, result| {
            let ticket = s.providers.finish_save(operation, editor, result);
            dispatch_load(s, ticket);
        },
    );
}

fn toggle_enabled(s: &mut State, key: &str) {
    if !s.ready() {
        return;
    }
    let Some(row) = s.providers.account(key) else {
        return;
    };
    let revision = row.updated_at;
    let enabled = !row.enabled;
    let edit = ProviderEdit {
        id: row.id.clone(),
        instance_id: row.instance_id.clone().unwrap_or_default(),
        label: row.label.clone().unwrap_or_default(),
        model: row.model.clone(),
        primary: row.is_primary,
        enabled,
        ..Default::default()
    };
    let Some(operation) = s.providers.begin_operation() else {
        return;
    };
    s.task(
        move |runtime| async move { runtime.save_provider_if_current(edit, Some(revision)).await },
        move |s, result| {
            let ticket = s.providers.finish_operation(operation, |p| {
                if result.is_ok() {
                    p.status = Some(if enabled {
                        "Account enabled."
                    } else {
                        "Account disabled."
                    });
                } else {
                    p.error = Some("Could not change this account. Refresh and try again.");
                }
                Reload::Accounts
            });
            dispatch_load(s, ticket);
        },
    );
}

fn new_account(s: &mut State) {
    s.providers.pending_edit = None;
    s.providers.confirm_remove = None;
    s.providers.definitions = true;
    s.providers.catalog_open = false;
    s.providers.search.clear();
    s.providers.error = None;
    s.providers.status = None;
    if s.providers.definition_rows.is_empty() {
        load_definitions(s);
    }
}

fn finish_definitions(
    providers: &mut Providers,
    generation: u64,
    result: Result<Vec<ProviderDefinition>, ()>,
) {
    if generation != providers.definitions_generation {
        return;
    }
    providers.definitions_loading = false;
    match result {
        Ok(definitions) => providers.definition_rows = definitions,
        Err(()) => providers.definitions_error = true,
    }
}

fn load_definitions(s: &mut State) {
    if !s.ready() {
        return;
    }
    s.providers.definitions_generation += 1;
    s.providers.definitions_loading = true;
    s.providers.definitions_error = false;
    let generation = s.providers.definitions_generation;
    s.task(
        |runtime| async move { runtime.provider_definitions().await.map_err(|_| ()) },
        move |s, result| finish_definitions(&mut s.providers, generation, result),
    );
}

fn open_catalog(s: &mut State) {
    s.providers.pending_edit = None;
    s.providers.confirm_remove = None;
    s.providers.catalog_open = true;
    s.providers.definitions = false;
    s.providers.catalog_search.clear();
    s.providers.catalog_visible = 40;
    if s.providers.catalog.is_none() {
        load_catalog(s);
    }
}

fn load_catalog(s: &mut State) {
    if !s.ready() {
        return;
    }
    s.providers.catalog_generation += 1;
    s.providers.catalog_loading = true;
    s.providers.catalog_error = false;
    let generation = s.providers.catalog_generation;
    s.task(
        |runtime| async move { runtime.provider_catalog().await.map_err(|_| ()) },
        move |s, result| {
            if generation != s.providers.catalog_generation {
                return;
            }
            s.providers.catalog_loading = false;
            match result {
                Ok(catalog) => s.providers.catalog = Some(catalog),
                Err(()) => s.providers.catalog_error = true,
            }
        },
    );
}

fn load_models(s: &mut State) {
    if !s.ready() {
        return;
    }
    let Some(mut ticket) = s.providers.begin_models() else {
        s.providers.error = Some("Choose an enabled account before finding its models.");
        return;
    };
    let id = std::mem::take(&mut ticket.id);
    let instance = std::mem::take(&mut ticket.instance);
    let revision = ticket.revision;
    s.task(
        move |runtime| async move {
            runtime
                .provider_models_if_current(&id, &instance, revision)
                .await
                .map_err(|_| ())
        },
        move |s, result| s.providers.finish_models(ticket, result),
    );
}

pub(crate) fn back(s: &mut State) -> bool {
    if s.providers.confirm_delete.take().is_some() || s.providers.confirm_remove.take().is_some() {
        return true;
    }
    if s.providers.list_active() {
        return false;
    }
    close_editor(s);
    true
}

fn close_editor(s: &mut State) {
    if s.providers.busy.is_some() {
        return;
    }
    s.providers.pending_edit = None;
    s.providers.editor_generation += 1;
    s.providers.editor = None;
    s.providers.definitions = false;
    s.providers.catalog_open = false;
    s.providers.confirm_delete = None;
    s.providers.error = None;
}

fn delete(s: &mut State) {
    if !s.ready() || s.providers.confirm_delete != Some(s.providers.editor_generation) {
        return;
    }
    let Some(editor) = s.providers.editor.as_ref().filter(|editor| !editor.stale) else {
        return;
    };
    let Some(revision) = editor.revision else {
        return;
    };
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    let generation = s.providers.editor_generation;
    let Some(operation) = s.providers.begin_operation() else {
        return;
    };
    s.providers.confirm_delete = None;
    if let Some(editor) = s.providers.editor.as_mut() {
        editor.key = TextEdit::new("").secure();
    }
    s.task(
        move |runtime| async move { runtime.delete_provider_if_current(&id, &instance, revision).await },
        move |s, result| {
            let ticket = s.providers.finish_operation(operation, |p| {
                if generation == p.editor_generation {
                    match &result {
                        Ok(true) => {
                            p.editor = None;
                            p.editor_generation += 1;
                            p.status = Some("Provider account deleted.");
                        }
                        Ok(false) => p.error = Some("That account no longer exists. Refresh the account list."),
                        Err(_) => p.error = Some("Could not delete this provider account. Refresh the account list before trying again."),
                    }
                }
                if matches!(result, Ok(true)) { Reload::Accounts } else { Reload::Idle }
            });
            dispatch_load(s, ticket);
        },
    );
}

fn select(s: &mut State) {
    if !s.ready() || s.providers.busy.is_some() {
        return;
    }
    let Some(account) = s.providers.chosen_account() else {
        s.providers.error = Some("Choose an enabled account that supports chat first.");
        return;
    };
    let id = identity(account);
    let revision = account.updated_at;
    let model = s.providers.model.text.trim().to_owned();
    if model.is_empty() {
        s.providers.error = Some("Enter the model you want to use for chat.");
        return;
    }
    let generation = s.providers.selection_generation;
    let Some(operation) = s.providers.begin_operation() else {
        return;
    };
    s.task(
        move |runtime| async move {
            let result = runtime.select_provider_if_current(&id, &model, revision).await;
            (result, id, model)
        },
        move |s, (result, id, model)| {
            let ticket = s.providers.finish_operation(operation, |p| {
                if generation == p.selection_generation && p.chosen == id && p.chosen_revision == Some(revision) {
                    match result {
                        Ok(()) => {
                            p.saved = ChatProviderSettings { active_provider: id.clone(), active_model: model.clone() };
                            p.chosen = id;
                            p.model.replace_text(model);
                            p.selection_dirty = false;
                            p.status = Some(CHAT_SAVED);
                        }
                        Err(_) => p.error = Some("Could not save the chat provider. Your selection is still here; try again."),
                    }
                }
                Reload::Idle
            });
            dispatch_load(s, ticket);
        },
    );
}

fn favorite_pair(record: &serde_json::Value) -> Option<(&str, &str)> {
    let provider = record.get("provider")?.as_str()?;
    let model = record.get("model")?.as_str()?;
    (!provider.trim().is_empty() && !model.trim().is_empty() && model.trim() != "*")
        .then_some((provider, model))
}

fn stage_favorite(s: &mut State, index: usize) {
    let p = &mut s.providers;
    let Some((provider, model)) = p
        .favorites
        .as_ref()
        .and_then(|settings| settings.favorites.get(index))
        .and_then(favorite_pair)
    else {
        return;
    };
    let Some(account) = p.chat_account(provider) else {
        p.error = Some(
            "This favorite’s account is unavailable for chat. Choose an enabled chat account instead.",
        );
        p.status = None;
        return;
    };
    let model = model.to_owned();
    p.choose(identity(account));
    p.model.replace_text(model);
    p.confirm_remove = None;
}

fn save_favorite(s: &mut State) {
    let p = &mut s.providers;
    let model = p.model.text.trim();
    let Some(row) = p
        .chosen_account()
        .filter(|_| !model.is_empty() && model != "*")
    else {
        p.error = Some("Choose an enabled account and a specific model first.");
        p.status = None;
        return;
    };
    // Retain a legacy family favorite only when it still resolves to this account.
    let mut provider = identity(row);
    let mut alias = p
        .account(&row.id)
        .filter(|resolved| resolved.instance_id == row.instance_id)
        .map(|_| row.id.clone());
    if let Some(settings) = &p.favorites {
        let has = |key: &str| {
            settings
                .favorites
                .iter()
                .any(|r| favorite_pair(r) == Some((key, model)))
        };
        if let Some(family) = &mut alias
            && !has(&provider)
            && has(family)
        {
            std::mem::swap(&mut provider, family);
        }
    }
    let model = model.to_owned();
    change_favorite(s, provider, model, alias, None);
}

fn remove_favorite(s: &mut State) {
    let Some(index) = s.providers.confirm_remove.take() else {
        return;
    };
    let Some(record) = s
        .providers
        .favorites
        .as_ref()
        .and_then(|settings| settings.favorites.get(index))
    else {
        return;
    };
    let Some((provider, model)) = favorite_pair(record) else {
        return;
    };
    let (provider, model, expected) = (provider.to_owned(), model.to_owned(), record.clone());
    change_favorite(s, provider, model, None, Some((index, expected)));
}

fn change_favorite(
    s: &mut State,
    provider: String,
    model: String,
    alias: Option<String>,
    remove_record: Option<(usize, serde_json::Value)>,
) {
    if !s.ready() || s.providers.favorites.is_none() {
        return;
    }
    let remove = remove_record.is_some();
    let Some(operation) = s.providers.begin_operation() else {
        return;
    };
    s.providers.confirm_remove = None;
    s.task(
        move |runtime| async move {
            runtime
                .update_favorites_checked(move |settings| {
                    let keys = |provider: &str| {
                        [
                            format!("{provider}::{model}"),
                            format!("{provider}:{model}"),
                        ]
                    };
                    let alternate = alias.as_deref().map(keys);
                    let keys = keys(&provider);
                    if let Some((index, expected)) = remove_record {
                        // A replacement may reuse the same id, provider and model before
                        // invalidation arrives. Reject it without touching the settings row.
                        if settings.favorites.get(index) != Some(&expected) {
                            return Err(SettingsError::Invalid);
                        }
                        settings.favorites.remove(index);
                        for key in keys {
                            if !settings.deleted_keys.contains(&key) {
                                settings.deleted_keys.push(key);
                            }
                        }
                        return Ok(());
                    }
                    settings.deleted_keys.retain(|key| {
                        !keys.contains(key)
                            && !alternate.as_ref().is_some_and(|other| other.contains(key))
                    });
                    let name = format!(
                        "{provider} ({})",
                        model.rsplit('/').next().unwrap_or_default()
                    );
                    if let Some(record) = settings
                        .favorites
                        .iter_mut()
                        .find(|r| favorite_pair(r) == Some((provider.as_str(), model.as_str())))
                    {
                        record["name"] = name.into();
                    } else {
                        settings.favorites.push(serde_json::json!({
                            "id": uuid::Uuid::new_v4().to_string(), "name": name,
                            "provider": provider, "model": model,
                        }));
                    }
                    Ok(())
                })
                .await
        },
        move |s, result| {
            let ticket = s.providers.finish_favorite(operation, remove, result);
            dispatch_load(s, ticket);
        },
    );
}

/// Stable per-prompt id: re-saving the same prompt replaces its row.
fn design_id(prompt: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in prompt.as_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("ming-design-{hash:016x}")
}

fn design_name(record: &serde_json::Value) -> &str {
    record
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

fn edit_design(s: &mut State, index: usize) {
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    let Some(record) = editor
        .designs
        .as_ref()
        .and_then(|list| list.get(index))
        .cloned()
    else {
        return;
    };
    let Some(id) = record.get("id").and_then(serde_json::Value::as_str) else {
        return;
    };
    let prompt = record
        .get("designPrompt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    editor.design_editing = Some(id.to_owned());
    editor.design_confirm = None;
    editor.design_error = None;
    editor.design_name.replace_text(design_name(&record));
    editor.design_prompt.replace_text(prompt);
}

fn new_design(s: &mut State) {
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    editor.design_editing = Some(String::new());
    editor.design_confirm = None;
    editor.design_error = None;
    editor.design_name = TextEdit::new("");
    editor.design_prompt = TextEdit::new("");
}

fn cancel_design(s: &mut State) {
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    editor.design_editing = None;
    editor.design_confirm = None;
    editor.design_error = None;
    editor.design_name = TextEdit::new("");
    editor.design_prompt = TextEdit::new("");
}

fn save_design(s: &mut State) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    if editor.design_loading {
        return;
    }
    let provider = editor.id.text.trim().to_owned();
    let prompt = editor.design_prompt.text.trim().to_owned();
    let name = editor.design_name.text.trim().to_owned();
    let editing = editor.design_editing.clone();
    if prompt.is_empty() || name.is_empty() {
        editor.design_error = Some("Enter a name and a design prompt.");
        return;
    }
    let id = editing
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| design_id(&prompt));
    editor.design_loading = true;
    editor.design_error = None;
    let record = serde_json::json!({
        "id": id,
        "name": name,
        "designPrompt": prompt,
    });
    s.task(
        move |runtime| async move { runtime.save_voice_design(&provider, record).await },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            editor.design_loading = false;
            match result {
                Ok(_) => {
                    editor.design_editing = None;
                    editor.design_confirm = None;
                    editor.design_name = TextEdit::new("");
                    editor.design_prompt = TextEdit::new("");
                    load_details(s);
                }
                Err(_) => editor.design_error = Some("Could not save this voice design."),
            }
        },
    );
}

fn confirm_design_delete(s: &mut State) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    let Some(id) = editor.design_confirm.take() else {
        return;
    };
    if editor.design_loading {
        return;
    }
    let provider = editor.id.text.trim().to_owned();
    editor.design_loading = true;
    editor.design_error = None;
    s.task(
        move |runtime| async move { runtime.delete_voice_design(&provider, &id).await },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            editor.design_loading = false;
            match result {
                Ok(true) => load_details(s),
                Ok(false) => {
                    editor.design_error = Some("That voice design is no longer saved.");
                    load_details(s);
                }
                Err(_) => editor.design_error = Some("Could not delete this voice design."),
            }
        },
    );
}

fn advanced(s: &mut State) {
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    editor.advanced = !editor.advanced;
    if !editor.advanced || editor.revision.is_none() || !s.ready() {
        return;
    }
    load_validation(s);
    load_details(s);
}

fn load_validation(s: &mut State) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    let Some(revision) = editor.revision.filter(|_| !editor.stale) else {
        return;
    };
    editor.validation_generation += 1;
    editor.validation_loading = true;
    editor.validation_error = None;
    editor.probe = None;
    let request = editor.validation_generation;
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    s.task(
        move |runtime| async move {
            runtime
                .provider_validation_if_current(&id, &instance, revision)
                .await
        },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            if request != editor.validation_generation {
                return;
            }
            editor.validation_loading = false;
            match result {
                Ok(validation) => editor.validation = Some(validation),
                Err(_) => {
                    editor.validation_error =
                        Some("Could not read the saved credential status. Refresh and try again.")
                }
            }
        },
    );
}

fn validate(s: &mut State, force: bool) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    let Some(revision) = editor
        .revision
        .filter(|_| editor.saved_enabled && !editor.stale)
    else {
        return;
    };
    editor.validation_generation += 1;
    editor.validation_loading = true;
    editor.validation_error = None;
    editor.probe = None;
    let request = editor.validation_generation;
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    s.task(
        move |runtime| async move {
            runtime
                .validate_provider_if_current(&id, &instance, force, revision)
                .await
                .map_err(|_| ())
        },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            if request != editor.validation_generation {
                return;
            }
            editor.validation_loading = false;
            match result {
                Ok(result) => editor.probe = Some(result),
                Err(()) => {
                    editor.validation_error = Some(
                        "Could not validate the saved account. Try again or refresh its status.",
                    )
                }
            }
        },
    );
}

fn validation_bypassed(editor: &Editor) -> bool {
    editor
        .probe
        .as_ref()
        .map(|result| result.bypassed)
        .unwrap_or_else(|| {
            editor
                .validation
                .as_ref()
                .and_then(|validation| validation.validation.as_ref())
                .is_some_and(|state| state.validation_bypassed)
        })
}

fn bypass(s: &mut State) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    if editor.validation_loading {
        return;
    }
    let enabled = !validation_bypassed(editor);
    let Some(revision) = editor
        .revision
        .filter(|_| !editor.stale && (!enabled || editor.saved_enabled))
    else {
        return;
    };
    editor.validation_generation += 1;
    editor.validation_loading = true;
    editor.validation_error = None;
    let request = editor.validation_generation;
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    s.task(
        move |runtime| async move {
            runtime
                .set_provider_validation_bypass_if_current(&id, &instance, enabled, revision)
                .await
                .map_err(|_| ())
        },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            if request != editor.validation_generation {
                return;
            }
            editor.validation_loading = false;
            match result {
                Ok(result) => editor.probe = Some(result),
                Err(()) => {
                    editor.validation_error =
                        Some("Could not change validation for this account. Refresh and try again.")
                }
            }
        },
    );
}

fn load_details(s: &mut State) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    let Some(revision) = editor.revision.filter(|_| !editor.stale) else {
        return;
    };
    editor.engine_generation += 1;
    editor.engine_loading = true;
    editor.engine_error = false;
    editor.capabilities_error = false;
    let request = editor.engine_generation;
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    s.task(
        move |runtime| async move {
            let capability_id =
                format!("{id}:{}", if instance.is_empty() { "*" } else { &instance });
            let capabilities = runtime
                .provider_capabilities(&capability_id)
                .await
                .map_err(|_| ());
            let engine = runtime
                .provider_engine_status_if_current(&id, &instance, revision)
                .await
                .map_err(|_| ());
            // Stock metadata and saved designs can still be inspected when
            // the adapter cannot synthesize in this build.
            let voices = if capabilities
                .as_ref()
                .is_ok_and(|caps| caps.speech || caps.availability != Availability::Supported)
            {
                use anima_runtime::provider_tools::ProviderToolsError;
                match runtime.provider_voices(&id).await {
                    Ok(voices) => Some(Ok(voices)),
                    Err(ProviderToolsError::Unavailable | ProviderToolsError::UnknownProvider) => {
                        None
                    }
                    Err(_) => Some(Err(())),
                }
            } else {
                None
            };
            let designs = if voices.is_some() {
                runtime.voice_designs(&id).await.ok()
            } else {
                None
            };
            (capabilities, engine, voices, designs)
        },
        move |s, (capabilities, engine, voices, designs)| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            if request != editor.engine_generation {
                return;
            }
            editor.engine_loading = false;
            editor.voices = voices;
            if editor.designs != designs {
                editor.designs = designs;
                editor.design_editing = None;
                editor.design_confirm = None;
                editor.design_name = TextEdit::new("");
                editor.design_prompt = TextEdit::new("");
            }
            match capabilities {
                Ok(capabilities) => editor.capabilities = Some(capabilities),
                Err(()) => editor.capabilities_error = true,
            }
            match engine {
                Ok(engine) => editor.engine = Some(engine),
                Err(()) => editor.engine_error = true,
            }
        },
    );
}

fn engine_action(s: &mut State, prepare: bool) {
    if !s.ready() {
        return;
    }
    let generation = s.providers.editor_generation;
    let Some(editor) = s.providers.editor.as_mut() else {
        return;
    };
    if editor.engine_loading || (prepare && !editor.saved_enabled) {
        return;
    }
    let Some(revision) = editor.revision.filter(|_| !editor.stale) else {
        return;
    };
    editor.engine_generation += 1;
    editor.engine_loading = true;
    editor.engine_error = false;
    let request = editor.engine_generation;
    let id = editor.id.text.clone();
    let instance = editor.instance_id.clone();
    s.task(
        move |runtime| async move {
            if prepare {
                runtime
                    .load_provider_engine_if_current(&id, &instance, revision)
                    .await
                    .map_err(|_| ())
            } else {
                runtime
                    .dispose_provider_engine_if_current(&id, &instance, revision)
                    .await
                    .map_err(|_| ())
            }
        },
        move |s, result| {
            if generation != s.providers.editor_generation {
                return;
            }
            let Some(editor) = s.providers.editor.as_mut() else {
                return;
            };
            if request != editor.engine_generation {
                return;
            }
            editor.engine_loading = false;
            match result {
                Ok(engine) => editor.engine = Some(engine),
                Err(()) => editor.engine_error = true,
            }
        },
    );
}

fn header(s: &State, title: &str, editor: bool) -> El {
    let mut header = row().w_full().min_h(44.0).center_y().gap(16.0);
    if !editor || s.providers.busy.is_none() {
        header = header.child(if editor {
            theme::button(
                &s.theme,
                "provider-editor-back",
                if s.providers.editor.is_some() {
                    "Cancel edit"
                } else {
                    "Back to accounts"
                },
                close_editor,
            )
        } else {
            theme::back(&s.theme)
        });
    }
    header.child(theme::title(&s.theme, title))
}

fn definitions(s: &State) -> El {
    let t = &s.theme;
    let query = s.providers.search.text.trim().to_lowercase();
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(header(s, "Add a provider account", true))
        .child(theme::hint(
            t,
            "Choose your provider, then give this account a name.",
        ))
        .child(theme::field(
            t,
            "provider-definition-search",
            "Find a provider",
            &s.providers.search,
            |s| &mut s.providers.search,
        ))
        .child(theme::button(
            t,
            "provider-custom",
            "Custom OpenAI-compatible endpoint",
            |s| s.providers.create("", ""),
        ));
    if s.providers.definitions_loading {
        body = body.child(
            theme::hint(t, "Loading provider choices…")
                .key("provider-definitions-loading")
                .role("status"),
        );
    }
    if s.providers.definitions_error {
        body = body
            .child(
                theme::hint(t, "Could not load provider choices.")
                    .key("provider-definitions-error")
                    .role("alert"),
            )
            .child(theme::button(
                t,
                "provider-definitions-retry",
                "Try again",
                load_definitions,
            ));
    }
    for definition in s
        .providers
        .definition_rows
        .iter()
        .filter(|definition| editable_definition(definition))
    {
        if !query.is_empty()
            && !definition.label.to_lowercase().contains(&query)
            && !definition.id.contains(&query)
        {
            continue;
        }
        let id = definition.id.clone();
        let base_url = definition.base_url.clone().unwrap_or_default();
        body = body.child(theme::button(
            t,
            &format!("provider-definition-{}", definition.id),
            &definition.label,
            move |s| {
                s.providers.create(&id, &base_url);
            },
        ));
    }
    body
}

fn catalog(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0)
        .child(header(s, "Model catalog", true))
        .child(theme::hint(t, "A reference catalog, not a check of which models your account can access. Find models in your account to check availability."))
        .child(theme::field_changed(t, "provider-catalog-search", "Search model catalog", &s.providers.catalog_search, |s| &mut s.providers.catalog_search, |s, _| s.providers.catalog_visible = 40));
    if s.providers.catalog_loading {
        body = body.child(
            theme::hint(t, "Loading model catalog…")
                .key("provider-catalog-loading")
                .role("status"),
        );
    } else {
        body = body.child(theme::button(
            t,
            "provider-catalog-refresh",
            "Refresh catalog",
            load_catalog,
        ));
    }
    if s.providers.catalog_error {
        body = body.child(
            theme::hint(t, "Could not load the model catalog. Try refreshing it.").role("alert"),
        );
    }
    if let Some(catalog) = &s.providers.catalog {
        body = body.child(
            theme::hint(t, &format!("Catalog {}", catalog.version)).key("provider-catalog-version"),
        );
        let query = s.providers.catalog_search.text.trim().to_lowercase();
        let mut found = false;
        let mut matching = catalog.models.iter().filter(|model| {
            model.enabled
                && (query.is_empty()
                    || model.model_id.to_lowercase().contains(&query)
                    || model.display_name.to_lowercase().contains(&query)
                    || model.platform.to_lowercase().contains(&query))
        });
        for model in matching.by_ref().take(s.providers.catalog_visible.max(40)) {
            found = true;
            let platform = catalog
                .platforms
                .iter()
                .find(|platform| platform.id == model.platform)
                .map(|platform| platform.name.as_str())
                .unwrap_or(&model.platform);
            body = body.child(
                col()
                    .key(format!(
                        "provider-catalog-model-{}:{}",
                        model.platform, model.model_id
                    ))
                    .w_full()
                    .padding(16.0)
                    .gap(8.0)
                    .radius(16.0)
                    .fill(t.surface)
                    .child(
                        text(if model.display_name.is_empty() {
                            model.model_id.as_str()
                        } else {
                            model.display_name.as_str()
                        })
                        .color(t.text)
                        .font(TextStyle::new(16.0, 500.0))
                        .wrap(),
                    )
                    .child(theme::hint(t, &format!("{platform} · {}", model.model_id))),
            );
        }
        if !found {
            body = body.child(theme::hint(t, "No catalog models match that search."));
        } else if matching.next().is_some() {
            body = body.child(theme::button(
                t,
                "provider-catalog-more",
                "Show more models",
                |s| s.providers.catalog_visible += 40,
            ));
        }
    }
    body
}

fn account_list(s: &State) -> El {
    let t = &s.theme;
    let busy = s.providers.busy.is_some();
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(header(s, "Providers", false));
    if !busy {
        body = body
            .child(
                row()
                    .gap(16.0)
                    .child(theme::primary(
                        t,
                        "providers-new",
                        "Add account",
                        new_account,
                    ))
                    .child(theme::button(t, "providers-reload", "Refresh", refresh)),
            )
            .child(theme::button(
                t,
                "providers-catalog",
                "Browse model catalog",
                open_catalog,
            ));
    }
    if s.providers.reload == Reload::Accounts {
        body = body.child(
            theme::hint(t, "Loading provider accounts…")
                .key("providers-loading")
                .role("status"),
        );
    }
    if s.providers.rows.is_empty()
        && s.providers.reload != Reload::Accounts
        && s.providers.load_error.is_none()
    {
        body = body.child(theme::hint(
            t,
            "Add a provider account to start chatting. Your API key stays private on this device.",
        ));
    }
    for account in &s.providers.rows {
        let key = identity(account);
        let chosen = !s.providers.selection_error
            && s.providers.chosen == key
            && s.providers.chosen_revision == Some(account.updated_at);
        let mut card = col()
            .key(format!("provider-account-{key}"))
            .w_full()
            .padding(16.0)
            .gap(8.0)
            .radius(16.0)
            .fill(t.surface)
            .border(1.0, if chosen { t.accent } else { t.border })
            .child(
                text(account_name(account))
                    .font(TextStyle::new(16.0, 500.0))
                    .color(t.text),
            )
            .child(theme::hint(
                t,
                &format!(
                    "{} · {}{}{}",
                    key,
                    if account.model.is_empty() {
                        "No default model"
                    } else {
                        &account.model
                    },
                    if account.is_primary {
                        " · Primary"
                    } else {
                        ""
                    },
                    if account.enabled {
                        " · Enabled"
                    } else {
                        " · Disabled"
                    }
                ),
            ));
        if let Some(updated) = crate::library::timestamp(account.updated_at) {
            card = card.child(theme::hint(t, &format!("Updated {updated}")));
        }
        if !busy && s.providers.load_error.is_none() {
            let id = account.id.clone();
            let instance = account.instance_id.clone().unwrap_or_default();
            let toggle = key.clone();
            let mut actions = col()
                .key(format!("account-actions-{}", account.updated_at))
                .w_full()
                .gap(8.0)
                .child(theme::button(
                    t,
                    &format!("provider-edit-{key}"),
                    "Edit account",
                    move |s| edit_provider(s, id.clone(), instance.clone()),
                ));
            actions = actions.child(theme::button(
                t,
                &format!("provider-toggle-{key}"),
                if account.enabled {
                    "Disable account"
                } else {
                    "Enable account"
                },
                move |s| toggle_enabled(s, &toggle),
            ));
            if !s.providers.selection_error && account.enabled && chat_eligible(account) {
                actions = actions.child(theme::button(
                    t,
                    &format!("provider-choose-{key}"),
                    if chosen {
                        "Selected for chat"
                    } else {
                        "Choose for chat"
                    },
                    move |s| s.providers.choose(key.clone()),
                ));
            }
            card = card.child(actions);
        }
        body = body.child(card);
    }
    if s.providers.selection_error {
        body = body.child(
            theme::hint(
                t,
                "Could not load the saved chat provider. Refresh to try again.",
            )
            .key("providers-selection-error")
            .role("alert"),
        );
    } else if s.providers.load_error.is_none()
        && (!s.providers.rows.is_empty() || !s.providers.saved.active_provider.is_empty())
    {
        let mut picker = col()
            .key("provider-chat-picker")
            .w_full()
            .padding(16.0)
            .gap(16.0)
            .radius(16.0)
            .fill(t.surface)
            .child(theme::title(t, "Chat provider"))
            .child(theme::hint(t, "Use for chat saves this account and model in your profile. It does not edit your character cards."));
        let selected = s.providers.account(&s.providers.chosen);
        if let Some(account) = selected {
            picker = picker.child(theme::hint(
                t,
                &format!("Selected account: {}", account_name(account)),
            ));
            if s.providers.chosen_revision != Some(account.updated_at) {
                picker = picker.child(
                    theme::hint(t, "This account changed. Choose it again before using it.")
                        .role("alert"),
                );
            } else if !account.enabled {
                picker = picker.child(theme::hint(
                    t,
                    "This account is disabled. Enable it or choose another account.",
                ));
            } else if !chat_eligible(account) {
                picker = picker.child(theme::hint(
                    t,
                    "This account is not available for chat. Choose another account.",
                ));
            }
        } else if !s.providers.chosen.is_empty() {
            picker = picker.child(
                theme::hint(
                    t,
                    "This chat account is unavailable. Choose another account to use for chat.",
                )
                .key("provider-chat-unavailable")
                .role("alert"),
            );
        } else {
            picker = picker.child(theme::hint(t, "Choose an account above."));
        }
        if busy {
            picker = picker.child(
                theme::hint(t, "Saving changes…")
                    .key("provider-selection-saving")
                    .role("status"),
            );
        } else if selected.is_some() || s.providers.chosen.is_empty() {
            picker = picker
                .child(theme::field_changed(
                    t,
                    "provider-chat-model",
                    "Model for chat",
                    &s.providers.model,
                    |s| &mut s.providers.model,
                    |s, _| s.providers.selection_changed(),
                ))
                .child(theme::hint(t, "Enter the model ID from your provider, or find its available models. Your saved model is kept even when it is not listed."));
            let mut actions = col()
                .key(format!(
                    "selection-actions-{}-{}",
                    s.providers.selection_generation, s.providers.models_generation
                ))
                .w_full()
                .gap(16.0);
            if s.providers.models_loading {
                actions = actions.child(
                    theme::hint(t, "Finding models…")
                        .key("provider-models-loading")
                        .role("status"),
                );
            } else {
                actions = actions.child(theme::button(
                    t,
                    "provider-load-models",
                    "Find models",
                    load_models,
                ));
            }
            if s.providers.models_error {
                actions = actions.child(theme::hint(t, "Could not find models for this account. Your saved model has not been changed.").key("provider-models-error").role("alert"));
            }
            if s.providers.models_known && s.providers.models.is_empty() {
                actions = actions.child(theme::hint(
                    t,
                    "This provider returned no models. You can enter a model ID above.",
                ));
            }
            for model in &s.providers.models {
                let id = model.id.clone();
                let mut choice = col()
                    .key(format!("provider-model-row-{}", model.id))
                    .gap(8.0)
                    .child(theme::button(
                        t,
                        &format!("provider-model-choice-{}", model.id),
                        &model.id,
                        move |s| {
                            s.providers.model.replace_text(&id);
                            s.providers.selection_changed();
                        },
                    ));
                if let Some(owner) = &model.owned_by {
                    choice = choice.child(
                        theme::hint(t, owner).key(format!("provider-model-owner-{}", model.id)),
                    );
                }
                actions = actions.child(choice);
            }
            actions = actions.child(theme::primary(
                t,
                "provider-use-chat",
                "Use for chat",
                select,
            ));
            if s.providers.favorites.is_some() {
                actions = actions.child(theme::button(
                    t,
                    "provider-favorite-save",
                    "Save as favorite",
                    save_favorite,
                ));
            }
            picker = picker.child(actions);
        }
        body = body.child(picker);
    }
    body = body.child(theme::title(t, "Favorite models"));
    if let Some(settings) = &s.providers.favorites {
        if !busy {
            if !settings
                .favorites
                .iter()
                .any(|record| favorite_pair(record).is_some())
            {
                body = body.child(theme::hint(t, "No favorite models yet."));
            }
            for (index, record) in settings.favorites.iter().enumerate() {
                let Some((provider, model)) = favorite_pair(record) else {
                    continue;
                };
                let label = s
                    .providers
                    .account(provider)
                    .map(account_name)
                    .unwrap_or(provider);
                let mut favorite = col()
                    .key(format!(
                        "favorite-{}-{index}",
                        s.providers.favorites_generation
                    ))
                    .w_full()
                    .gap(8.0)
                    .padding(16.0)
                    .radius(16.0)
                    .fill(t.surface)
                    .child(theme::hint(t, &format!("Favorite · {label} · {model}")));
                if let Some(name) = record
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    favorite = favorite.child(theme::hint(t, name));
                }
                if provider != label {
                    favorite = favorite.child(theme::hint(t, &format!("{provider} · {model}")));
                }
                if s.providers.confirm_remove == Some(index) {
                    favorite = favorite
                        .child(theme::hint(
                            t,
                            "Remove this favorite? Your chat selection will not change.",
                        ))
                        .child(theme::button(
                            t,
                            "provider-favorite-cancel",
                            "Keep favorite",
                            |s| s.providers.confirm_remove = None,
                        ))
                        .child(theme::primary(
                            t,
                            "provider-favorite-confirm",
                            "Remove favorite",
                            remove_favorite,
                        ));
                } else {
                    if !s.providers.selection_error
                        && s.providers.load_error.is_none()
                        && s.providers.chat_account(provider).is_some()
                    {
                        favorite = favorite.child(theme::button(
                            t,
                            &format!("provider-favorite-{index}"),
                            "Choose model",
                            move |s| stage_favorite(s, index),
                        ));
                    } else {
                        favorite = favorite.child(theme::hint(
                            t,
                            "This favorite’s account is unavailable for chat.",
                        ));
                    }
                    favorite = favorite.child(theme::button(
                        t,
                        &format!("provider-favorite-remove-{index}"),
                        "Remove favorite…",
                        move |s| s.providers.confirm_remove = Some(index),
                    ));
                }
                body = body.child(favorite);
            }
        }
    } else if s.providers.reload != Reload::Accounts && s.providers.load_error.is_none() {
        body = body.child(
            theme::hint(t, "Could not load favorites. Refresh to try again.")
                .key("providers-favorites-error")
                .role("alert"),
        );
    }
    body
}

// Only the explicit chat discovery action can claim a verified connection.
// Other adapters can pass configuration validation without a network request.
pub(crate) fn validation_feedback(s: &State, probe: &ValidationResult, connection: bool) -> El {
    let t = &s.theme;
    if probe.bypassed {
        return theme::hint(
            t,
            "Validation was bypassed. This is not a successful provider check.",
        )
        .role("status");
    }
    if connection && probe.cached {
        return theme::hint(t, "Saved result only. The connection was not tested.").role("status");
    }
    if probe.valid && probe.validated {
        return theme::hint(
            t,
            if connection {
                "Connection verified. The saved account responded to model discovery."
            } else {
                "The saved account passed validation."
            },
        )
        .role("status");
    }
    let message = if connection {
        "Connection failed:"
    } else {
        "The saved account did not pass validation."
    };
    match probe.reason {
        Some(reason) => theme::hint(t, &format!("{message} {reason}")),
        None => theme::hint(t, "The saved account did not pass validation."),
    }
    .role("alert")
}

fn editor_view(s: &State, editor: &Editor) -> El {
    let t = &s.theme;
    let mut body = col()
        .key("provider-editor")
        .w_full()
        .gap(16.0)
        .child(header(
            s,
            if editor.revision.is_some() {
                "Edit provider account"
            } else {
                "New provider account"
            },
            true,
        ));
    if s.providers.busy.is_some() {
        return body.child(
            theme::hint(t, "Saving changes…")
                .key("provider-saving")
                .role("status"),
        );
    }
    if editor.revision.is_some() {
        let instance = if editor.instance_id.is_empty() {
            "*"
        } else {
            &editor.instance_id
        };
        body = body.child(
            theme::hint(t, &format!("Provider: {}:{instance}", editor.id.text))
                .key("provider-editor-account"),
        );
    } else {
        body = body.child(theme::field(
            t,
            "provider-id",
            "Provider ID",
            &editor.id,
            |s| &mut s.providers.editor.as_mut().unwrap().id,
        ));
        if let Some(definition) = s
            .providers
            .definition_rows
            .iter()
            .find(|d| d.id == editor.id.text.trim())
        {
            let required = definition
                .credentials
                .iter()
                .filter(|field| field.required)
                .map(|field| field.label.as_str())
                .collect::<Vec<_>>();
            if !required.is_empty() {
                body = body.child(
                    theme::hint(t, &format!("Required for use: {}", required.join(", ")))
                        .key("provider-required-fields"),
                );
            }
        }
    }
    body = body
        .child(theme::field(
            t,
            "provider-label",
            "Account label",
            &editor.label,
            |s| &mut s.providers.editor.as_mut().unwrap().label,
        ))
        .child(theme::field(
            t,
            "provider-model",
            "Default model",
            &editor.model,
            |s| &mut s.providers.editor.as_mut().unwrap().model,
        ))
        .child(theme::field(
            t,
            "provider-base-url",
            "Base URL",
            &editor.base_url,
            |s| &mut s.providers.editor.as_mut().unwrap().base_url,
        ));
    if editor.stale {
        return body.child(theme::hint(t, "This saved account changed or was removed. Your draft has not been applied. Cancel this edit and reopen the account.").key("provider-stale").role("alert"));
    }
    let primary_blocked = s.providers.blocked_families.contains(editor.id.text.trim());
    body = body.child(col().w_full().gap(8.0)
            .child(theme::hint(t, "API key (write-only)"))
            .child(text_input(&editor.key, TextStyle::new(14.0, 400.0)).key("provider-key")
                .label("API key (write-only)").secure().w_full().h(48.0).px(12.0)
                .color(t.text).fill(t.surface).radius(12.0).border(1.0, t.border).focus_border(t.accent)
                .on_edit(|s: &mut State| &mut s.providers.editor.as_mut().unwrap().key)))
        .child(theme::hint(t, "Leave the key blank to keep the existing one. A new key replaces it and is cleared from this form before saving."))
        .child(theme::button(t, "provider-enabled", if editor.enabled { "Account enabled" } else { "Account disabled" }, |s| {
            if let Some(editor) = s.providers.editor.as_mut() { editor.enabled = !editor.enabled; }
        }))
        .child(theme::button(t, "provider-primary", if editor.primary { "Primary account: on" } else { "Primary account: off" }, |s| {
            if let Some(editor) = s.providers.editor.as_mut() { editor.primary = !editor.primary; }
        }).disabled(primary_blocked && !editor.primary));
    if primary_blocked {
        body = body.child(theme::hint(t, "This provider’s saved primary account is unavailable. Leave Primary off and choose this account directly."));
    }
    body = body.child(theme::button(
        t,
        "provider-advanced",
        if editor.advanced {
            "Hide advanced details"
        } else {
            "Advanced details"
        },
        advanced,
    ));
    if editor.advanced {
        body = body.child(theme::hint(t, "Primary applies only to this provider family. Deleting a primary does not promote another account."));
        if let Some(capabilities) = &editor.capabilities {
            body = body.child(theme::hint(
                t,
                &format!(
                    "Client supports: {}{}{}{}{}{}",
                    if capabilities.chat {
                        "chat"
                    } else {
                        "no chat client"
                    },
                    if capabilities.streaming {
                        ", streaming"
                    } else {
                        ""
                    },
                    if capabilities.tools {
                        ", tool calls"
                    } else {
                        ""
                    },
                    if capabilities.models {
                        ", model discovery"
                    } else {
                        ""
                    },
                    if capabilities.speech { ", speech" } else { "" },
                    if capabilities.transcription {
                        ", transcription"
                    } else {
                        ""
                    }
                ),
            ));
            match &capabilities.availability {
                Availability::Supported => {}
                Availability::FeatureDisabled => {
                    body = body.child(theme::hint(t, "This client is not enabled in this build."))
                }
                Availability::Unavailable => {
                    body = body.child(theme::hint(
                        t,
                        "This client is not available on this device.",
                    ))
                }
            }
        }
        if editor.capabilities_error {
            body = body.child(theme::hint(
                t,
                "Could not read this provider's capabilities.",
            ));
        }
        if let Some(voices) = &editor.voices {
            match voices {
                Ok(catalog) if catalog.voices.is_empty() => {
                    body = body.child(theme::hint(t, "No local voice metadata is available."));
                }
                Ok(catalog) => {
                    body = body.child(theme::hint(t, "Known voices and saved designs"));
                    for voice in &catalog.voices {
                        body =
                            body.child(theme::hint(t, &format!("{} · {}", voice.name, voice.id)));
                    }
                }
                Err(()) => {
                    body = body.child(
                        theme::hint(t, "Could not read voices and saved designs.").role("alert"),
                    )
                }
            }
        }
        if let Some(designs) = &editor.designs {
            body = body.child(theme::hint(t, "Saved voice designs"));
            for (index, record) in designs.iter().enumerate() {
                let Some(id) = record
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_owned)
                else {
                    continue;
                };
                let id = id.as_str();
                let owned_id = id.to_owned();
                let name = design_name(record);
                let label = if name.is_empty() { id } else { name };
                let mut row = col()
                    .key(format!("provider-design-{index}"))
                    .w_full()
                    .gap(8.0)
                    .child(theme::hint(t, &format!("{label} · {id}")));
                if editor.design_confirm == Some(id.to_owned()) {
                    row = row
                        .child(theme::hint(
                            t,
                            "Delete this voice design? Speech selection using it will stop working.",
                        ))
                        .child(theme::button(
                            t,
                            "provider-design-cancel",
                            "Keep design",
                            |s| {
                                if let Some(editor) = s.providers.editor.as_mut() {
                                    editor.design_confirm = None;
                                }
                            },
                        ))
                        .child(theme::primary(
                            t,
                            "provider-design-confirm",
                            "Delete design",
                            confirm_design_delete,
                        ));
                } else if editor.design_editing.as_deref() == Some(id) {
                    row = row
                        .child(theme::hint(
                            t,
                            "Editing this design. Change its name or prompt and save.",
                        ))
                        .child(theme::button(
                            t,
                            "provider-design-editing-cancel",
                            "Cancel edit",
                            cancel_design,
                        ));
                } else {
                    row = row.child(theme::button(
                        t,
                        &format!("provider-design-edit-{index}"),
                        "Edit design",
                        move |s| edit_design(s, index),
                    ));
                    row = row.child(theme::button(
                        t,
                        &format!("provider-design-delete-{index}"),
                        "Delete design…",
                        move |s| {
                            if let Some(editor) = s.providers.editor.as_mut() {
                                editor.design_confirm = Some(owned_id.clone());
                                editor.design_editing = None;
                                editor.design_error = None;
                            }
                        },
                    ));
                }
                body = body.child(row);
            }
            if let Some(message) = editor.design_error {
                body = body.child(
                    theme::hint(t, message)
                        .key("provider-design-error")
                        .role("alert"),
                );
            }
            match &editor.design_editing {
                Some(_) => {
                    body = body.child(theme::field(
                        t,
                        "provider-design-name",
                        "Design name",
                        &editor.design_name,
                        |s| &mut s.providers.editor.as_mut().unwrap().design_name,
                    ));
                    body = body.child(theme::field(
                        t,
                        "provider-design-prompt",
                        "Design prompt",
                        &editor.design_prompt,
                        |s| &mut s.providers.editor.as_mut().unwrap().design_prompt,
                    ));
                    body = body.child(
                        theme::primary(
                            t,
                            "provider-design-save",
                            if editor.design_loading {
                                "Saving design…"
                            } else {
                                "Save design"
                            },
                            save_design,
                        )
                        .disabled(editor.design_loading),
                    );
                    body = body.child(theme::button(
                        t,
                        "provider-design-cancel-edit",
                        "Discard design edit",
                        cancel_design,
                    ));
                }
                None => {
                    body = body.child(theme::button(
                        t,
                        "provider-design-new",
                        "New voice design",
                        new_design,
                    ));
                }
            }
            body = body.child(theme::hint(
                t,
                "Saved designs are added to this provider's voice list for speech selection.",
            ));
        }
        if editor.revision.is_some() {
            if let Some(row) = s.providers.rows.iter().find(|row| {
                row.id == editor.id.text
                    && row.instance_id.as_deref().unwrap_or_default() == editor.instance_id
            }) {
                let keys = match (!row.base_url.is_empty(), !row.model.is_empty()) {
                    (true, true) => "Base URL, model",
                    (true, false) => "Base URL",
                    (false, true) => "model",
                    (false, false) => "none",
                };
                body = body.child(theme::hint(
                    t,
                    &format!(
                        "{} · {} · Saved fields: {keys}",
                        row.kind,
                        if row.enabled { "Enabled" } else { "Disabled" }
                    ),
                ));
            }
            body = body.child(theme::hint(t, "Validation and engine actions use the last saved configuration, not unsaved changes in this form."));
            if editor.validation_loading {
                body = body.child(theme::hint(t, "Checking provider status…").role("status"));
            } else {
                if let Some(message) = editor.validation_error {
                    body = body.child(
                        theme::hint(t, message)
                            .key("provider-validation-error")
                            .role("alert"),
                    );
                } else if let Some(probe) = &editor.probe {
                    body = body.child(
                        validation_feedback(s, probe, false).key("provider-validation-result"),
                    );
                    if probe.cached {
                        body = body.child(theme::hint(t, "Showing a saved validation result."));
                    }
                } else if let Some(validation) = &editor.validation {
                    body = body.child(theme::hint(
                        t,
                        if validation.has_credentials {
                            "A credential is stored for this account."
                        } else {
                            "No stored credential was detected for this account."
                        },
                    ));
                    body = body.child(theme::hint(t, match &validation.validation {
                        Some(state) if state.validated => "The last saved configuration has a recorded successful validation.",
                        Some(state) if state.validation_bypassed => "Validation was bypassed for the last saved configuration.",
                        _ => "There is no current successful validation. Saving an account does not test its credentials.",
                    }));
                }
                body = body.child(theme::button(
                    t,
                    "provider-validation-refresh",
                    "Refresh saved credential status",
                    load_validation,
                ));
                if editor.saved_enabled {
                    body = body
                        .child(theme::button(
                            t,
                            "provider-validate",
                            "Validate saved account",
                            |s| validate(s, false),
                        ))
                        .child(theme::button(
                            t,
                            "provider-validate-force",
                            "Recheck saved account",
                            |s| validate(s, true),
                        ));
                }
                if editor.validation_error.is_none()
                    && (editor.saved_enabled || validation_bypassed(editor))
                {
                    body = body.child(theme::button(
                        t,
                        "provider-validation-bypass",
                        if validation_bypassed(editor) {
                            "Require validation"
                        } else {
                            "Skip validation for this saved account"
                        },
                        bypass,
                    ));
                }
            }
            if editor.id.text == "whisper-local" {
                body = body.child(theme::hint(t, "Choose a Whisper download in Settings → Local inference, or enter your own file path in Voice → Listening. Preparing this engine never downloads a model.").key("provider-whisper-downloads"));
            }
            if editor.engine_loading {
                body = body.child(
                    theme::hint(t, "Reading or updating the provider engine…")
                        .key("provider-engine-loading")
                        .role("status"),
                );
            } else {
                if editor.engine_error {
                    body = body.child(theme::hint(t, "Could not update the provider engine. Refresh its status before trying again."));
                } else if let Some(engine) = &editor.engine {
                    let lifecycle = editor
                        .capabilities
                        .as_ref()
                        .is_some_and(|capabilities| capabilities.lifecycle);
                    if engine.disposed {
                        body = body.child(theme::hint(t, "The retained engine was released."));
                    }
                    match &engine.state {
                        EngineState::Remote => body = body.child(theme::hint(t, "This account uses a remote provider; there is no local engine to prepare.")),
                        EngineState::Unloaded if lifecycle && editor.saved_enabled => body = body.child(theme::button(t, "provider-engine-prepare", "Prepare engine", |s| engine_action(s, true))),
                        EngineState::Unloaded if lifecycle => body = body.child(theme::hint(t, "Enable this account before preparing its engine.")),
                        EngineState::Unloaded => body = body.child(theme::hint(t, "This provider has no separately managed engine.")),
                        EngineState::Prepared => {
                            body = body.child(theme::hint(t, "Engine prepared. Model assets are loaded when inference needs them."));
                            if lifecycle {
                                body = body.child(theme::button(t, "provider-engine-dispose", "Release engine", |s| engine_action(s, false)));
                            }
                        }
                        EngineState::FeatureDisabled => body = body.child(theme::hint(t, "This build does not include the local engine.")),
                        EngineState::Unavailable => body = body.child(theme::hint(t, "This engine is not available on this device.")),
                    }
                }
                body = body.child(theme::button(
                    t,
                    "provider-engine-refresh",
                    "Refresh engine status",
                    load_details,
                ));
            }
        }
    }
    body = body.child(
        theme::primary(t, "provider-save", "Save account", save)
            .disabled(primary_blocked && editor.primary),
    );
    if editor.revision.is_some() {
        body = body.child(theme::button(
            t,
            "provider-delete",
            "Delete account…",
            |s| {
                s.providers.confirm_delete = Some(s.providers.editor_generation);
            },
        ));
    }
    body
}

fn confirmation(s: &State) -> El {
    let t = &s.theme;
    let editor = s.providers.editor.as_ref().unwrap();
    let instance = if editor.instance_id.is_empty() {
        "*"
    } else {
        &editor.instance_id
    };
    let name = format!("{}:{instance}", editor.id.text);
    let dialog = col()
        .key("provider-delete-dialog")
        .role("dialog")
        .label("Delete provider account?")
        .w_full()
        .max_w(440.0)
        .padding(24.0)
        .gap(16.0)
        .radius(24.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .modal_tx(true, |s: &mut State, _| s.providers.confirm_delete = None)
        .on_escape(|s: &mut State, _| s.providers.confirm_delete = None)
        .focus_return("provider-delete")
        .child(theme::title(t, "Delete this account?"))
        .child(theme::hint(
            t,
            &format!("Delete {name}? This cannot be undone. Other accounts will not be deleted."),
        ))
        .child(theme::button(
            t,
            "provider-delete-cancel",
            "Keep account",
            |s| s.providers.confirm_delete = None,
        ))
        .child(theme::primary(
            t,
            "provider-delete-confirm",
            "Delete account",
            delete,
        ));
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(16.0)
        .center()
        .fill(rune::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.35,
        })
        .key(format!("delete-account-{}", s.providers.editor_generation))
        .child(dialog)
}

pub(crate) fn view(s: &State, _: &mut Cx<State>) -> El {
    let mut body = if let Some(editor) = &s.providers.editor {
        col()
            .key(format!("account-editor-{}", s.providers.editor_generation))
            .w_full()
            .child(editor_view(s, editor))
    } else if s.providers.definitions {
        definitions(s)
    } else if s.providers.catalog_open {
        catalog(s)
    } else {
        account_list(s)
    };
    if let Some(error) = s.providers.error {
        body = body.child(
            text(error)
                .key("provider-error")
                .role("alert")
                .color(s.theme.danger)
                .font(TextStyle::new(14.0, 400.0))
                .wrap(),
        );
    }
    if let Some(error) = s.providers.load_error {
        body = body.child(
            text(error)
                .key("providers-load-error")
                .role("alert")
                .color(s.theme.danger)
                .font(TextStyle::new(14.0, 400.0))
                .wrap(),
        );
    }
    if let Some(status) = s.providers.status {
        body = body.child(
            theme::hint(&s.theme, status)
                .key("provider-status")
                .role("status"),
        );
    }
    let mut root = col().w_full().h_full().min_h(0.0).fill(s.theme.bg).child(
        col()
            .key("providers-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(16.0)
            .scroll(ScrollSpec::default())
            .child(body),
    );
    if s.providers.confirm_delete == Some(s.providers.editor_generation) {
        root = root.child(confirmation(s));
    }
    root
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(instance: &str, model: &str) -> ProviderInfo {
        ProviderInfo {
            id: "openai".into(),
            kind: "open-ai-compatible".into(),
            instance_id: Some(instance.into()),
            label: Some(instance.into()),
            model: model.into(),
            base_url: String::new(),
            enabled: true,
            updated_at: 0,
            is_primary: false,
            config: json!({}),
        }
    }

    #[test]
    fn unavailable_provider_list_explains_failure_and_retries_on_the_active_profile() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = anima_runtime::Runtime::open(paths).unwrap();
        let old = runtime.handle();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        executor.block_on(runtime.shutdown()).unwrap();
        let result = executor
            .block_on(old.provider_definitions())
            .map_err(|_| ());
        let size = (860.0, 1100.0);
        let mut ui = crate::test_app("providers", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        ui.frame(0.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ui.state.runtime_handle().is_none() {
            assert!(std::time::Instant::now() < deadline);
            ui.frame(1.0 / 60.0);
            std::thread::yield_now();
        }
        assert!(ui.state.providers.definition_rows.is_empty());
        assert!(!ui.state.providers.definitions_loading);
        assert_eq!(ui.state.providers.definitions_generation, 0);
        ui.update(|s, _| {
            s.providers.definitions = true;
            let generation = s.providers.definitions_generation;
            finish_definitions(&mut s.providers, generation, result);
        });
        ui.frame(0.0);
        let failed = ui.accessibility_json().to_string();
        assert!(failed.contains("Could not load provider choices."));
        assert!(!failed.contains(directory.path().to_str().unwrap()));
        assert!(!failed.contains("provider-definition-openai"));
        assert!(ui.find("provider-definitions-loading").is_none());
        ui.click("provider-definitions-retry");
        while ui.state.providers.definitions_loading {
            assert!(std::time::Instant::now() < deadline);
            ui.frame(1.0 / 60.0);
            std::thread::yield_now();
        }
        let restored = ui.accessibility_json().to_string();
        assert!(restored.contains("provider-definition-openai"));
        assert!(!restored.contains("provider-definitions-error"));
        assert!(!restored.contains("provider-definitions-retry"));
    }

    #[test]
    fn failed_save_keeps_editable_draft_but_never_restores_submitted_password() {
        let mut providers = Providers::default();
        providers.open(row("work", "old-model"));
        let editor = providers.editor.as_mut().unwrap();
        editor.label.replace_text("Research");
        editor.model.replace_text("corrected-model");
        editor.key.replace_text("sk-once-only-canary");
        assert!(!format!("{:?}", editor.key).contains("sk-once-only-canary"));
        let request = providers.prepare_save().unwrap();
        assert_eq!(request.edit.api_key.as_deref(), Some("sk-once-only-canary"));
        assert!(providers.editor.as_ref().unwrap().key.text.is_empty());
        assert!(
            providers.prepare_save().is_none(),
            "a second submission must not dispatch"
        );
        assert!(
            providers
                .finish_save(
                    request.operation,
                    request.editor,
                    Err(ProviderError::Storage),
                )
                .is_none()
        );
        let editor = providers.editor.as_ref().unwrap();
        assert_eq!(editor.label.text, "Research");
        assert_eq!(editor.model.text, "corrected-model");
        assert!(editor.key.text.is_empty());
        assert!(providers.error.is_some());
        assert!(providers.status.is_none());
        assert!(!format!("{:?}", editor.key).contains("sk-once-only-canary"));
        let retry = providers.prepare_save().unwrap();
        assert_eq!(retry.edit.model, "corrected-model");
        assert!(retry.edit.api_key.is_none());
    }

    #[test]
    fn late_save_failure_does_not_relabel_or_error_a_new_editor() {
        let mut providers = Providers::default();
        providers.open(row("work", "work-model"));
        let request = providers.prepare_save().unwrap();
        providers.open(row("personal", "personal-model"));
        assert!(
            providers
                .finish_save(
                    request.operation,
                    request.editor,
                    Err(ProviderError::Storage),
                )
                .is_none()
        );
        assert_eq!(providers.editor.as_ref().unwrap().instance_id, "personal");
        assert_eq!(
            providers.editor.as_ref().unwrap().model.text,
            "personal-model"
        );
        assert!(providers.error.is_none());
        assert!(providers.busy.is_none());
    }

    #[test]
    fn model_results_are_scoped_to_the_selected_account_and_latest_request() {
        let mut providers = Providers::default();
        providers.rows = vec![
            row("work", "work-default"),
            row("personal", "personal-default"),
        ];
        providers.choose("openai:work".into());
        let work = providers.begin_models().unwrap();
        providers.choose("openai:personal".into());
        let personal = providers.begin_models().unwrap();
        providers.finish_models(work.clone(), Err(()));
        assert!(providers.models_loading);
        assert!(!providers.models_error);
        providers.finish_models(
            personal,
            Ok(vec![ProviderModel {
                id: "personal-model".into(),
                owned_by: Some("openai".into()),
            }]),
        );
        providers.model.replace_text("personal-model");
        providers.finish_models(
            work,
            Ok(vec![ProviderModel {
                id: "stale-work-model".into(),
                owned_by: None,
            }]),
        );
        assert!(!providers.models_loading);
        assert_eq!(
            providers
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["personal-model"]
        );
        assert_eq!(providers.chosen, "openai:personal");
        assert_eq!(providers.model.text, "personal-model");
    }

    #[test]
    fn late_openai_failure_does_not_replace_groq_choices_or_show_an_error() {
        let mut groq = row("work", "");
        groq.id = "groq".into();
        let mut providers = Providers {
            rows: vec![row("work", "model-a"), groq],
            ..Default::default()
        };
        providers.choose("openai:work".into());
        let old = providers.begin_models().unwrap();
        providers.choose("groq:work".into());
        assert!(providers.model.text.is_empty());
        let latest = providers.begin_models().unwrap();
        providers.finish_models(
            latest,
            Ok(vec![ProviderModel {
                id: "picked-model".into(),
                owned_by: None,
            }]),
        );
        providers.finish_models(old, Err(()));
        assert_eq!(providers.chosen, "groq:work");
        assert!(!providers.models_loading);
        assert!(!providers.models_error);
        assert_eq!(providers.models[0].id, "picked-model");
        assert!(providers.model.text.is_empty());
    }

    #[test]
    fn discovering_models_keeps_an_unlisted_saved_choice_and_empty_refresh_clears_old_results() {
        let mut providers = Providers::default();
        providers.rows = vec![row("work", "work-default")];
        providers.choose("openai:work".into());
        providers.model.replace_text("saved-unlisted-model");
        let first = providers.begin_models().unwrap();
        providers.finish_models(
            first,
            Ok(vec![ProviderModel {
                id: "discovered-model".into(),
                owned_by: None,
            }]),
        );
        assert_eq!(providers.model.text, "saved-unlisted-model");
        let refresh = providers.begin_models().unwrap();
        providers.finish_models(refresh, Ok(Vec::new()));
        assert!(providers.models.is_empty());
        assert_eq!(providers.model.text, "saved-unlisted-model");
        assert!(!providers.models_loading);
    }

    #[test]
    fn failed_favorite_resumes_interrupted_account_read_without_losing_the_model_draft() {
        let mut p = Providers::default();
        p.rows = vec![row("work", "original"), row("retired", "retired-model")];
        p.choose("openai:work".into());
        p.model.replace_text("draft-model");
        let stale = p.begin_load(Reload::Selection).unwrap();
        let interrupted = p.begin_load(Reload::Accounts).unwrap();
        let operation = p.begin_operation().unwrap();
        // No second invalidation: a failed favorite write publishes no change.
        let resumed = p
            .finish_favorite(operation, false, Err(SettingsError::Storage))
            .unwrap();
        p.finish_load(interrupted, Err("obsolete read failure"));
        let rows = vec![row("work", "changed"), row("home", "home-model")];
        p.finish_load(
            resumed,
            Ok(Loaded {
                accounts: resumed.accounts.then_some(ProviderListing {
                    accounts: rows,
                    ..Default::default()
                }),
                saved: Some(ChatProviderSettings {
                    active_provider: "openai:home".into(),
                    active_model: "outside-choice".into(),
                }),
                favorites: Some(ModelFavoritesSettings::default()),
            }),
        );
        p.finish_load(
            stale,
            Ok(Loaded {
                accounts: None,
                saved: Some(ChatProviderSettings {
                    active_provider: "openai:retired".into(),
                    active_model: "superseded".into(),
                }),
                favorites: None,
            }),
        );
        assert_eq!(p.chat_account("openai:home").unwrap().model, "home-model");
        assert!(p.chat_account("openai:retired").is_none());
        assert_eq!(p.chosen, "openai:work");
        assert_eq!(p.model.text, "draft-model");
        assert_eq!(p.saved.active_provider, "openai:home");
        assert!(
            p.error
                .is_some_and(|error| error.contains("Could not update favorites"))
        );
        assert!(p.load_error.is_none());
    }

    #[test]
    fn selection_arriving_during_favorite_save_rebases_the_picker_and_rejects_late_models() {
        let mut p = Providers::default();
        p.rows = vec![row("work", "work-model"), row("home", "home-model")];
        p.chosen = "openai:work".into();
        p.chosen_revision = Some(0);
        p.model.replace_text("work-model");
        let old_models = p.begin_models().unwrap();
        let operation = p.begin_operation().unwrap();
        assert!(p.begin_load(Reload::Selection).is_none());
        let favorites = ModelFavoritesSettings {
            favorites: vec![json!({"provider":"openai:work", "model":"work-model"})],
            ..Default::default()
        };
        let resumed = p
            .finish_favorite(operation, false, Ok(favorites.clone()))
            .unwrap();
        p.finish_load(
            resumed,
            Ok(Loaded {
                accounts: None,
                saved: Some(ChatProviderSettings {
                    active_provider: "openai:home".into(),
                    active_model: "outside-choice".into(),
                }),
                favorites: Some(favorites.clone()),
            }),
        );
        p.finish_models(
            old_models,
            Ok(vec![ProviderModel {
                id: "work-only".into(),
                owned_by: None,
            }]),
        );
        assert_eq!(p.chosen, "openai:home");
        assert_eq!(p.model.text, "outside-choice");
        assert!(p.models.is_empty());
        assert!(!p.models_loading);
        assert_eq!(p.favorites, Some(favorites));
        assert_eq!(p.status, Some("Favorite saved."));
    }

    #[test]
    fn late_reload_cannot_replace_a_newer_picker_choice_or_its_model() {
        let mut providers = Providers::default();
        providers.rows = vec![row("work", "work-model"), row("personal", "personal-model")];
        let older = providers.begin_load(Reload::Accounts).unwrap();
        let newer = providers.begin_load(Reload::Accounts).unwrap();
        providers.choose("openai:personal".into());
        providers.model.replace_text("unsaved-personal-model");
        providers.finish_load(older, Err("Could not load provider accounts."));
        assert!(
            providers.reload == Reload::Accounts,
            "an old response must not complete the newer load"
        );
        assert!(providers.error.is_none());
        assert!(providers.load_error.is_none());
        let saved = ChatProviderSettings {
            active_provider: "openai:work".into(),
            active_model: "saved-work-model".into(),
        };
        providers.finish_load(
            newer,
            Ok(Loaded {
                accounts: Some(ProviderListing {
                    accounts: providers.rows.clone(),
                    ..Default::default()
                }),
                saved: Some(saved),
                favorites: None,
            }),
        );
        assert!(providers.reload == Reload::Idle);
        assert_eq!(providers.chosen, "openai:personal");
        assert_eq!(providers.model.text, "unsaved-personal-model");
    }
}
