use serde::{Serialize, Serializer};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use zeroize::Zeroizing;

use crate::alpha::apply_alpha_action;
use crate::audio::{self, AudioSourceCatalog};
use crate::automation;
use crate::catalog::{self, AnswerProvider, CatalogResponse};
use crate::detection::{DetectorSettings, HoldKind};
use crate::documents::{self, DocumentExtraction, DocumentExtractionError};
use crate::interview::{self, ContextScope, InterviewType, TranscriptionLanguageConfig};
use crate::listening::{self, ListeningSnapshot};
use crate::screenshot::{self, ScreenSourceCatalog};
use crate::session::{
    self, AnswerChannelEvent, GeminiThinkingSetting, LinkedCodeRef, ReplyTargetInput,
    ResponseMode, ScreenshotBeginResponse, ScreenshotCaptureResponse, SendOptions,
    SendQuestionOutcome, SendStatus, SessionClockSync, SessionReviewDocuments, SessionSnapshot,
};
use crate::setup::{self, SetupSnapshot, UsernameCheckResponse, UsernameCheckStatus};
use crate::shortcuts::{self, ShortcutAction, ShortcutInfo};
use crate::state::{AppState, CaptureProtection};
use crate::vault::{self, CredentialService};
use crate::window_mode::{self, WindowModeInfo};

pub struct RevealedSecret(Zeroizing<String>);

impl Serialize for RevealedSecret {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.0.as_str())
    }
}

fn reject_setup_change_during_session(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    if session::has_active_session(state.inner()) {
        return Err("End the active session before changing setup.".to_string());
    }
    Ok(())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub product_name: String,
    pub platform: &'static str,
    pub alpha: f64,
    pub capture_protection: CaptureProtection,
    pub shortcuts: Vec<ShortcutInfo>,
    pub window_mode: WindowModeInfo,
}

#[tauri::command]
pub fn get_app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    let alpha = *state
        .alpha
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let shortcuts = state
        .shortcuts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .infos();
    let window_mode = window_mode::current_info(&app, state.inner());
    AppInfo {
        product_name: state.product_name.clone(),
        platform: state.platform,
        alpha,
        capture_protection: state.capture_protection.clone(),
        shortcuts,
        window_mode,
    }
}

#[tauri::command]
pub fn adjust_alpha(app: AppHandle, state: State<'_, AppState>, action: ShortcutAction) -> f64 {
    apply_alpha_action(&app, state.inner(), action)
}

#[tauri::command]
pub fn rebind_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    action: ShortcutAction,
    accelerator: String,
) -> Result<Vec<ShortcutInfo>, String> {
    shortcuts::rebind_shortcut(&app, state.inner(), action, accelerator)
}

#[tauri::command]
pub fn suspend_shortcuts(app: AppHandle, state: State<'_, AppState>) -> Vec<ShortcutInfo> {
    shortcuts::suspend_shortcuts(&app, state.inner())
}

#[tauri::command]
pub fn resume_shortcuts(app: AppHandle, state: State<'_, AppState>) -> Vec<ShortcutInfo> {
    shortcuts::resume_shortcuts(&app, state.inner())
}

#[tauri::command]
pub fn reset_shortcuts(app: AppHandle, state: State<'_, AppState>) -> Vec<ShortcutInfo> {
    shortcuts::reset_shortcuts(&app, state.inner())
}

#[tauri::command]
pub fn toggle_window_collapsed(app: AppHandle, state: State<'_, AppState>) -> WindowModeInfo {
    window_mode::toggle_collapsed(&app, state.inner())
}

#[tauri::command]
pub fn set_window_collapsed(
    app: AppHandle,
    state: State<'_, AppState>,
    collapsed: bool,
) -> WindowModeInfo {
    window_mode::set_collapsed(&app, state.inner(), collapsed)
}

