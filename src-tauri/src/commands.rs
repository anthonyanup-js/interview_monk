use serde::{Serialize, Serializer};
use tauri::{AppHandle, Manager, State};
use zeroize::Zeroizing;

use crate::alpha::apply_alpha_action;
use crate::catalog::{self, AnswerProvider, CatalogResponse};
use crate::documents::{self, DocumentExtraction, DocumentExtractionError};
use crate::interview::{self, ContextScope, InterviewType};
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
    let state = app.state::<AppState>();
    setup::set_manual_chat(state.inner(), manual_chat)
}

#[tauri::command]
pub async fn save_credential(
    app: AppHandle,
    service: CredentialService,
    secret: String,
) -> Result<SetupSnapshot, String> {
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
) -> Result<SetupSnapshot, String> {
    let state = app.state::<AppState>();
    setup::set_interview_settings(state.inner(), interview_type, context_scope)
}

#[tauri::command]
pub async fn review_documents(
    app: AppHandle,
    resume_text: String,
    job_description_text: String,
) -> Result<SetupSnapshot, String> {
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
    let state = app.state::<AppState>();
    setup::select_project(state.inner(), project_id)
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}
