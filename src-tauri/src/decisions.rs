use std::time::Duration;

use serde_json::Value;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::catalog::AnswerProvider;

const GEMINI_DECISIONS_URL: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";
const OPENROUTER_DECISIONS_URL: &str = "https://openrouter.ai/api/v1/decisions";
const DECISION_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionErrorKind {
    BadCredentials,
    MissingAccess,
    PaymentRequired,
    RateLimited,
    Rejected,
    Timeout,
    Network,
    ProviderUnavailable,
    InvalidResponse,
    Cancelled,
    Internal,
}

#[derive(Clone, Debug)]
pub struct DecisionRequestError {
    pub kind: DecisionErrorKind,
}

impl DecisionRequestError {
    fn new(kind: DecisionErrorKind) -> Self {
        Self { kind }
    }
}

async fn wait_for_cancel(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    loop {
        if rx.changed().await.is_err() {
            return;
        }
        if *rx.borrow() {
            return;
        }
    }
}

fn classify_status(status: u16) -> DecisionErrorKind {
    match status {
        401 | 403 => DecisionErrorKind::BadCredentials,
        402 => DecisionErrorKind::PaymentRequired,
        429 => DecisionErrorKind::RateLimited,
        408 | 504 => DecisionErrorKind::Timeout,
        500..=599 => DecisionErrorKind::ProviderUnavailable,
        _ => DecisionErrorKind::Rejected,
    }
}

fn classify_error_body(value: &Value) -> Option<DecisionErrorKind> {
    let error = value.get("error")?;
    if let Some(code) = error.get("code").and_then(Value::as_u64) {
        if let Some(kind) = match code {
            401 | 403 => Some(DecisionErrorKind::BadCredentials),
            402 => Some(DecisionErrorKind::PaymentRequired),
            408 | 504 => Some(DecisionErrorKind::Timeout),
            429 => Some(DecisionErrorKind::RateLimited),
            500..=599 => Some(DecisionErrorKind::ProviderUnavailable),
            _ => None,
        } {
            return Some(kind);
        }
    }
    let status = error
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_uppercase();
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase();
    if status == "UNAUTHENTICATED" || code == "api_key_invalid" {
        return Some(DecisionErrorKind::BadCredentials);
    }
    if status == "PERMISSION_DENIED" {
        return Some(DecisionErrorKind::MissingAccess);
    }
    if code == "safety"
        || code == "prohibited_content"
        || code == "blocklist"
        || code == "image_safety"
        || code == "content_blocked"
    {
        return Some(DecisionErrorKind::Rejected);
    }
    if status == "RESOURCE_EXHAUSTED" {
        return Some(DecisionErrorKind::RateLimited);
    }
    if status == "UNAVAILABLE" {
        return Some(DecisionErrorKind::ProviderUnavailable);
    }
    if status == "INVALID_ARGUMENT" {
        return Some(DecisionErrorKind::Rejected);
    }
    None
}

pub async fn request_decision(
    provider: AnswerProvider,
    body: &Value,
    api_key: &Zeroizing<String>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Value, DecisionRequestError> {
    if *cancel_rx.borrow() {
        return Err(DecisionRequestError::new(DecisionErrorKind::Cancelled));
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| DecisionRequestError::new(DecisionErrorKind::Network))?;
    let request = match provider {
        AnswerProvider::OpenRouter => client
            .post(OPENROUTER_DECISIONS_URL)
            .bearer_auth(api_key.as_str()),
        AnswerProvider::Gemini => client
            .post(GEMINI_DECISIONS_URL)
            .header("x-goog-api-key", api_key.as_str()),
    };
    let send_future = request
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .timeout(DECISION_REQUEST_TIMEOUT)
        .json(body)
        .send();
    let response = tokio::select! {
        biased;
        _ = wait_for_cancel(cancel_rx) => {
            return Err(DecisionRequestError::new(DecisionErrorKind::Cancelled));
        }
        result = send_future => {
            match result {
                Ok(response) => response,
                Err(error) => {
                    let kind = if error.is_timeout() {
                        DecisionErrorKind::Timeout
                    } else {
                        DecisionErrorKind::Network
                    };
                    return Err(DecisionRequestError::new(kind));
                }
            }
        }
    };
    let status = response.status().as_u16();
    let read_future = response.bytes();
    let bytes = tokio::select! {
        biased;
        _ = wait_for_cancel(cancel_rx) => {
            return Err(DecisionRequestError::new(DecisionErrorKind::Cancelled));
        }
        result = read_future => {
            match result {
                Ok(bytes) => bytes,
                Err(error) => {
                    if error.is_timeout() {
                        return Err(DecisionRequestError::new(DecisionErrorKind::Timeout));
                    }
                    return Err(DecisionRequestError::new(DecisionErrorKind::Network));
                }
            }
        }
    };
    let parsed: Option<Value> = serde_json::from_slice(&bytes).ok();
    if !(200..300).contains(&status) {
        let kind = parsed
            .as_ref()
            .and_then(classify_error_body)
            .unwrap_or_else(|| classify_status(status));
        return Err(DecisionRequestError::new(kind));
    }
    parsed
        .filter(Value::is_object)
        .ok_or_else(|| DecisionRequestError::new(DecisionErrorKind::InvalidResponse))
}