#[tauri::command]
pub async fn check_username(app: AppHandle, username: String) -> UsernameCheckResponse {
    let app_id = app.state::<AppState>().app_id.clone();
    match tauri::async_runtime::spawn_blocking(move || setup::check_username(&app_id, &username))
        .await
    {
        Ok(response) => response,
        Err(_) => UsernameCheckResponse {
            status: UsernameCheckStatus::StorageError,
            display_name: None,
            profile_key: None,
            message: Some("Profile check failed.".to_string()),
        },
    }
}

#[tauri::command]
pub async fn activate_profile(
    app: AppHandle,
    username: String,
    create_new: bool,
) -> Result<SetupSnapshot, String> {
    {
        let state = app.state::<AppState>();
        if session::has_active_session(state.inner()) {
            return Err("End the active session before changing profiles.".to_string());
        }
    }
    let app_id = app.state::<AppState>().app_id.clone();
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        setup::prepare_profile(&app_id, &username, create_new)
    })
    .await
    .map_err(|_| "Profile activation failed.".to_string())??;
    let state = app.state::<AppState>();
    Ok(setup::commit_profile(state.inner(), prepared))
}

#[tauri::command]
pub fn set_manual_chat(app: AppHandle, manual_chat: bool) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let state = app.state::<AppState>();
    setup::set_manual_chat(state.inner(), manual_chat)
}

#[tauri::command]
pub async fn save_credential(
    app: AppHandle,
    service: CredentialService,
    secret: String,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let secret = Zeroizing::new(secret);
    let (app_id, active) = {
        let state = app.state::<AppState>();
        let active = setup::active_profile(state.inner())
            .ok_or_else(|| "Select a profile first.".to_string())?;
        (state.app_id.clone(), active)
    };
    let value = match setup::validate_secret_input(secret.as_str())? {
        Some(value) => Zeroizing::new(value),
        None => {
            let state = app.state::<AppState>();
            let current = setup::active_profile(state.inner());
            let still_current = current
                .map(|profile| {
                    profile.profile_key == active.profile_key
                        && profile.setup_generation == active.setup_generation
                })
                .unwrap_or(false);
            if !still_current {
                return Err("The profile changed before the key operation completed.".to_string());
            }
            if setup::is_key_saved(state.inner(), service) {
                return Ok(setup::snapshot(state.inner()));
            }
            return Err("Enter a key.".to_string());
        }
    };

    let profile_key = active.profile_key.clone();
    let save_result = tauri::async_runtime::spawn_blocking(move || {
        vault::save_secret(&app_id, &profile_key, service, value.as_str())
    })
    .await;
    match save_result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => return Err(setup::vault_write_error()),
    }

    let state = app.state::<AppState>();
    setup::commit_key_change(
        state.inner(),
        active.setup_generation,
        &active.profile_key,
        service,
        true,
    )
}

#[tauri::command]
pub async fn remove_credential(
    app: AppHandle,
    service: CredentialService,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let (app_id, active) = {
        let state = app.state::<AppState>();
        let active = setup::active_profile(state.inner())
            .ok_or_else(|| "Select a profile first.".to_string())?;
        (state.app_id.clone(), active)
    };
    let profile_key = active.profile_key.clone();
    let delete_result = tauri::async_runtime::spawn_blocking(move || {
        vault::delete_secret(&app_id, &profile_key, service)
    })
    .await;
    match delete_result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => return Err(setup::vault_delete_error()),
    }

    let state = app.state::<AppState>();
    setup::commit_key_change(
        state.inner(),
        active.setup_generation,
        &active.profile_key,
        service,
        false,
    )
}

