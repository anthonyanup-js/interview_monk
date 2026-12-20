use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::catalog::{AnswerProvider, ModelInfo};

pub const FIRST_TEXT_DEADLINE: Duration = Duration::from_secs(5);
pub const INACTIVITY_DEADLINE: Duration = Duration::from_secs(8);

const OPENROUTER_CHAT_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerErrorCode {
    MissingKey,
    VaultError,
    BadCredentials,
    MissingAccess,
    PaymentRequired,
    RateLimited,
    ModelUnavailable,
    Timeout,
    Network,
    ProviderUnavailable,
    RequestRejected,
    InvalidResponse,
    Blocked,
    OutputLimit,
    EmptyResponse,
    Interrupted,
    MemoryLimit,
    Stopped,
    Internal,
}

impl AnswerErrorCode {
    pub fn message(self) -> &'static str {
        match self {
            Self::MissingKey => "Save a key for this provider before sending an answer request.",
            Self::VaultError => "The saved key could not be read from the credential vault.",
            Self::BadCredentials => {
                "The provider rejected the saved API key. End the session and edit the key in setup before trying again."
            }
            Self::MissingAccess => {
                "This key does not have access to the selected model or feature."
            }
            Self::PaymentRequired => {
                "The provider account has insufficient credits or quota for this request."
            }
            Self::RateLimited => {
                "The provider rate-limited this request. Wait for the retry delay before trying again."
            }
            Self::ModelUnavailable => {
                "The selected model is not available for this key or account. Choose another model."
            }
            Self::Timeout => "The answer request timed out.",
            Self::Network => {
                "Could not reach the provider. Check your connection and try again."
            }
            Self::ProviderUnavailable => {
                "The provider is temporarily unavailable. Try again later or choose another model."
            }
            Self::RequestRejected => "The provider rejected the answer request.",
            Self::InvalidResponse => "The provider returned an unrecognized response.",
            Self::Blocked => "The provider blocked or filtered this response.",
            Self::OutputLimit => {
                "The provider stopped at its output limit. The answer is incomplete."
            }
            Self::EmptyResponse => "The provider returned an empty response.",
            Self::Interrupted => {
                "The connection ended before the answer finished. The partial answer was preserved."
            }
            Self::MemoryLimit => {
                "The answer reached the in-memory response limit and was stopped. The partial answer was preserved."
            }
            Self::Stopped => "The answer was stopped.",
            Self::Internal => "The answer request could not be started.",
        }
    }
}

pub struct AnswerTransport {
    pub provider: AnswerProvider,
    pub credential_revision: u64,
    pub client: reqwest::Client,
    pub api_key: Zeroizing<String>,
}

pub fn build_client() -> Result<reqwest::Client, AnswerErrorCode> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| AnswerErrorCode::Network)
}

pub struct AnswerPlan {
    pub provider: AnswerProvider,
    pub model: ModelInfo,
    pub system_instruction: String,
    pub parts: Vec<String>,
    pub prefer_low_latency: bool,
    pub lower_gemini_thinking: bool,
    pub max_answer_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamStatus {
    Completed,
    Stopped,
    Failed,
    Incomplete,
}

pub struct StreamOutcome {
    pub status: StreamStatus,
    pub text: String,
    pub error_code: Option<AnswerErrorCode>,
    pub error_message: Option<String>,
    pub retry_after_secs: Option<u64>,
    pub first_visible_text_ms: Option<u64>,
    pub first_code_line_ms: Option<u64>,
    pub total_ms: u64,
}

impl StreamOutcome {
    fn simple(
        status: StreamStatus,
        text: String,
        error_code: Option<AnswerErrorCode>,
        error_message: Option<String>,
        retry_after_secs: Option<u64>,
        first_visible_text_ms: Option<u64>,
        first_code_line_ms: Option<u64>,
        total_ms: u64,
    ) -> Self {
        Self {
            status,
            text,
            error_code,
            error_message,
            retry_after_secs,
            first_visible_text_ms,
            first_code_line_ms,
            total_ms,
        }
    }
}

#[derive(Serialize)]
struct OpenRouterMessage<'a> {
    role: &'a str,
    content: OpenRouterContent<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum OpenRouterContent<'a> {
    Text(&'a str),
    Parts(Vec<OpenRouterTextPart<'a>>),
}

#[derive(Serialize)]
struct OpenRouterTextPart<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    text: &'a str,
}

#[derive(Serialize)]
struct OpenRouterProviderPreference {
    sort: &'static str,
}

#[derive(Serialize)]
struct OpenRouterRequest<'a> {
    model: &'a str,
    stream: bool,
    messages: Vec<OpenRouterMessage<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<OpenRouterProviderPreference>,
}

