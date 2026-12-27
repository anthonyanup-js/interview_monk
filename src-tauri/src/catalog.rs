use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use tauri::{AppHandle, Manager};

use crate::setup::{ActiveCatalogRequest, CatalogCacheEntry};
use crate::state::AppState;
use crate::vault::{self, CredentialService};

const CATALOG_DEADLINE: Duration = Duration::from_secs(10);
const OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
const GEMINI_MODELS_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnswerProvider {
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "gemini")]
    Gemini,
}

impl AnswerProvider {
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter",
            Self::Gemini => "gemini",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Google Gemini",
        }
    }

    pub fn credential_service(self) -> CredentialService {
        match self {
            Self::OpenRouter => CredentialService::OpenRouter,
            Self::Gemini => CredentialService::Gemini,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionCapability {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub provider: AnswerProvider,
    pub id: String,
    pub name: String,
    pub context_length: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub supported_options: Vec<String>,
    pub vision: VisionCapability,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogErrorCode {
    NoProfile,
    MissingKey,
    VaultError,
    BadCredentials,
    MissingAccess,
    RateLimited,
    Timeout,
    Network,
    ProviderUnavailable,
    RequestRejected,
    InvalidResponse,
}

impl CatalogErrorCode {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoProfile => "Select a profile before loading models.",
            Self::MissingKey => "Save a key for this provider before loading models.",
            Self::VaultError => "The saved key could not be read from the credential vault.",
            Self::BadCredentials => {
                "The provider rejected this API key. Check or edit the key and try again."
            }
            Self::MissingAccess => {
                "This key does not have access to the model catalog. Check the key's permissions and try again."
            }
            Self::RateLimited => {
                "The provider rate-limited the model catalog request. Wait a moment and try again."
            }
            Self::Timeout => "The model catalog request timed out after 10 seconds.",
            Self::Network => {
                "Could not reach the provider. Check your connection and try again."
            }
            Self::ProviderUnavailable => {
                "The provider's model catalog is temporarily unavailable."
            }
            Self::RequestRejected => "The provider rejected the model catalog request.",
            Self::InvalidResponse => {
                "The provider returned an unrecognized model catalog."
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogErrorInfo {
    pub code: CatalogErrorCode,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct CatalogError {
    pub code: CatalogErrorCode,
}

impl CatalogError {
    fn new(code: CatalogErrorCode) -> Self {
        Self { code }
    }

    pub fn info(&self) -> CatalogErrorInfo {
        CatalogErrorInfo {
            code: self.code,
            message: self.code.message().to_string(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogResponse {
    pub provider: AnswerProvider,
    pub request_id: u64,
    pub operation_id: u64,
    pub setup_generation: u64,
    pub credential_revision: u64,
    pub stale: bool,
    pub from_cache: bool,
    pub models: Vec<ModelInfo>,
    pub error: Option<CatalogErrorInfo>,
}

impl CatalogResponse {
    pub fn error_response(
        provider: AnswerProvider,
        request_id: u64,
        operation_id: u64,
        setup_generation: u64,
        credential_revision: u64,
        code: CatalogErrorCode,
    ) -> Self {
        let error = CatalogError::new(code);
        Self {
            provider,
            request_id,
            operation_id,
            setup_generation,
            credential_revision,
            stale: false,
            from_cache: false,
            models: Vec::new(),
            error: Some(error.info()),
        }
    }
}

pub async fn fetch_models(
    provider: AnswerProvider,
    api_key: &str,
) -> Result<Vec<ModelInfo>, CatalogError> {
    let client = reqwest::Client::builder()
        .connect_timeout(CATALOG_DEADLINE)
        .timeout(CATALOG_DEADLINE)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| CatalogError::new(CatalogErrorCode::Network))?;
    match provider {
        AnswerProvider::OpenRouter => fetch_openrouter(&client, api_key).await,
        AnswerProvider::Gemini => fetch_gemini(&client, api_key).await,
    }
}

fn remaining(deadline: Instant) -> Result<Duration, CatalogError> {
    match deadline.checked_duration_since(Instant::now()) {
        Some(duration) if !duration.is_zero() => Ok(duration),
        _ => Err(CatalogError::new(CatalogErrorCode::Timeout)),
    }
}

fn request_error(error: reqwest::Error) -> CatalogError {
    if error.is_timeout() {
        CatalogError::new(CatalogErrorCode::Timeout)
    } else {
        CatalogError::new(CatalogErrorCode::Network)
    }
}

fn json_error(error: reqwest::Error) -> CatalogError {
    if error.is_timeout() {
        CatalogError::new(CatalogErrorCode::Timeout)
    } else {
        CatalogError::new(CatalogErrorCode::InvalidResponse)
    }
}

fn status_error(status: reqwest::StatusCode) -> CatalogError {
    let code = match status.as_u16() {
        401 => CatalogErrorCode::BadCredentials,
        403 => CatalogErrorCode::MissingAccess,
        429 => CatalogErrorCode::RateLimited,
        408 => CatalogErrorCode::Timeout,
        400..=499 => CatalogErrorCode::RequestRejected,
        500..=599 => CatalogErrorCode::ProviderUnavailable,
        _ => CatalogErrorCode::RequestRejected,
    };
    CatalogError::new(code)
}

async fn response_error(
    provider: AnswerProvider,
    status: reqwest::StatusCode,
    response: reqwest::Response,
) -> CatalogError {
    if provider == AnswerProvider::Gemini && status.as_u16() == 400 {
        match response.text().await {
            Ok(body)
                if body.contains("API_KEY_INVALID") || body.contains("API key not valid") =>
            {
                return CatalogError::new(CatalogErrorCode::BadCredentials);
            }
            Err(error) if error.is_timeout() => {
                return CatalogError::new(CatalogErrorCode::Timeout);
            }
            _ => {}
        }
    }
    status_error(status)
}

#[derive(Deserialize)]
struct OpenRouterListResponse {
    #[serde(default)]
    data: Option<Vec<OpenRouterModel>>,
    #[serde(default)]
    links: Option<OpenRouterLinks>,
}

#[derive(Deserialize)]
struct OpenRouterLinks {
    #[serde(default)]
    next: Option<String>,
}

#[derive(Deserialize)]
struct OpenRouterModel {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    architecture: Option<OpenRouterArchitecture>,
    #[serde(default)]
    supported_parameters: Option<Vec<String>>,
    #[serde(default)]
    top_provider: Option<OpenRouterTopProvider>,
}

#[derive(Default, Deserialize)]
struct OpenRouterArchitecture {
    #[serde(default)]
    input_modalities: Vec<String>,
    #[serde(default)]
    output_modalities: Vec<String>,
    #[serde(default)]
    modality: Option<String>,
}

#[derive(Deserialize)]
struct OpenRouterTopProvider {
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    max_completion_tokens: Option<u64>,
}

fn openrouter_vision(input_modalities: &[String]) -> VisionCapability {
    if input_modalities
        .iter()
        .any(|modality| modality.eq_ignore_ascii_case("image"))
    {
        VisionCapability::Supported
    } else if input_modalities.is_empty() {
        VisionCapability::Unknown
    } else {
        VisionCapability::Unsupported
    }
}

fn parse_modalities(value: &str) -> Vec<String> {
    value
        .split('+')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn parse_openrouter_model(item: OpenRouterModel) -> Option<ModelInfo> {
    let id = item.id.trim().to_string();
    if id.is_empty() || matches!(id.as_str(), "openrouter/auto" | "openrouter/free") {
        return None;
    }
    let architecture = item.architecture.unwrap_or_default();
    let mut input_modalities = architecture.input_modalities;
    let mut output_modalities = architecture.output_modalities;
    if input_modalities.is_empty() || output_modalities.is_empty() {
        if let Some(modality) = architecture.modality.as_deref() {
            if let Some((inputs, outputs)) = modality.split_once("->") {
                if input_modalities.is_empty() {
                    input_modalities = parse_modalities(inputs);
                }
                if output_modalities.is_empty() {
                    output_modalities = parse_modalities(outputs);
                }
            }
        }
    }
    if !output_modalities
        .iter()
        .any(|modality| modality.eq_ignore_ascii_case("text"))
    {
        return None;
    }
    if output_modalities
        .iter()
        .any(|modality| modality.eq_ignore_ascii_case("decisions"))
    {
        return None;
    }

    let vision = openrouter_vision(&input_modalities);
    let context_length = item
        .context_length
        .or_else(|| item.top_provider.as_ref().and_then(|top| top.context_length));
    let max_output_tokens = item
        .top_provider
        .as_ref()
        .and_then(|top| top.max_completion_tokens);
    let name = item
        .name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| id.clone());

    Some(ModelInfo {
        provider: AnswerProvider::OpenRouter,
        id,
        name,
        context_length,
        max_output_tokens,
        input_modalities,
        output_modalities,
        supported_options: item.supported_parameters.unwrap_or_default(),
        vision,
    })
}

async fn fetch_openrouter(
    client: &reqwest::Client,
    api_key: &str,
) -> Result<Vec<ModelInfo>, CatalogError> {
    let deadline = Instant::now() + CATALOG_DEADLINE;
    let base = reqwest::Url::parse("https://openrouter.ai")
        .map_err(|_| CatalogError::new(CatalogErrorCode::InvalidResponse))?;
    let mut next_url = OPENROUTER_MODELS_URL.to_string();
    let mut seen_urls = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut models = Vec::new();

    loop {
        if !seen_urls.insert(next_url.clone()) {
            return Err(CatalogError::new(CatalogErrorCode::InvalidResponse));
        }
        let request_timeout = remaining(deadline)?;
        let response = client
            .get(&next_url)
            .bearer_auth(api_key)
            .timeout(request_timeout)
            .send()
            .await
            .map_err(request_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(
                response_error(AnswerProvider::OpenRouter, status, response).await,
            );
        }
        let body: OpenRouterListResponse = response.json().await.map_err(json_error)?;
        let data = body
            .data
            .ok_or_else(|| CatalogError::new(CatalogErrorCode::InvalidResponse))?;
        for item in data {
            if let Some(model) = parse_openrouter_model(item) {
                if seen_ids.insert(model.id.clone()) {
                    models.push(model);
                }
            }
        }

        let next = body
            .links
            .and_then(|links| links.next)
            .filter(|value| !value.trim().is_empty());
        match next {
            Some(value) => {
                let resolved = base
                    .join(value.trim())
                    .map_err(|_| CatalogError::new(CatalogErrorCode::InvalidResponse))?;
                if resolved.scheme() != "https"
                    || resolved.host_str() != Some("openrouter.ai")
                    || resolved.port_or_known_default() != Some(443)
                    || !resolved.username().is_empty()
                    || resolved.password().is_some()
                {
                    return Err(CatalogError::new(CatalogErrorCode::InvalidResponse));
                }
                next_url = resolved.to_string();
            }
            None => break,
        }
    }

    Ok(models)
}

#[derive(Deserialize)]
struct GeminiListResponse {
    #[serde(default)]
    models: Option<Vec<GeminiModel>>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

fn deserialize_optional_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    struct OptionalU64;

    impl<'de> Visitor<'de> for OptionalU64 {
        type Value = Option<u64>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("an integer or a numeric string")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
            Ok(Some(value))
        }

        fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
            Ok(if value >= 0 {
                Some(value as u64)
            } else {
                None
            })
        }

        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
        where
            E: de::Error,
        {
            Ok(value.trim().parse::<u64>().ok())
        }
    }

    deserializer.deserialize_any(OptionalU64)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModel {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_u64")]
    input_token_limit: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_optional_u64")]
    output_token_limit: Option<u64>,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    top_p: Option<f64>,
    #[serde(default)]
    top_k: Option<f64>,
}

fn gemini_vision_capability(_model_id: &str) -> VisionCapability {
    // The Gemini models.list response does not expose input/output modalities.
    // Capability is kept separate from generation compatibility and marked unknown.
    VisionCapability::Unknown
}

// Google redirects this ID to a different model and price.
// https://ai.google.dev/gemini-api/docs/deprecations
pub(crate) const REDIRECTED_FLASH: &str = "gemini-2.5-flash";
pub(crate) const FLASH_MIGRATION: &str = "Google deprecated Gemini 2.5 Flash and redirects requests to Gemini 3.5 Flash-Lite. Choose a model explicitly in setup. No replacement was selected.";

fn parse_gemini_model(item: GeminiModel) -> Option<ModelInfo> {
    let raw_name = item.name.trim();
    if raw_name.is_empty() {
        return None;
    }
    let id = raw_name
        .strip_prefix("models/")
        .unwrap_or(raw_name)
        .to_string();
    if id.is_empty() || id.eq_ignore_ascii_case(REDIRECTED_FLASH) {
        return None;
    }
    if !item
        .supported_generation_methods
        .iter()
        .any(|method| method == "generateContent")
    {
        return None;
    }
    let lower_id = id.to_ascii_lowercase();
    if lower_id == "gemini-decision"
        || lower_id.starts_with("gemini-decision-")
        || lower_id
            .split(|character| character == '-' || character == '_')
            .any(|part| part == "decision" || part == "decisions")
    {
        return None;
    }

    let mut supported_options = Vec::new();
    if item.temperature.is_some() {
        supported_options.push("temperature".to_string());
    }
    if item.top_p.is_some() {
        supported_options.push("top_p".to_string());
    }
    if item.top_k.is_some() {
        supported_options.push("top_k".to_string());
    }

    let name = item
        .display_name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| id.clone());

    Some(ModelInfo {
        provider: AnswerProvider::Gemini,
        id: id.clone(),
        name,
        context_length: item.input_token_limit,
        max_output_tokens: item.output_token_limit,
        input_modalities: Vec::new(),
        output_modalities: Vec::new(),
        supported_options,
        vision: gemini_vision_capability(&id),
    })
}

pub async fn discover_models(
    app: &AppHandle,
    provider: AnswerProvider,
    refresh: bool,
    operation_id: u64,
) -> CatalogResponse {
    let plan = {
        let state = app.state::<AppState>();
        let mut setup = state
            .setup
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let profile_key = match setup.profile.as_ref() {
            Some(profile) => profile.profile_key.clone(),
            None => {
                let generation = setup.setup_generation;
                return CatalogResponse::error_response(
                    provider,
                    0,
                    operation_id,
                    generation,
                    0,
                    CatalogErrorCode::NoProfile,
                );
            }
        };
        let setup_generation = setup.setup_generation;
        let credential_revision = setup.credential_revisions.for_provider(provider);

        if setup.canceled_catalog_operations.remove(&operation_id) {
            return CatalogResponse {
                provider,
                request_id: 0,
                operation_id,
                setup_generation,
                credential_revision,
                stale: true,
                from_cache: false,
                models: Vec::new(),
                error: None,
            };
        }
        if setup
            .active_catalog_requests
            .get(&provider)
            .map(|active| active.operation_id > operation_id)
            .unwrap_or(false)
        {
            return CatalogResponse {
                provider,
                request_id: 0,
                operation_id,
                setup_generation,
                credential_revision,
                stale: true,
                from_cache: false,
                models: Vec::new(),
                error: None,
            };
        }

        if !refresh {
            let cached_models = setup
                .catalog_cache
                .get(&provider)
                .filter(|entry| {
                    entry.setup_generation == setup_generation
                        && entry.credential_revision == credential_revision
                })
                .map(|entry| entry.models.clone());
            if let Some(models) = cached_models {
                let request_id = setup.next_request_id.wrapping_add(1).max(1);
                setup.next_request_id = request_id;
                let stale_active = setup
                    .active_catalog_requests
                    .get(&provider)
                    .map(|active| active.operation_id < operation_id)
                    .unwrap_or(false);
                if stale_active {
                    setup.active_catalog_requests.remove(&provider);
                }
                return CatalogResponse {
                    provider,
                    request_id,
                    operation_id,
                    setup_generation,
                    credential_revision,
                    stale: false,
                    from_cache: true,
                    models,
                    error: None,
                };
            }
        }

        let request_id = setup.next_request_id.wrapping_add(1).max(1);
        setup.next_request_id = request_id;
        setup.active_catalog_requests.insert(
            provider,
            ActiveCatalogRequest {
                request_id,
                operation_id,
            },
        );
        (
            state.app_id.clone(),
            profile_key,
            request_id,
            setup_generation,
            credential_revision,
        )
    };
    let (app_id, profile_key, request_id, setup_generation, credential_revision) = plan;

    let service = provider.credential_service();
    let key_result = tauri::async_runtime::spawn_blocking(move || {
        vault::read_secret(&app_id, &profile_key, service)
    })
    .await;
    let key = match key_result {
        Ok(Ok(Some(secret))) => secret,
        Ok(Ok(None)) => {
            return finish_discovery_error(
                app,
                provider,
                request_id,
                operation_id,
                setup_generation,
                credential_revision,
                CatalogErrorCode::MissingKey,
            )
        }
        Ok(Err(_)) | Err(_) => {
            return finish_discovery_error(
                app,
                provider,
                request_id,
                operation_id,
                setup_generation,
                credential_revision,
                CatalogErrorCode::VaultError,
            )
        }
    };

    let fetch_result = fetch_models(provider, key.as_str()).await;
    drop(key);

    let state = app.state::<AppState>();
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let current = setup.setup_generation == setup_generation
        && setup.credential_revisions.for_provider(provider) == credential_revision
        && setup
            .active_catalog_requests
            .get(&provider)
            .map(|active| {
                active.request_id == request_id && active.operation_id == operation_id
            })
            .unwrap_or(false);
    if !current {
        return CatalogResponse {
            provider,
            request_id,
            operation_id,
            setup_generation,
            credential_revision,
            stale: true,
            from_cache: false,
            models: Vec::new(),
            error: None,
        };
    }
    setup.active_catalog_requests.remove(&provider);

    match fetch_result {
        Ok(models) => {
            setup.catalog_cache.insert(
                provider,
                CatalogCacheEntry {
                    setup_generation,
                    credential_revision,
                    models: models.clone(),
                },
            );
            CatalogResponse {
                provider,
                request_id,
                operation_id,
                setup_generation,
                credential_revision,
                stale: false,
                from_cache: false,
                models,
                error: None,
            }
        }
        Err(error) => CatalogResponse {
            provider,
            request_id,
            operation_id,
            setup_generation,
            credential_revision,
            stale: false,
            from_cache: false,
            models: Vec::new(),
            error: Some(error.info()),
        },
    }
}

fn finish_discovery_error(
    app: &AppHandle,
    provider: AnswerProvider,
    request_id: u64,
    operation_id: u64,
    setup_generation: u64,
    credential_revision: u64,
    code: CatalogErrorCode,
) -> CatalogResponse {
    let state = app.state::<AppState>();
    let mut setup = state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let current = setup.setup_generation == setup_generation
        && setup.credential_revisions.for_provider(provider) == credential_revision
        && setup
            .active_catalog_requests
            .get(&provider)
            .map(|active| {
                active.request_id == request_id && active.operation_id == operation_id
            })
            .unwrap_or(false);
    if !current {
        return CatalogResponse {
            provider,
            request_id,
            operation_id,
            setup_generation,
            credential_revision,
            stale: true,
            from_cache: false,
            models: Vec::new(),
            error: None,
        };
    }
    setup.active_catalog_requests.remove(&provider);
    CatalogResponse::error_response(
        provider,
        request_id,
        operation_id,
        setup_generation,
        credential_revision,
        code,
    )
}

async fn fetch_gemini(
    client: &reqwest::Client,
    api_key: &str,
) -> Result<Vec<ModelInfo>, CatalogError> {
    let deadline = Instant::now() + CATALOG_DEADLINE;
    let base_url = reqwest::Url::parse(GEMINI_MODELS_URL)
        .map_err(|_| CatalogError::new(CatalogErrorCode::InvalidResponse))?;
    let mut page_token: Option<String> = None;
    let mut seen_tokens = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut models = Vec::new();

    loop {
        let request_timeout = remaining(deadline)?;
        let mut url = base_url.clone();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("pageSize", "1000");
            if let Some(token) = &page_token {
                pairs.append_pair("pageToken", token);
            }
        }

        let response = client
            .get(url)
            .header("x-goog-api-key", api_key)
            .timeout(request_timeout)
            .send()
            .await
            .map_err(request_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(response_error(AnswerProvider::Gemini, status, response).await);
        }
        let body: GeminiListResponse = response.json().await.map_err(json_error)?;
        for item in body.models.unwrap_or_default() {
            if let Some(model) = parse_gemini_model(item) {
                if seen_ids.insert(model.id.clone()) {
                    models.push(model);
                }
            }
        }

        let next_token = body
            .next_page_token
            .filter(|token| !token.trim().is_empty());
        match next_token {
            Some(token) => {
                if !seen_tokens.insert(token.clone()) {
                    return Err(CatalogError::new(CatalogErrorCode::InvalidResponse));
                }
                page_token = Some(token);
            }
            None => break,
        }
    }

    Ok(models)
}

#[cfg(test)]
mod gemini_selection_tests {
    use super::*;

    #[test]
    fn exclude_redirected_flash_without_hiding_other_models() {
        for (id, available) in [
            ("gemini-2.5-flash", false),
            ("gemini-2.5-flash-lite", true),
            ("gemini-3.1-flash-lite", true),
            ("gemini-3.5-flash-lite", true),
        ] {
            let item = serde_json::from_value(serde_json::json!({
                "name": format!("models/{id}"),
                "supportedGenerationMethods": ["generateContent"]
            })).unwrap();
            assert_eq!(parse_gemini_model(item).is_some(), available, "{id}");
        }
    }
}