#[tauri::command]
pub async fn reveal_credential(
    app: AppHandle,
    service: CredentialService,
) -> Result<RevealedSecret, String> {
    let (app_id, active) = {
        let state = app.state::<AppState>();
        let active = setup::active_profile(state.inner())
            .ok_or_else(|| "Select a profile first.".to_string())?;
        (state.app_id.clone(), active)
    };
    let profile_key = active.profile_key.clone();
    let read_result = tauri::async_runtime::spawn_blocking(move || {
        vault::read_secret(&app_id, &profile_key, service)
    })
    .await;
    let secret = match read_result {
        Ok(Ok(Some(secret))) => secret,
        Ok(Ok(None)) => return Err("No saved key was found.".to_string()),
        Ok(Err(_)) | Err(_) => return Err(setup::vault_reveal_error()),
    };

    let state = app.state::<AppState>();
    let still_current = setup::active_profile(state.inner())
        .map(|profile| {
            profile.profile_key == active.profile_key
                && profile.setup_generation == active.setup_generation
        })
        .unwrap_or(false);
    if !still_current {
        return Err("The profile changed before the key could be revealed.".to_string());
    }
    Ok(RevealedSecret(secret))
}

#[tauri::command]
pub fn select_provider(
    app: AppHandle,
    provider: AnswerProvider,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let state = app.state::<AppState>();
    setup::select_provider(state.inner(), provider)
}

#[tauri::command]
pub async fn discover_models(
    app: AppHandle,
    provider: AnswerProvider,
    refresh: bool,
    operation_id: u64,
) -> CatalogResponse {
    catalog::discover_models(&app, provider, refresh, operation_id).await
}

#[tauri::command]
pub fn cancel_catalog_discovery(
    app: AppHandle,
    provider: AnswerProvider,
    operation_id: u64,
) {
    let state = app.state::<AppState>();
    setup::cancel_catalog_discovery(state.inner(), provider, operation_id);
}

#[tauri::command]
pub fn select_model(
    app: AppHandle,
    provider: AnswerProvider,
    model_id: String,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let state = app.state::<AppState>();
    setup::select_model(state.inner(), provider, &model_id)
}

#[tauri::command]
pub async fn extract_document(
    request: tauri::ipc::Request<'_>,
) -> Result<DocumentExtraction, DocumentExtractionError> {
    let extension = request
        .headers()
        .get("x-document-extension")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => {
            if bytes.len() > documents::MAX_FILE_BYTES {
                return Err(documents::too_large_error(&extension));
            }
            bytes.clone()
        }
        _ => return Err(documents::invalid_request_error()),
    };
    let extension_for_error = extension.clone();
    tauri::async_runtime::spawn_blocking(move || documents::extract_document(&extension, bytes))
        .await
        .map_err(|_| documents::internal_extraction_error(&extension_for_error))?
}

#[tauri::command]
pub fn set_interview_settings(
    app: AppHandle,
    interview_type: InterviewType,
    context_scope: ContextScope,
    transcription_language: TranscriptionLanguageConfig,
    detection: DetectorSettings,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let state = app.state::<AppState>();
    setup::set_interview_settings(
        state.inner(),
        interview_type,
        context_scope,
        transcription_language,
        detection,
    )
}

#[tauri::command]
pub async fn review_documents(
    app: AppHandle,
    resume_text: String,
    job_description_text: String,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let active = {
        let state = app.state::<AppState>();
        setup::active_profile(state.inner())
            .ok_or_else(|| "Select a profile first.".to_string())?
    };
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        interview::prepare_reviewed_documents(&resume_text, &job_description_text)
    })
    .await
    .map_err(|_| "The documents could not be reviewed.".to_string())??;
    let state = app.state::<AppState>();
    setup::commit_reviewed_documents(
        state.inner(),
        active.setup_generation,
        &active.profile_key,
        prepared,
    )
}

#[tauri::command]
pub fn select_project(
    app: AppHandle,
    project_id: Option<String>,
) -> Result<SetupSnapshot, String> {
    reject_setup_change_during_session(&app)?;
    let state = app.state::<AppState>();
    setup::select_project(state.inner(), project_id)
}

