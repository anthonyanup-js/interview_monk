use std::collections::{HashMap, HashSet};
use std::sync::MutexGuard;

use serde::Serialize;

use crate::catalog::{AnswerProvider, ModelInfo};
use crate::detection::DetectorSettings;
use crate::interview::{
    self, ContextScope, InterviewSnapshot, InterviewState, InterviewType,
    PreparedReviewedDocuments, TranscriptionLanguageConfig,
};
use crate::profile::{self, ReservationLookup};
use crate::state::AppState;
use crate::vault::{self, CredentialService};

pub struct ProfileContext {
    pub display_name: String,
    pub profile_key: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyStatuses {
    pub deepgram: bool,
    pub openrouter: bool,
    pub gemini: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSummary {
    pub display_name: String,
    pub profile_key: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRevisions {
    pub deepgram: u64,
    pub openrouter: u64,
    pub gemini: u64,
}

impl CredentialRevisions {
    pub fn for_service(&self, service: CredentialService) -> u64 {
        match service {
            CredentialService::Deepgram => self.deepgram,
            CredentialService::OpenRouter => self.openrouter,
            CredentialService::Gemini => self.gemini,
        }
    }

    pub fn for_provider(&self, provider: AnswerProvider) -> u64 {
        self.for_service(provider.credential_service())
    }

    fn bump(&mut self, service: CredentialService) {
        let slot = match service {
            CredentialService::Deepgram => &mut self.deepgram,
            CredentialService::OpenRouter => &mut self.openrouter,
            CredentialService::Gemini => &mut self.gemini,
        };
        *slot = slot.wrapping_add(1);
    }
}

pub struct CatalogCacheEntry {
    pub setup_generation: u64,
    pub credential_revision: u64,
    pub models: Vec<ModelInfo>,
}

#[derive(Clone, Copy)]
pub struct ActiveCatalogRequest {
    pub request_id: u64,
    pub operation_id: u64,
}

pub struct SetupState {
    pub setup_generation: u64,
    pub profile: Option<ProfileContext>,
    pub keys: KeyStatuses,
    pub manual_chat: bool,
    pub selected_provider: Option<AnswerProvider>,
    pub selected_model: Option<ModelInfo>,
    pub credential_revisions: CredentialRevisions,
    pub catalog_cache: HashMap<AnswerProvider, CatalogCacheEntry>,
    pub active_catalog_requests: HashMap<AnswerProvider, ActiveCatalogRequest>,
    pub canceled_catalog_operations: HashSet<u64>,
    pub next_request_id: u64,
    pub interview: InterviewState,
}

impl Default for SetupState {
    fn default() -> Self {
        Self {
            setup_generation: 0,
            profile: None,
            keys: KeyStatuses::default(),
            manual_chat: false,
            selected_provider: None,
            selected_model: None,
            credential_revisions: CredentialRevisions::default(),
            catalog_cache: HashMap::new(),
            active_catalog_requests: HashMap::new(),
            canceled_catalog_operations: HashSet::new(),
            next_request_id: 0,
            interview: InterviewState::default(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupSnapshot {
    pub profile: Option<ProfileSummary>,
    pub keys: KeyStatuses,
    pub manual_chat: bool,
    pub selected_provider: Option<AnswerProvider>,
    pub selected_model: Option<ModelInfo>,
    pub setup_generation: u64,
    pub credential_revisions: CredentialRevisions,
    pub interview: InterviewSnapshot,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UsernameCheckStatus {
    Invalid,
    Available,
    Recognized,
    Unavailable,
    StorageError,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsernameCheckResponse {
    pub status: UsernameCheckStatus,
    pub display_name: Option<String>,
    pub profile_key: Option<String>,
    pub message: Option<String>,
}

pub struct PreparedProfile {
    pub display_name: String,
    pub profile_key: String,
    pub keys: KeyStatuses,
}

pub struct ActiveProfile {
    pub profile_key: String,
    pub setup_generation: u64,
}

pub fn snapshot_of(setup: &SetupState) -> SetupSnapshot {
    SetupSnapshot {
        profile: setup.profile.as_ref().map(|profile| ProfileSummary {
            display_name: profile.display_name.clone(),
            profile_key: profile.profile_key.clone(),
        }),
        keys: setup.keys,
        manual_chat: setup.manual_chat,
        selected_provider: setup.selected_provider,
        selected_model: setup.selected_model.clone(),
        setup_generation: setup.setup_generation,
        credential_revisions: setup.credential_revisions,
        interview: interview::snapshot(&setup.interview, setup.selected_model.as_ref()),
    }
}

pub fn snapshot(state: &AppState) -> SetupSnapshot {
    let setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    snapshot_of(&setup)
}

pub fn active_profile(state: &AppState) -> Option<ActiveProfile> {
    let setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    setup.profile.as_ref().map(|profile| ActiveProfile {
        profile_key: profile.profile_key.clone(),
        setup_generation: setup.setup_generation,
    })
}

pub fn check_username(app_id: &str, username: &str) -> UsernameCheckResponse {
    let normalized = match profile::normalize_username(username) {
        Ok(normalized) => normalized,
        Err(message) => {
            return UsernameCheckResponse {
                status: UsernameCheckStatus::Invalid,
                display_name: None,
                profile_key: None,
                message: Some(message.to_string()),
            }
        }
    };

    match profile::lookup_reservation(app_id, &normalized.digest) {
        Ok(ReservationLookup::NotReserved) => UsernameCheckResponse {
            status: UsernameCheckStatus::Available,
            display_name: Some(normalized.display_name),
            profile_key: Some(normalized.digest),
            message: None,
        },
        Ok(ReservationLookup::OwnedByCurrentUser) => UsernameCheckResponse {
            status: UsernameCheckStatus::Recognized,
            display_name: Some(normalized.display_name),
            profile_key: Some(normalized.digest),
            message: None,
        },
        Ok(ReservationLookup::OwnedByOtherUser) => UsernameCheckResponse {
            status: UsernameCheckStatus::Unavailable,
            display_name: None,
            profile_key: None,
            message: Some("Username unavailable".to_string()),
        },
        Err(error) => UsernameCheckResponse {
            status: UsernameCheckStatus::StorageError,
            display_name: None,
            profile_key: None,
            message: Some(error.message().to_string()),
        },
    }
}

pub fn prepare_profile(
    app_id: &str,
    username: &str,
    create_new: bool,
) -> Result<PreparedProfile, String> {
    let normalized = profile::normalize_username(username).map_err(|message| message.to_string())?;
    let lookup = if create_new {
        profile::reserve_profile_name(app_id, &normalized.digest)
    } else {
        profile::lookup_reservation(app_id, &normalized.digest)
    }
    .map_err(|error| error.message().to_string())?;

    match lookup {
        ReservationLookup::OwnedByCurrentUser => {
            let deepgram = vault::has_secret(app_id, &normalized.digest, CredentialService::Deepgram)
                .map_err(|_| vault_read_error())?;
            let openrouter =
                vault::has_secret(app_id, &normalized.digest, CredentialService::OpenRouter)
                    .map_err(|_| vault_read_error())?;
            let gemini = vault::has_secret(app_id, &normalized.digest, CredentialService::Gemini)
                .map_err(|_| vault_read_error())?;
            Ok(PreparedProfile {
                display_name: normalized.display_name,
                profile_key: normalized.digest,
                keys: KeyStatuses {
                    deepgram,
                    openrouter,
                    gemini,
                },
            })
        }
        ReservationLookup::OwnedByOtherUser => Err("Username unavailable".to_string()),
        ReservationLookup::NotReserved => {
            Err("Username is not reserved. Check the username again.".to_string())
        }
    }
}

pub fn commit_profile(state: &AppState, prepared: PreparedProfile) -> SetupSnapshot {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next_generation = setup.setup_generation.wrapping_add(1);
    setup.setup_generation = if next_generation == 0 {
        1
    } else {
        next_generation
    };
    setup.profile = Some(ProfileContext {
        display_name: prepared.display_name,
        profile_key: prepared.profile_key,
    });
    setup.keys = prepared.keys;
    setup.manual_chat = false;
    setup.selected_provider = None;
    setup.selected_model = None;
    setup.credential_revisions = CredentialRevisions::default();
    setup.catalog_cache.clear();
    setup.active_catalog_requests.clear();
    setup.canceled_catalog_operations.clear();
    setup.interview = InterviewState::default();
    snapshot_of(&setup)
}

pub fn clear_after_session_end(state: &AppState) {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next_generation = setup.setup_generation.wrapping_add(1);
    setup.setup_generation = if next_generation == 0 {
        1
    } else {
        next_generation
    };
    setup.profile = None;
    setup.keys = KeyStatuses::default();
    setup.manual_chat = false;
    setup.selected_provider = None;
    setup.selected_model = None;
    setup.credential_revisions = CredentialRevisions::default();
    setup.catalog_cache.clear();
    setup.active_catalog_requests.clear();
    setup.canceled_catalog_operations.clear();
    setup.interview = crate::interview::InterviewState::default();
}

pub fn set_manual_chat(state: &AppState, manual_chat: bool) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if setup.profile.is_none() {
        return Err("Select a profile first.".to_string());
    }
    setup.manual_chat = manual_chat;
    Ok(snapshot_of(&setup))
}

pub fn validate_secret_input(secret: &str) -> Result<Option<String>, String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("Key must not contain spaces or control characters.".to_string());
    }
    if trimmed.len() > vault::MAX_SECRET_BYTES {
        return Err("Key is too long.".to_string());
    }
    Ok(Some(trimmed.to_string()))
}

pub fn is_key_saved(state: &AppState, service: CredentialService) -> bool {
    let setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    key_flag(&setup.keys, service)
}

fn key_flag(keys: &KeyStatuses, service: CredentialService) -> bool {
    match service {
        CredentialService::Deepgram => keys.deepgram,
        CredentialService::OpenRouter => keys.openrouter,
        CredentialService::Gemini => keys.gemini,
    }
}

fn set_key_flag(keys: &mut KeyStatuses, service: CredentialService, value: bool) {
    match service {
        CredentialService::Deepgram => keys.deepgram = value,
        CredentialService::OpenRouter => keys.openrouter = value,
        CredentialService::Gemini => keys.gemini = value,
    }
}

fn invalidate_provider(setup: &mut SetupState, provider: AnswerProvider) {
    setup.catalog_cache.remove(&provider);
    setup.active_catalog_requests.remove(&provider);
    if setup.selected_provider == Some(provider) {
        setup.selected_model = None;
    }
}

fn invalidate_for_service(setup: &mut SetupState, service: CredentialService) {
    match service {
        CredentialService::Deepgram => {}
        CredentialService::OpenRouter => invalidate_provider(setup, AnswerProvider::OpenRouter),
        CredentialService::Gemini => invalidate_provider(setup, AnswerProvider::Gemini),
    }
}

pub fn commit_key_change(
    state: &AppState,
    expected_generation: u64,
    expected_profile_key: &str,
    service: CredentialService,
    saved: bool,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let profile_key = match setup.profile.as_ref() {
        Some(profile) => profile.profile_key.clone(),
        None => return Err("Select a profile first.".to_string()),
    };
    if setup.setup_generation != expected_generation || profile_key != expected_profile_key {
        return Err("The profile changed before the key operation completed.".to_string());
    }
    set_key_flag(&mut setup.keys, service, saved);
    if service == CredentialService::Deepgram && saved {
        setup.manual_chat = false;
    }
    setup.credential_revisions.bump(service);
    invalidate_for_service(&mut setup, service);
    Ok(snapshot_of(&setup))
}

pub fn select_provider(
    state: &AppState,
    provider: AnswerProvider,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if setup.profile.is_none() {
        return Err("Select a profile first.".to_string());
    }
    let previous = setup.selected_provider;
    if previous != Some(provider) {
        setup.selected_model = None;
    }
    setup.selected_provider = Some(provider);
    if let Some(previous_provider) = previous {
        setup.active_catalog_requests.remove(&previous_provider);
    }
    setup.active_catalog_requests.remove(&provider);
    Ok(snapshot_of(&setup))
}

pub fn select_model(
    state: &AppState,
    provider: AnswerProvider,
    model_id: &str,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if setup.profile.is_none() {
        return Err("Select a profile first.".to_string());
    }
    if setup.selected_provider != Some(provider) {
        return Err("Select the provider before choosing a model.".to_string());
    }
    let generation = setup.setup_generation;
    let revision = setup.credential_revisions.for_provider(provider);
    let entry = setup
        .catalog_cache
        .get(&provider)
        .filter(|entry| {
            entry.setup_generation == generation && entry.credential_revision == revision
        })
        .ok_or_else(|| "The model catalog is not current. Refresh the catalog and try again.".to_string())?;
    let model = entry
        .models
        .iter()
        .find(|model| model.id == model_id)
        .cloned()
        .ok_or_else(|| "That model is not in the current catalog. Refresh and try again.".to_string())?;
    setup.selected_model = Some(model);
    setup.active_catalog_requests.remove(&provider);
    Ok(snapshot_of(&setup))
}

pub fn set_interview_settings(
    state: &AppState,
    interview_type: InterviewType,
    context_scope: ContextScope,
    transcription_language: TranscriptionLanguageConfig,
    detection: DetectorSettings,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if setup.profile.is_none() {
        return Err("Select a profile first.".to_string());
    }
    if detection.mode.requires_google()
        && detection.google_opt_in
        && setup.selected_provider == Some(AnswerProvider::Gemini)
        && !setup.keys.gemini
    {
        return Err(
            "Save a Gemini key before using Gemini Decisions.".to_string(),
        );
    }
    setup
        .interview
        .set_settings(interview_type, context_scope, transcription_language, detection)?;
    Ok(snapshot_of(&setup))
}

pub fn commit_reviewed_documents(
    state: &AppState,
    expected_generation: u64,
    expected_profile_key: &str,
    prepared: PreparedReviewedDocuments,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let profile_key = match setup.profile.as_ref() {
        Some(profile) => profile.profile_key.clone(),
        None => return Err("Select a profile first.".to_string()),
    };
    if setup.setup_generation != expected_generation || profile_key != expected_profile_key {
        return Err("The profile changed before the documents were reviewed.".to_string());
    }
    setup.interview.apply_prepared(prepared);
    Ok(snapshot_of(&setup))
}

pub fn select_project(
    state: &AppState,
    project_id: Option<String>,
) -> Result<SetupSnapshot, String> {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if setup.profile.is_none() {
        return Err("Select a profile first.".to_string());
    }
    setup.interview.select_project(project_id.as_deref())?;
    Ok(snapshot_of(&setup))
}

pub fn cancel_catalog_discovery(
    state: &AppState,
    provider: AnswerProvider,
    operation_id: u64,
) {
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let matches = setup
        .active_catalog_requests
        .get(&provider)
        .map(|active| active.operation_id == operation_id)
        .unwrap_or(false);
    if matches {
        setup.active_catalog_requests.remove(&provider);
    } else if setup.canceled_catalog_operations.len() >= 256 {
        setup.canceled_catalog_operations.clear();
        setup.canceled_catalog_operations.insert(operation_id);
    } else {
        setup.canceled_catalog_operations.insert(operation_id);
    }
}

pub fn vault_read_error() -> String {
    "The credential vault could not be read. Nothing was changed.".to_string()
}

pub fn vault_write_error() -> String {
    "The credential vault is unavailable. The saved key was not changed.".to_string()
}

pub fn vault_delete_error() -> String {
    "The credential vault is unavailable. The saved key was not removed.".to_string()
}

pub fn vault_reveal_error() -> String {
    "The credential vault could not read the saved key.".to_string()
}

#[allow(dead_code)]
pub fn lock_setup(state: &AppState) -> MutexGuard<'_, SetupState> {
    state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