#[derive(Serialize)]
struct GeminiTextPart<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct GeminiContent<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'a str>,
    parts: Vec<GeminiTextPart<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiThinkingConfig {
    thinking_level: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiGenerationConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_config: Option<GeminiThinkingConfig>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiRequest<'a> {
    system_instruction: GeminiContent<'a>,
    contents: Vec<GeminiContent<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_config: Option<GeminiGenerationConfig>,
}

fn valid_gemini_model_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
}

async fn wait_for_cancel(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

fn elapsed_ms(started: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(started).as_millis() as u64
}

fn total_ms(started: Instant) -> u64 {
    elapsed_ms(started, Instant::now())
}

fn outcome_stopped(
    text: String,
    started: Instant,
    first_visible_text_ms: Option<u64>,
    first_code_line_ms: Option<u64>,
) -> StreamOutcome {
    StreamOutcome::simple(
        StreamStatus::Stopped,
        text,
        Some(AnswerErrorCode::Stopped),
        None,
        None,
        first_visible_text_ms,
        first_code_line_ms,
        total_ms(started),
    )
}

fn outcome_failed(
    code: AnswerErrorCode,
    message: Option<String>,
    text: String,
    retry_after_secs: Option<u64>,
    started: Instant,
    first_visible_text_ms: Option<u64>,
    first_code_line_ms: Option<u64>,
) -> StreamOutcome {
    StreamOutcome::simple(
        StreamStatus::Failed,
        text,
        Some(code),
        Some(message.unwrap_or_else(|| code.message().to_string())),
        retry_after_secs,
        first_visible_text_ms,
        first_code_line_ms,
        total_ms(started),
    )
}

fn outcome_incomplete(
    code: AnswerErrorCode,
    message: Option<String>,
    text: String,
    retry_after_secs: Option<u64>,
    started: Instant,
    first_visible_text_ms: Option<u64>,
    first_code_line_ms: Option<u64>,
) -> StreamOutcome {
    StreamOutcome::simple(
        StreamStatus::Incomplete,
        text,
        Some(code),
        Some(message.unwrap_or_else(|| code.message().to_string())),
        retry_after_secs,
        first_visible_text_ms,
        first_code_line_ms,
        total_ms(started),
    )
}

fn outcome_completed(
    text: String,
    started: Instant,
    first_visible_text_ms: Option<u64>,
    first_code_line_ms: Option<u64>,
) -> StreamOutcome {
    if text.trim().is_empty() {
        return outcome_failed(
            AnswerErrorCode::EmptyResponse,
            None,
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        );
    }
    StreamOutcome::simple(
        StreamStatus::Completed,
        text,
        None,
        None,
        None,
        first_visible_text_ms,
        first_code_line_ms,
        total_ms(started),
    )
}

fn prefix_within_bytes(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = 0usize;
    for (index, character) in value.char_indices() {
        let next = index + character.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    &value[..end]
}

#[derive(Default)]
struct CodeLineTracker {
    line: String,
    inside_fence: bool,
    first_code_ms: Option<u64>,
}

impl CodeLineTracker {
    fn feed(&mut self, delta: &str, elapsed: u64) {
        if self.first_code_ms.is_some() {
            return;
        }
        for character in delta.chars() {
            if character == '\n' {
                let line = std::mem::take(&mut self.line);
                self.complete_line(&line, elapsed);
            } else if character != '\r' {
                self.line.push(character);
            }
        }
        if self.first_code_ms.is_none() && self.inside_fence {
            let trimmed = self.line.trim_start();
            if !trimmed.is_empty()
                && !trimmed.starts_with("```")
                && !trimmed.chars().all(|character| character == '`')
            {
                self.first_code_ms = Some(elapsed);
            }
        }
    }

    fn complete_line(&mut self, line: &str, elapsed: u64) {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            self.inside_fence = !self.inside_fence;
            return;
        }
        if self.inside_fence && !trimmed.is_empty() && self.first_code_ms.is_none() {
            self.first_code_ms = Some(elapsed);
        }
    }
}

struct SseParser {
    buffer: Vec<u8>,
    data_lines: Vec<String>,
}

impl SseParser {
    fn new() -> Self {
        Self {
            buffer: Vec::new(),
            data_lines: Vec::new(),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, ()> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        loop {
            let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') else {
                break;
            };
            let mut line_bytes: Vec<u8> = self.buffer.drain(..=position).collect();
            line_bytes.pop();
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = std::str::from_utf8(&line_bytes).map_err(|_| ())?;
            if line.is_empty() {
                if !self.data_lines.is_empty() {
                    events.push(self.data_lines.join("\n"));
                    self.data_lines.clear();
                }
            } else if line.starts_with(':') {
                // SSE comment such as ": OPENROUTER PROCESSING".
            } else if let Some(rest) = line.strip_prefix("data:") {
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                self.data_lines.push(rest.to_string());
            } else if line.starts_with("event:")
                || line.starts_with("id:")
                || line.starts_with("retry:")
            {
                // Fields that are not needed for answer deltas.
            }
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Vec<String>, ()> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let mut tail = std::mem::take(&mut self.buffer);
            if tail.last() == Some(&b'\r') {
                tail.pop();
            }
            if !tail.is_empty() {
                let line = std::str::from_utf8(&tail).map_err(|_| ())?;
                if line.starts_with(':') {
                    // Ignore a trailing comment.
                } else if let Some(rest) = line.strip_prefix("data:") {
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    self.data_lines.push(rest.to_string());
                }
            }
        }
        if !self.data_lines.is_empty() {
            events.push(self.data_lines.join("\n"));
            self.data_lines.clear();
        }
        Ok(events)
    }
}

struct ParsedProviderError {
    code: AnswerErrorCode,
    retry_after_secs: Option<u64>,
}

struct ParsedEvent {
    text: Option<String>,
    finish_reason: Option<String>,
    error: Option<ParsedProviderError>,
    blocked: bool,
}

impl Default for ParsedEvent {
    fn default() -> Self {
        Self {
            text: None,
            finish_reason: None,
            error: None,
            blocked: false,
        }
    }
}

fn parse_u64_value(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    if let Some(number) = value.as_i64() {
        return if number >= 0 { Some(number as u64) } else { None };
    }
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        if let Ok(number) = trimmed.parse::<u64>() {
            return Some(number);
        }
    }
    None
}