#[tauri::command]
pub fn start_session(app: AppHandle) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    let snapshot = session::start_session(state.inner())?;
    session::warm_answer_connection(app.clone(), &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub fn end_session(app: AppHandle, session_id: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    session::end_session(state.inner(), Some(session_id))
}

#[tauri::command]
pub fn get_session_snapshot(app: AppHandle) -> Option<SessionSnapshot> {
    let state = app.state::<AppState>();
    session::get_session_snapshot(state.inner())
}

#[tauri::command]
pub fn get_session_review_documents(
    app: AppHandle,
    session_id: u64,
) -> Result<SessionReviewDocuments, String> {
    let state = app.state::<AppState>();
    session::get_review_documents(state.inner(), session_id)
}

#[tauri::command]
pub fn send_question(
    app: AppHandle,
    session_id: u64,
    text: String,
    reply_target: Option<ReplyTargetInput>,
    linked_code: Option<LinkedCodeRef>,
    base_revision: u64,
    allow_personal_in_problem_only: bool,
    speech_draft_id: Option<String>,
    screenshot_revision: Option<u64>,
    submission_id: Option<String>,
    reply_to_question_ids: Option<Vec<String>>,
    replace_current: Option<bool>,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let state = app.state::<AppState>();
    let options = SendOptions {
        reply_to_ids: reply_to_question_ids,
        record_as_speech: false,
        replace_current: replace_current.unwrap_or(false),
        submission_id,
    };
    session::send_question(
        &app,
        state.inner(),
        session_id,
        text,
        reply_target,
        linked_code,
        base_revision,
        allow_personal_in_problem_only,
        speech_draft_id,
        screenshot_revision,
        options,
        channel,
    )
}

#[tauri::command]
pub fn abort_answer(
    app: AppHandle,
    session_id: u64,
    attempt_id: String,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    session::abort_answer(state.inner(), session_id, attempt_id)
}

#[tauri::command]
pub fn retry_answer(
    app: AppHandle,
    session_id: u64,
    question_id: String,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    session::retry_answer(
        &app,
        state.inner(),
        session_id,
        question_id,
        base_revision,
        channel,
    )
}

#[tauri::command]
pub fn begin_note_edit(app: AppHandle, session_id: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    session::begin_note_edit(state.inner(), session_id)
}

#[tauri::command]
pub fn save_i_said(
    app: AppHandle,
    session_id: u64,
    question_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::save_i_said(state.inner(), session_id, question_id, text, base_revision)
}

#[tauri::command]
pub fn remove_i_said(
    app: AppHandle,
    session_id: u64,
    question_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::remove_i_said(state.inner(), session_id, question_id, base_revision)
}

#[tauri::command]
pub fn confirm_used_answer(
    app: AppHandle,
    session_id: u64,
    question_id: String,
    attempt_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::confirm_used_answer(
        state.inner(),
        session_id,
        question_id,
        attempt_id,
        base_revision,
    )
}

#[tauri::command]
pub fn select_session_project(
    app: AppHandle,
    session_id: u64,
    project_id: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::select_session_project(state.inner(), session_id, project_id, base_revision)
}

#[tauri::command]
pub fn set_project_technology_choice(
    app: AppHandle,
    session_id: u64,
    project_id: String,
    technology: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_project_technology_choice(
        state.inner(),
        session_id,
        project_id,
        technology,
        base_revision,
    )
}

#[tauri::command]
pub fn add_project_correction(
    app: AppHandle,
    session_id: u64,
    project_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::add_project_correction(
        state.inner(),
        session_id,
        project_id,
        text,
        base_revision,
    )
}

#[tauri::command]
pub fn undo_project_correction(
    app: AppHandle,
    session_id: u64,
    correction_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::undo_project_correction(
        state.inner(),
        session_id,
        correction_id,
        base_revision,
    )
}

#[tauri::command]
pub fn acknowledge_grounding_conflict(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
    fingerprint: Option<String>,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::acknowledge_grounding_conflict(
        state.inner(),
        session_id,
        base_revision,
        fingerprint,
    )
}

#[tauri::command]
pub fn set_response_override(
    app: AppHandle,
    session_id: u64,
    mode: ResponseMode,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_response_override(state.inner(), session_id, mode, base_revision)
}

#[tauri::command]
pub fn set_session_language(
    app: AppHandle,
    session_id: u64,
    language: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_session_language(state.inner(), session_id, language, base_revision)
}

#[tauri::command]
pub fn set_prefer_low_latency(
    app: AppHandle,
    session_id: u64,
    enabled: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_prefer_low_latency(state.inner(), session_id, enabled, base_revision)
}

#[tauri::command]
pub fn set_gemini_thinking(
    app: AppHandle,
    session_id: u64,
    setting: GeminiThinkingSetting,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_gemini_thinking(state.inner(), session_id, setting, base_revision)
}

#[tauri::command]
pub fn set_session_model(
    app: AppHandle,
    session_id: u64,
    model_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_session_model(state.inner(), session_id, model_id, base_revision)
}

#[tauri::command]
pub fn widen_session_scope(
    app: AppHandle,
    session_id: u64,
    resume_reviewed: bool,
    job_description_reviewed: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::widen_session_scope(
        state.inner(),
        session_id,
        resume_reviewed,
        job_description_reviewed,
        base_revision,
    )
}

#[tauri::command]
pub async fn list_audio_sources() -> AudioSourceCatalog {
    match tauri::async_runtime::spawn_blocking(audio::list_sources).await {
        Ok(catalog) => catalog,
        Err(_) => AudioSourceCatalog {
            platform: "other",
            process_capture_supported: false,
            process_capture_reason: Some(
                "The audio source list could not be loaded.".to_string(),
            ),
            output_capture_supported: false,
            output_capture_reason: Some(
                "The audio source list could not be loaded.".to_string(),
            ),
            apps: Vec::new(),
            devices: Vec::new(),
        },
    }
}

#[tauri::command]
pub async fn select_listening_source(
    app: AppHandle,
    session_id: u64,
    source_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    listening::select_listening_source(&app, session_id, source_id, base_revision).await
}

#[tauri::command]
pub fn start_listening(
    app: AppHandle,
    session_id: u64,
) -> Result<ListeningSnapshot, String> {
    let state = app.state::<AppState>();
    listening::start_listening(&app, state.inner(), session_id)
}

#[tauri::command]
pub async fn stop_listening(
    app: AppHandle,
    session_id: u64,
) -> Result<Option<ListeningSnapshot>, String> {
    listening::stop_listening_core(&app, Some(session_id)).await
}

#[tauri::command]
pub fn edit_speech_draft(
    app: AppHandle,
    session_id: u64,
    draft_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::edit_speech_draft(state.inner(), session_id, draft_id, text, base_revision)
}

#[tauri::command]
pub fn prioritize_transcript(
    app: AppHandle, session_id: u64, draft_id: String, base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::prioritize_transcript(state.inner(), session_id, draft_id, base_revision)
}

#[tauri::command]
pub fn clear_speech_draft(
    app: AppHandle,
    session_id: u64,
    draft_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::clear_speech_draft(state.inner(), session_id, draft_id, base_revision)
}

#[tauri::command]
pub fn apply_speech_correction(
    app: AppHandle,
    session_id: u64,
    draft_id: String,
    suggestion_id: String,
    replacement: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::apply_speech_correction(
        state.inner(),
        session_id,
        draft_id,
        suggestion_id,
        replacement,
        base_revision,
    )
}

#[tauri::command]
pub fn set_session_auto_send(
    app: AppHandle,
    session_id: u64,
    enabled: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::set_session_auto_send(state.inner(), session_id, enabled, base_revision)
}

#[tauri::command]
pub fn set_session_detector(
    app: AppHandle,
    session_id: u64,
    settings: DetectorSettings,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    listening::set_session_detector(state.inner(), session_id, settings, base_revision)
}

#[tauri::command]
pub async fn send_now(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let (reservation_id, mut rx) = {
        let state = app.state::<AppState>();
        let mut store = session::lock_store(state.inner());
        let session = session::session_mut(&mut store, session_id, Some(base_revision))?;
        automation::start_manual_reservation(session, base_revision)?
    };
    listening::emit_session_listening(&app, session_id);
    let wait = tokio::select! {
        biased;
        result = &mut rx => Some(result),
        _ = tokio::time::sleep(std::time::Duration::from_millis(1000)) => None,
    };
    let outcome = match wait {
        Some(Ok(outcome)) => outcome,
        Some(Err(_)) => {
            return Err("The manual send wait was cancelled before the turn ended.".to_string())
        }
        None => {
            {
                let state = app.state::<AppState>();
                let mut store = session::lock_store(state.inner());
                let still_reserved = store
                    .active
                    .as_ref()
                    .filter(|session| session.id == session_id)
                    .and_then(|session| session.listening.automation.manual_reservation.as_ref())
                    .map(|reservation| reservation.id == reservation_id)
                    .unwrap_or(false);
                if still_reserved {
                    let draft = store.active.as_mut().and_then(|session| {
                        automation::expire_manual_reservation(
                            session,
                            reservation_id,
                            "The turn did not end within one second. The visible speech was kept as a draft.",
                        )
                    });
                    drop(store);
                    listening::emit_session_listening(&app, session_id);
                    if draft.is_some() {
                        return Ok(SendQuestionOutcome {
                            status: SendStatus::Drafted,
                            message: Some(
                                "The turn did not end in time. The visible speech was kept as a review draft."
                                    .to_string(),
                            ),
                            prompt: None,
                        });
                    }
                    return Err(
                        "The turn did not end within one second. No speech was sent.".to_string(),
                    );
                }
            }
            rx.await
                .map_err(|_| "The manual send wait was cancelled before the turn ended.".to_string())?
        }
    };
    let state = app.state::<AppState>();
    match outcome {
        automation::ManualForceOutcome::Final(text) => {
            if text.trim().is_empty() {
                return Err("The turn ended without visible speech.".to_string());
            }
            session::send_question_from_send_now(
                &app,
                state.inner(),
                session_id,
                text,
                base_revision,
                channel,
            )
        }
        automation::ManualForceOutcome::Failed {
            reason,
            connection_generation,
            turn_index,
        } => {
            let (drafted, emit) = {
                let mut store = session::lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return Err(reason);
                };
                if session.id != session_id {
                    return Err(reason);
                }
                let text = session
                    .listening
                    .live_turn
                    .as_ref()
                    .filter(|live| {
                        live.connection_generation == connection_generation
                            && live.turn_index == turn_index
                    })
                    .map(|live| live.transcript.trim().to_string())
                    .filter(|text| !text.is_empty());
                session
                    .listening
                    .committed_turns
                    .insert((connection_generation, turn_index));
                if session
                    .listening
                    .live_turn
                    .as_ref()
                    .map(|live| {
                        live.connection_generation == connection_generation
                            && live.turn_index == turn_index
                    })
                    .unwrap_or(false)
                {
                    session.listening.live_turn = None;
                }
                let drafted = if let Some(text) = text {
                    let draft = listening::add_draft_full(
                        session,
                        text.as_str(),
                        listening::SpeechDraftOrigin::Stopped,
                        true,
                        false,
                        true,
                        Some(reason.clone()),
                        Some(HoldKind::Manual),
                        Vec::new(),
                        None,
                        None,
                        None,
                    );
                    if draft.is_some() {
                        session::bump_revision(session);
                        session.listening.touch();
                    }
                    draft.is_some()
                } else {
                    false
                };
                (drafted, true)
            };
            if emit {
                listening::emit_session_listening(&app, session_id);
            }
            if drafted {
                Ok(SendQuestionOutcome {
                    status: SendStatus::Drafted,
                    message: Some(format!("{reason} The speech was kept as a review draft.")),
                    prompt: None,
                })
            } else {
                Err(reason)
            }
        }
    }
}

#[tauri::command]
pub fn send_queued_automatic(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let state = app.state::<AppState>();
    session::send_queued_automatic(
        &app,
        state.inner(),
        session_id,
        base_revision,
        channel,
    )
}

#[tauri::command]
pub fn clear_queued_automatic(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::clear_queued_automatic(state.inner(), session_id, base_revision)
}

#[tauri::command]
pub fn merge_and_regenerate(
    app: AppHandle,
    session_id: u64,
    draft_id: String,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let state = app.state::<AppState>();
    session::merge_and_regenerate(
        &app,
        state.inner(),
        session_id,
        draft_id,
        base_revision,
        channel,
    )
}

#[tauri::command]
pub async fn list_screen_sources() -> ScreenSourceCatalog {
    match tauri::async_runtime::spawn_blocking(screenshot::list_sources).await {
        Ok(catalog) => catalog,
        Err(_) => screenshot::unsupported_catalog("The screen source list could not be loaded."),
    }
}

#[tauri::command]
pub fn begin_screenshot(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
) -> Result<ScreenshotBeginResponse, String> {
    let state = app.state::<AppState>();
    session::begin_screenshot(state.inner(), session_id, base_revision)
}

#[tauri::command]
pub async fn capture_screenshot(
    app: AppHandle,
    session_id: u64,
    revision: u64,
    source_id: String,
    source_name: String,
) -> Result<ScreenshotCaptureResponse, String> {
    session::capture_screenshot(&app, session_id, revision, source_id, source_name).await
}