fn parse_retry_seconds_from_value(value: &Value) -> Option<u64> {
    if let Some(ms) = value
        .get("retry_after_ms")
        .and_then(parse_u64_value)
        .or_else(|| value.get("retryAfterMs").and_then(parse_u64_value))
    {
        return Some(ms.div_ceil(1000));
    }
    if let Some(seconds) = value
        .get("retry_after")
        .and_then(parse_u64_value)
        .or_else(|| value.get("retryAfter").and_then(parse_u64_value))
    {
        return Some(seconds);
    }
    if let Some(delay) = value
        .get("retryDelay")
        .or_else(|| value.get("retry_delay"))
        .and_then(|entry| entry.as_str())
    {
        let trimmed = delay.trim().trim_end_matches('s');
        if let Ok(seconds) = trimmed.parse::<f64>() {
            if seconds.is_finite() && seconds > 0.0 {
                return Some(seconds.ceil() as u64);
            }
        }
    }
    if let Some(details) = value.get("details").and_then(|entry| entry.as_array()) {
        for detail in details {
            if let Some(delay) = detail
                .get("retryDelay")
                .or_else(|| detail.get("retry_delay"))
                .and_then(|entry| entry.as_str())
            {
                let trimmed = delay.trim().trim_end_matches('s');
                if let Ok(seconds) = trimmed.parse::<f64>() {
                    if seconds.is_finite() && seconds > 0.0 {
                        return Some(seconds.ceil() as u64);
                    }
                }
            }
        }
    }
    None
}

fn status_to_error_code(status: u16) -> AnswerErrorCode {
    match status {
        401 => AnswerErrorCode::BadCredentials,
        402 => AnswerErrorCode::PaymentRequired,
        403 => AnswerErrorCode::MissingAccess,
        404 => AnswerErrorCode::ModelUnavailable,
        408 | 524 => AnswerErrorCode::Timeout,
        429 => AnswerErrorCode::RateLimited,
        400 | 409 | 413 | 422 => AnswerErrorCode::RequestRejected,
        500..=599 => AnswerErrorCode::ProviderUnavailable,
        _ => AnswerErrorCode::RequestRejected,
    }
}