#[tauri::command]
pub async fn capture_top_screenshot(
    app: AppHandle,
    session_id: u64,
    revision: u64,
) -> Result<ScreenshotCaptureResponse, String> {
    session::capture_top_screenshot_auto(&app, session_id, revision).await
}

#[tauri::command]
pub fn cancel_screenshot(
    app: AppHandle,
    session_id: u64,
    revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::cancel_screenshot(state.inner(), session_id, revision)
}

#[tauri::command]
pub fn remove_screenshot(
    app: AppHandle,
    session_id: u64,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::remove_screenshot(state.inner(), session_id, base_revision)
}

#[tauri::command]
pub fn set_session_paused(
    app: AppHandle,
    paused: bool,
    session_id: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    let snapshot = session::set_session_paused(state.inner(), session_id, paused)?;
    if !paused {
        crate::automation::dispatch_transcripts(&app, session_id);
    }
    Ok(snapshot)
}

#[tauri::command]
pub fn get_screenshot_preview(
    app: AppHandle,
    session_id: u64,
    revision: u64,
) -> Option<String> {
    let state = app.state::<AppState>();
    session::screenshot_preview_data_url(state.inner(), session_id, revision)
}

#[tauri::command]
pub fn sync_session_clock(app: AppHandle, session_id: u64) -> Result<SessionClockSync, String> {
    let state = app.state::<AppState>();
    session::sync_session_clock(state.inner(), session_id)
}

#[tauri::command]
pub fn ack_ui_render(
    app: AppHandle,
    session_id: u64,
    attempt_id: String,
    operation_id: u64,
    mapped_session_ms: u64,
    uncertainty_ms: u64,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    session::acknowledge_ui_render(
        state.inner(),
        session_id,
        attempt_id,
        operation_id,
        mapped_session_ms,
        uncertainty_ms,
    )
}

#[tauri::command]
pub fn set_question_missed(
    app: AppHandle,
    session_id: u64,
    question_id: String,
    missed: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let state = app.state::<AppState>();
    session::set_question_missed(
        state.inner(),
        session_id,
        question_id,
        missed,
        base_revision,
    )
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    {
        let state = app.state::<AppState>();
        session::cleanup_all(state.inner());
    }
    app.exit(0);
}