fn classify_provider_error_object(error: &Value) -> ParsedProviderError {
    let numeric_code = error.get("code").and_then(parse_u64_value);
    let status_text = error
        .get("status")
        .or_else(|| error.get("type"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let message_text = error
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let combined = format!("{status_text} {message_text}");
    let code = if let Some(numeric) = numeric_code {
        if numeric == 403
            && (combined.contains("guardrail")
                || combined.contains("blocked")
                || combined.contains("safety")
                || combined.contains("prompt injection"))
        {
            AnswerErrorCode::Blocked
        } else {
            status_to_error_code(numeric.min(u16::MAX as u64) as u16)
        }
    } else if combined.contains("api_key_invalid")
        || combined.contains("api key not valid")
        || combined.contains("invalid api key")
        || combined.contains("unauthorized")
        || combined.contains("authentication")
    {
        AnswerErrorCode::BadCredentials
    } else if combined.contains("insufficient_quota")
        || combined.contains("insufficient credits")
        || combined.contains("payment")
        || combined.contains("billing")
    {
        AnswerErrorCode::PaymentRequired
    } else if combined.contains("rate_limit")
        || combined.contains("rate limit")
        || combined.contains("too many requests")
        || combined.contains("resource_exhausted")
    {
        AnswerErrorCode::RateLimited
    } else if combined.contains("blocked")
        || combined.contains("content_filter")
        || combined.contains("moderation")
        || combined.contains("safety")
    {
        AnswerErrorCode::Blocked
    } else if combined.contains("permission")
        || combined.contains("forbidden")
        || combined.contains("access")
    {
        AnswerErrorCode::MissingAccess
    } else if combined.contains("model") && combined.contains("not found") {
        AnswerErrorCode::ModelUnavailable
    } else if combined.contains("timeout") || combined.contains("timed out") {
        AnswerErrorCode::Timeout
    } else if combined.contains("overloaded")
        || combined.contains("unavailable")
        || combined.contains("server_error")
        || combined.contains("provider returned error")
    {
        AnswerErrorCode::ProviderUnavailable
    } else if combined.contains("network")
        || combined.contains("connection")
        || combined.contains("disconnected")
    {
        AnswerErrorCode::Network
    } else {
        AnswerErrorCode::RequestRejected
    };
    ParsedProviderError {
        code,
        retry_after_secs: parse_retry_seconds_from_value(error),
    }
}

fn parse_error_from_value(parsed: &Value) -> Option<ParsedProviderError> {
    let error = parsed.get("error")?;
    if error.is_null() {
        return None;
    }
    if let Some(object) = error.as_object() {
        Some(classify_provider_error_object(&Value::Object(object.clone())))
    } else if let Some(text) = error.as_str() {
        let lower = text.to_ascii_lowercase();
        let code = if lower.contains("rate") || lower.contains("quota") {
            AnswerErrorCode::RateLimited
        } else if lower.contains("auth") || lower.contains("key") {
            AnswerErrorCode::BadCredentials
        } else if lower.contains("blocked") || lower.contains("safety") {
            AnswerErrorCode::Blocked
        } else {
            AnswerErrorCode::ProviderUnavailable
        };
        Some(ParsedProviderError {
            code,
            retry_after_secs: None,
        })
    } else {
        Some(ParsedProviderError {
            code: AnswerErrorCode::ProviderUnavailable,
            retry_after_secs: None,
        })
    }
}

fn process_openrouter_event(parsed: &Value) -> ParsedEvent {
    let mut event = ParsedEvent::default();
    if let Some(error) = parse_error_from_value(parsed) {
        event.error = Some(error);
        return event;
    }
    let Some(choices) = parsed.get("choices").and_then(|value| value.as_array()) else {
        return event;
    };
    let Some(choice) = choices.first() else {
        return event;
    };
    if let Some(finish) = choice.get("finish_reason").and_then(|value| value.as_str()) {
        if !finish.trim().is_empty() {
            event.finish_reason = Some(finish.to_string());
        }
    }
    if let Some(delta) = choice.get("delta") {
        if let Some(content) = delta.get("content") {
            if let Some(text) = content.as_str() {
                if !text.is_empty() {
                    event.text = Some(text.to_string());
                }
            } else if let Some(parts) = content.as_array() {
                let mut combined = String::new();
                for part in parts {
                    if let Some(text) = part.get("text").and_then(|value| value.as_str()) {
                        combined.push_str(text);
                    }
                }
                if !combined.is_empty() {
                    event.text = Some(combined);
                }
            }
        }
    }
    event
}

fn process_gemini_event(parsed: &Value) -> ParsedEvent {
    let mut event = ParsedEvent::default();
    if let Some(error) = parse_error_from_value(parsed) {
        event.error = Some(error);
        return event;
    }
    let blocked_reason = parsed
        .get("promptFeedback")
        .and_then(|feedback| feedback.get("blockReason"))
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty());
    if blocked_reason.is_some() {
        event.blocked = true;
    }
    let Some(candidates) = parsed.get("candidates").and_then(|value| value.as_array()) else {
        return event;
    };
    let Some(candidate) = candidates.first() else {
        return event;
    };
    if let Some(finish) = candidate.get("finishReason").and_then(|value| value.as_str()) {
        if !finish.trim().is_empty() && finish != "FINISH_REASON_UNSPECIFIED" {
            event.finish_reason = Some(finish.to_string());
        }
    }
    if let Some(parts) = candidate
        .get("content")
        .and_then(|content| content.get("parts"))
        .and_then(|parts| parts.as_array())
    {
        let mut combined = String::new();
        for part in parts {
            if part.get("thought").and_then(|value| value.as_bool()) == Some(true) {
                continue;
            }
            if let Some(text) = part.get("text").and_then(|value| value.as_str()) {
                combined.push_str(text);
            }
        }
        if !combined.is_empty() {
            event.text = Some(combined);
        }
    }
    event
}

fn finish_outcome(
    provider: AnswerProvider,
    finish_reason: &str,
    text: String,
    started: Instant,
    first_visible_text_ms: Option<u64>,
    first_code_line_ms: Option<u64>,
) -> StreamOutcome {
    let reason = finish_reason.trim().to_ascii_lowercase();
    let _ = provider;
    match reason.as_str() {
        "stop" | "end_turn" | "stop_sequence" | "eos" | "complete" | "completed"
        | "finished" => {
            outcome_completed(text, started, first_visible_text_ms, first_code_line_ms)
        }
        "length" | "max_tokens" | "max_output_tokens" | "continuation" => outcome_incomplete(
            AnswerErrorCode::OutputLimit,
            None,
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        "content_filter"
        | "safety"
        | "recitation"
        | "language"
        | "blocklist"
        | "prohibited_content"
        | "spii"
        | "image_safety"
        | "image_prohibited_content"
        | "image_recitation"
        | "escalation" => outcome_incomplete(
            AnswerErrorCode::Blocked,
            Some(
                "The provider stopped the response because of content filtering or safety limits."
                    .to_string(),
            ),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        "pup_limited_disabled" => outcome_failed(
            AnswerErrorCode::MissingAccess,
            Some("The provider account is limited or disabled.".to_string()),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        "tool_calls"
        | "function_call"
        | "unexpected_tool_call"
        | "too_many_tool_calls"
        | "malformed_function_call"
        | "missing_thought_signature"
        | "malformed_response" => outcome_failed(
            AnswerErrorCode::InvalidResponse,
            Some("The provider returned a response that cannot be shown.".to_string()),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        "error" => outcome_failed(
            AnswerErrorCode::ProviderUnavailable,
            Some("The provider reported an error while streaming the answer.".to_string()),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        "other" | "finish_reason_unspecified" => outcome_incomplete(
            AnswerErrorCode::Interrupted,
            Some(
                "The provider stopped for an unrecognized reason. The partial answer was preserved."
                    .to_string(),
            ),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
        _ => outcome_incomplete(
            AnswerErrorCode::Interrupted,
            Some(
                "The provider stopped for an unrecognized reason. The partial answer was preserved."
                    .to_string(),
            ),
            text,
            None,
            started,
            first_visible_text_ms,
            first_code_line_ms,
        ),
    }
}

fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    if let Some(value) = headers.get("retry-after-ms").and_then(|entry| entry.to_str().ok()) {
        if let Ok(ms) = value.trim().parse::<u64>() {
            return Some(ms.div_ceil(1000));
        }
    }
    if let Some(value) = headers.get("retry-after").and_then(|entry| entry.to_str().ok()) {
        let trimmed = value.trim();
        if let Ok(seconds) = trimmed.parse::<u64>() {
            return Some(seconds);
        }
        if let Ok(seconds) = trimmed.parse::<f64>() {
            if seconds.is_finite() && seconds > 0.0 {
                return Some(seconds.ceil() as u64);
            }
        }
    }
    None
}

fn retry_delay_from_body(provider: AnswerProvider, body: &str) -> Option<u64> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    if let Some(error) = parsed.get("error") {
        if let Some(seconds) = parse_retry_seconds_from_value(error) {
            return Some(seconds);
        }
    }
    if provider == AnswerProvider::Gemini {
        if let Some(seconds) = parse_retry_seconds_from_value(&parsed) {
            return Some(seconds);
        }
    }
    None
}

fn classify_http_status(
    status: reqwest::StatusCode,
    provider: AnswerProvider,
    body: &str,
) -> AnswerErrorCode {
    let code_number = status.as_u16();
    let lower = body.to_ascii_lowercase();
    if provider == AnswerProvider::Gemini && code_number == 400 {
        if lower.contains("api_key_invalid") || lower.contains("api key not valid") {
            return AnswerErrorCode::BadCredentials;
        }
        if lower.contains("model") && (lower.contains("not found") || lower.contains("not supported"))
        {
            return AnswerErrorCode::ModelUnavailable;
        }
    }
    if code_number == 403
        && (lower.contains("guardrail")
            || lower.contains("blocked")
            || lower.contains("prompt injection")
            || lower.contains("safety"))
    {
        return AnswerErrorCode::Blocked;
    }
    if code_number == 404 {
        return AnswerErrorCode::ModelUnavailable;
    }
    if code_number == 400
        && lower.contains("model")
        && (lower.contains("not found") || lower.contains("does not exist"))
    {
        return AnswerErrorCode::ModelUnavailable;
    }
    status_to_error_code(code_number)
}

pub async fn stream_answer<F>(
    plan: AnswerPlan,
    transport: Arc<AnswerTransport>,
    mut cancel_rx: watch::Receiver<bool>,
    mut on_delta: F,
) -> StreamOutcome
where
    F: FnMut(&str) -> bool,
{
    if transport.provider != plan.provider {
        return outcome_failed(
            AnswerErrorCode::Internal,
            None,
            String::new(),
            None,
            Instant::now(),
            None,
            None,
        );
    }
    let request = match plan.provider {
        AnswerProvider::OpenRouter => {
            if plan.model.id.trim().is_empty() {
                return outcome_failed(
                    AnswerErrorCode::RequestRejected,
                    None,
                    String::new(),
                    None,
                    Instant::now(),
                    None,
                    None,
                );
            }
            let parts: Vec<OpenRouterTextPart<'_>> = plan
                .parts
                .iter()
                .map(|part| OpenRouterTextPart {
                    kind: "text",
                    text: part.as_str(),
                })
                .collect();
            let body = OpenRouterRequest {
                model: plan.model.id.as_str(),
                stream: true,
                messages: vec![
                    OpenRouterMessage {
                        role: "system",
                        content: OpenRouterContent::Text(plan.system_instruction.as_str()),
                    },
                    OpenRouterMessage {
                        role: "user",
                        content: OpenRouterContent::Parts(parts),
                    },
                ],
                provider: if plan.prefer_low_latency {
                    Some(OpenRouterProviderPreference { sort: "latency" })
                } else {
                    None
                },
            };
            transport
                .client
                .post(OPENROUTER_CHAT_URL)
                .bearer_auth(transport.api_key.as_str())
                .json(&body)
        }
        AnswerProvider::Gemini => {
            if !valid_gemini_model_id(plan.model.id.as_str()) {
                return outcome_failed(
                    AnswerErrorCode::RequestRejected,
                    None,
                    String::new(),
                    None,
                    Instant::now(),
                    None,
                    None,
                );
            }
            let parts: Vec<GeminiTextPart<'_>> = plan
                .parts
                .iter()
                .map(|part| GeminiTextPart {
                    text: part.as_str(),
                })
                .collect();
            let body = GeminiRequest {
                system_instruction: GeminiContent {
                    role: None,
                    parts: vec![GeminiTextPart {
                        text: plan.system_instruction.as_str(),
                    }],
                },
                contents: vec![GeminiContent {
                    role: Some("user"),
                    parts,
                }],
                generation_config: if plan.lower_gemini_thinking {
                    Some(GeminiGenerationConfig {
                        thinking_config: Some(GeminiThinkingConfig {
                            thinking_level: "low",
                        }),
                    })
                } else {
                    None
                },
            };
            let url = format!(
                "{}{}:streamGenerateContent?alt=sse",
                GEMINI_BASE_URL, plan.model.id
            );
            transport
                .client
                .post(url)
                .header("x-goog-api-key", transport.api_key.as_str())
                .json(&body)
        }
    };

    let started = Instant::now();
    let cancel = wait_for_cancel(&mut cancel_rx);
    tokio::pin!(cancel);
    let send_future = request.send();
    tokio::pin!(send_future);
    let send_result = tokio::select! {
        _ = &mut cancel => {
            return outcome_stopped(String::new(), started, None, None);
        }
        result = tokio::time::timeout(FIRST_TEXT_DEADLINE, &mut send_future) => result,
    };
    let mut response = match send_result {
        Err(_) => {
            return outcome_incomplete(
                AnswerErrorCode::Timeout,
                Some(format!(
                    "The provider did not send visible text within {} seconds.",
                    FIRST_TEXT_DEADLINE.as_secs()
                )),
                String::new(),
                None,
                started,
                None,
                None,
            );
        }
        Ok(Err(error)) => {
            let code = if error.is_timeout() {
                AnswerErrorCode::Timeout
            } else {
                AnswerErrorCode::Network
            };
            return outcome_failed(code, None, String::new(), None, started, None, None);
        }
        Ok(Ok(response)) => response,
    };

    let status = response.status();
    if !status.is_success() {
        let retry_header = parse_retry_after_header(response.headers());
        let body_result = tokio::select! {
            _ = &mut cancel => {
                return outcome_stopped(String::new(), started, None, None);
            }
            result = tokio::time::timeout(Duration::from_secs(3), response.text()) => result,
        };
        let body = match body_result {
            Ok(Ok(text)) => text,
            _ => String::new(),
        };
        let code = classify_http_status(status, plan.provider, &body);
        let retry_after_secs =
            retry_header.or_else(|| retry_delay_from_body(plan.provider, &body));
        return outcome_failed(
            code,
            None,
            String::new(),
            retry_after_secs,
            started,
            None,
            None,
        );
    }

    let mut parser = SseParser::new();
    let mut text = String::new();
    let mut first_visible_at: Option<Instant> = None;
    let mut first_visible_text_ms: Option<u64> = None;
    let mut first_code_line_ms: Option<u64> = None;
    let mut code_tracker = CodeLineTracker::default();

    loop {
        let deadline = match first_visible_at {
            Some(last) => last + INACTIVITY_DEADLINE,
            None => started + FIRST_TEXT_DEADLINE,
        };
        let now = Instant::now();
        if now >= deadline {
            let message = if first_visible_at.is_none() {
                format!(
                    "The provider did not send visible text within {} seconds.",
                    FIRST_TEXT_DEADLINE.as_secs()
                )
            } else {
                format!(
                    "The provider stopped sending visible text for {} seconds. The partial answer was preserved.",
                    INACTIVITY_DEADLINE.as_secs()
                )
            };
            return outcome_incomplete(
                AnswerErrorCode::Timeout,
                Some(message),
                text,
                None,
                started,
                first_visible_text_ms,
                first_code_line_ms,
            );
        }
        let wait = deadline.saturating_duration_since(now);
        let chunk_result = tokio::select! {
            _ = &mut cancel => {
                return outcome_stopped(text, started, first_visible_text_ms, first_code_line_ms);
            }
            result = tokio::time::timeout(wait, response.chunk()) => result,
        };

        let mut reached_eof = false;
        let events: Vec<String> = match chunk_result {
            Err(_) => {
                let message = if first_visible_at.is_none() {
                    format!(
                        "The provider did not send visible text within {} seconds.",
                        FIRST_TEXT_DEADLINE.as_secs()
                    )
                } else {
                    format!(
                        "The provider stopped sending visible text for {} seconds. The partial answer was preserved.",
                        INACTIVITY_DEADLINE.as_secs()
                    )
                };
                return outcome_incomplete(
                    AnswerErrorCode::Timeout,
                    Some(message),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
            Ok(Err(error)) => {
                if first_visible_at.is_some() {
                    return outcome_incomplete(
                        AnswerErrorCode::Network,
                        Some("The connection was interrupted. The partial answer was preserved.".to_string()),
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
                let code = if error.is_timeout() {
                    AnswerErrorCode::Timeout
                } else {
                    AnswerErrorCode::Network
                };
                return outcome_failed(
                    code,
                    None,
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
            Ok(Ok(None)) => match parser.finish() {
                Ok(remaining) => {
                    if remaining.is_empty() {
                        return if text.trim().is_empty() {
                            outcome_failed(
                                AnswerErrorCode::EmptyResponse,
                                Some("The provider closed the response before sending visible text.".to_string()),
                                text,
                                None,
                                started,
                                first_visible_text_ms,
                                first_code_line_ms,
                            )
                        } else {
                            outcome_incomplete(
                                AnswerErrorCode::Interrupted,
                                Some("The connection closed before the answer finished. The partial answer was preserved.".to_string()),
                                text,
                                None,
                                started,
                                first_visible_text_ms,
                                first_code_line_ms,
                            )
                        };
                    }
                    reached_eof = true;
                    remaining
                }
                Err(_) => {
                    return outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
            },
            Ok(Ok(Some(bytes))) => match parser.push(&bytes) {
                Ok(events) => events,
                Err(_) => {
                    return outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
            },
        };

        for data in events {
            let trimmed = data.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "[DONE]" {
                if text.trim().is_empty() {
                    return outcome_failed(
                        AnswerErrorCode::EmptyResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
                return outcome_completed(
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
            let parsed: Value = match serde_json::from_str(trimmed) {
                Ok(value) => value,
                Err(_) => {
                    return outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
            };
            let event = match plan.provider {
                AnswerProvider::OpenRouter => process_openrouter_event(&parsed),
                AnswerProvider::Gemini => process_gemini_event(&parsed),
            };
            if let Some(error) = event.error {
                return outcome_failed(
                    error.code,
                    None,
                    text,
                    error.retry_after_secs,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
            if event.blocked {
                if text.trim().is_empty() {
                    return outcome_failed(
                        AnswerErrorCode::Blocked,
                        Some("The provider blocked this request.".to_string()),
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                }
                return outcome_incomplete(
                    AnswerErrorCode::Blocked,
                    Some("The provider blocked or filtered the rest of the response. The partial answer was preserved.".to_string()),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
            if let Some(delta) = event.text {
                if !delta.is_empty() {
                    let remaining = plan.max_answer_bytes.saturating_sub(text.len());
                    if delta.len() > remaining {
                        let prefix = prefix_within_bytes(delta.as_str(), remaining);
                        if !prefix.is_empty() {
                            let now = Instant::now();
                            text.push_str(prefix);
                            if first_visible_at.is_none() {
                                first_visible_text_ms = Some(elapsed_ms(started, now));
                            }
                            first_visible_at = Some(now);
                            if first_code_line_ms.is_none() {
                                code_tracker.feed(prefix, elapsed_ms(started, now));
                                first_code_line_ms = code_tracker.first_code_ms;
                            }
                            if !on_delta(prefix) {
                                return outcome_stopped(
                                    text,
                                    started,
                                    first_visible_text_ms,
                                    first_code_line_ms,
                                );
                            }
                        }
                        return outcome_incomplete(
                            AnswerErrorCode::MemoryLimit,
                            None,
                            text,
                            None,
                            started,
                            first_visible_text_ms,
                            first_code_line_ms,
                        );
                    }
                    let now = Instant::now();
                    text.push_str(&delta);
                    if first_visible_at.is_none() {
                        first_visible_text_ms = Some(elapsed_ms(started, now));
                    }
                    first_visible_at = Some(now);
                    let elapsed = elapsed_ms(started, now);
                    if first_code_line_ms.is_none() {
                        code_tracker.feed(&delta, elapsed);
                        first_code_line_ms = code_tracker.first_code_ms;
                    }
                    if !on_delta(&delta) {
                        return outcome_stopped(
                            text,
                            started,
                            first_visible_text_ms,
                            first_code_line_ms,
                        );
                    }
                }
            }
            if let Some(finish_reason) = event.finish_reason {
                return finish_outcome(
                    plan.provider,
                    finish_reason.as_str(),
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
            }
        }
        if reached_eof {
            return if text.trim().is_empty() {
                outcome_failed(
                    AnswerErrorCode::EmptyResponse,
                    Some("The provider closed the response before sending visible text.".to_string()),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                )
            } else {
                outcome_incomplete(
                    AnswerErrorCode::Interrupted,
                    Some("The connection closed before the answer finished. The partial answer was preserved.".to_string()),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                )
            };
        }
    }
}
