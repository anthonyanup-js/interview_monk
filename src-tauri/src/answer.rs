use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::catalog::{AnswerProvider, ModelInfo};
use crate::metrics::{self, ProviderUsage};

pub const FIRST_TEXT_DEADLINE: Duration = Duration::from_secs(25);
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
    ImageUnsupported,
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
            Self::ImageUnsupported => {
                "The provider could not accept the screenshot. Choose another compatible model or retake the screenshot."
            }
            Self::Internal => "The answer request could not be started.",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingKey => "missing_key",
            Self::VaultError => "vault_error",
            Self::BadCredentials => "bad_credentials",
            Self::MissingAccess => "missing_access",
            Self::PaymentRequired => "payment_required",
            Self::RateLimited => "rate_limited",
            Self::ModelUnavailable => "model_unavailable",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::ProviderUnavailable => "provider_unavailable",
            Self::RequestRejected => "request_rejected",
            Self::InvalidResponse => "invalid_response",
            Self::Blocked => "blocked",
            Self::OutputLimit => "output_limit",
            Self::EmptyResponse => "empty_response",
            Self::Interrupted => "interrupted",
            Self::MemoryLimit => "memory_limit",
            Self::Stopped => "stopped",
            Self::ImageUnsupported => "image_unsupported",
            Self::Internal => "internal",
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
        .pool_idle_timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| AnswerErrorCode::Network)
}

#[derive(Clone, Debug)]
pub struct AnswerImage {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

pub struct AnswerTimeline {
    session_started_at: Instant,
    dispatch_session_ms: AtomicU64,
    dispatched: AtomicBool,
}

impl AnswerTimeline {
    pub fn new(session_started_at: Instant) -> Self {
        Self {
            session_started_at,
            dispatch_session_ms: AtomicU64::new(0),
            dispatched: AtomicBool::new(false),
        }
    }

    pub fn mark_dispatch(&self, dispatched_at: Instant) {
        let milliseconds = dispatched_at
            .saturating_duration_since(self.session_started_at)
            .as_millis()
            .min(u64::MAX as u128) as u64;
        self.dispatch_session_ms
            .store(milliseconds, Ordering::SeqCst);
        self.dispatched.store(true, Ordering::SeqCst);
    }

    pub fn dispatch_session_ms(&self) -> Option<u64> {
        self.dispatched
            .load(Ordering::SeqCst)
            .then(|| self.dispatch_session_ms.load(Ordering::SeqCst))
    }
}

pub struct AnswerPlan {
    pub provider: AnswerProvider,
    pub model: ModelInfo,
    pub system_instruction: String,
    pub parts: Vec<String>,
    pub prefer_low_latency: bool,
    pub lower_gemini_thinking: bool,
    pub max_answer_bytes: usize,
    pub image: Option<AnswerImage>,
    pub code_only: bool,
    pub timeline: Option<Arc<AnswerTimeline>>,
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
    pub usage: Option<ProviderUsage>,
    pub first_useful_text_ms: Option<u64>,
    pub first_useful_kind: Option<String>,
    pub first_closed_code_block_ms: Option<u64>,
    pub unfinished_code_block: bool,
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
            usage: None,
            first_useful_text_ms: None,
            first_useful_kind: None,
            first_closed_code_block_ms: None,
            unfinished_code_block: false,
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
    Parts(Vec<OpenRouterPart<'a>>),
}

#[derive(Serialize)]
struct OpenRouterImageUrl<'a> {
    url: &'a str,
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum OpenRouterPart<'a> {
    #[serde(rename = "text")]
    Text { text: &'a str },
    #[serde(rename = "image_url")]
    ImageUrl { image_url: OpenRouterImageUrl<'a> },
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
#[serde(rename_all = "camelCase")]
struct GeminiInlineData<'a> {
    mime_type: &'a str,
    data: &'a str,
}

#[derive(Serialize)]
#[serde(untagged)]
enum GeminiPart<'a> {
    Text { text: &'a str },
    InlineData {
        #[serde(rename = "inlineData")]
        inline_data: GeminiInlineData<'a>,
    },
}

#[derive(Serialize)]
struct GeminiContent<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'a str>,
    parts: Vec<GeminiPart<'a>>,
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

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0usize;
    while index + 3 <= bytes.len() {
        let chunk = ((bytes[index] as u32) << 16)
            | ((bytes[index + 1] as u32) << 8)
            | (bytes[index + 2] as u32);
        output.push(TABLE[((chunk >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((chunk >> 12) & 0x3f) as usize] as char);
        output.push(TABLE[((chunk >> 6) & 0x3f) as usize] as char);
        output.push(TABLE[(chunk & 0x3f) as usize] as char);
        index += 3;
    }
    let remaining = bytes.len().saturating_sub(index);
    if remaining == 1 {
        let chunk = (bytes[index] as u32) << 16;
        output.push(TABLE[((chunk >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((chunk >> 12) & 0x3f) as usize] as char);
        output.push('=');
        output.push('=');
    } else if remaining == 2 {
        let chunk = ((bytes[index] as u32) << 16) | ((bytes[index + 1] as u32) << 8);
        output.push(TABLE[((chunk >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((chunk >> 12) & 0x3f) as usize] as char);
        output.push(TABLE[((chunk >> 6) & 0x3f) as usize] as char);
        output.push('=');
    }
    output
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
    fence_has_content: bool,
    first_code_ms: Option<u64>,
    first_completed_code_line_ms: Option<u64>,
    first_closed_block_ms: Option<u64>,
}

impl CodeLineTracker {
    fn feed(&mut self, delta: &str, elapsed: u64) {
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
                self.fence_has_content = true;
            }
        }
    }

    fn complete_line(&mut self, line: &str, elapsed: u64) {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if self.inside_fence {
                if self.fence_has_content && self.first_closed_block_ms.is_none() {
                    self.first_closed_block_ms = Some(elapsed);
                }
                self.fence_has_content = false;
            }
            self.inside_fence = !self.inside_fence;
            return;
        }
        if self.inside_fence && !trimmed.is_empty() {
            self.fence_has_content = true;
            if self.first_code_ms.is_none() {
                self.first_code_ms = Some(elapsed);
            }
            if self.first_completed_code_line_ms.is_none() {
                self.first_completed_code_line_ms = Some(elapsed);
            }
        }
    }

    fn finish(&mut self, elapsed: u64) -> (Option<u64>, bool) {
        let line = std::mem::take(&mut self.line);
        if !line.trim().is_empty() {
            self.complete_line(&line, elapsed);
        }
        (self.first_closed_block_ms, self.inside_fence)
    }
}

#[derive(Clone, Default)]
struct ContentTracker {
    buffer: String,
    first_useful_ms: Option<u64>,
    first_useful_kind: Option<String>,
    code_only: bool,
}

impl ContentTracker {
    fn new(code_only: bool) -> Self {
        Self {
            code_only,
            ..Self::default()
        }
    }

    fn feed(&mut self, delta: &str, elapsed: u64, tracker: &CodeLineTracker) {
        if self.first_useful_ms.is_some() {
            return;
        }
        if self.code_only {
            if let Some(completed_ms) = tracker.first_completed_code_line_ms {
                self.first_useful_ms = Some(completed_ms);
                self.first_useful_kind = Some("code".to_string());
            }
            return;
        }
        let remaining_capacity = 8_192usize.saturating_sub(self.buffer.len());
        if remaining_capacity == 0 {
            return;
        }
        let mut slice = delta;
        if delta.len() > remaining_capacity {
            let mut end = 0usize;
            for (index, character) in delta.char_indices() {
                let next = index + character.len_utf8();
                if next > remaining_capacity {
                    break;
                }
                end = next;
            }
            slice = &delta[..end];
        }
        self.buffer.push_str(slice);
        if let Some((kind, _)) = detect_first_useful(self.buffer.as_str()) {
            self.first_useful_ms = Some(elapsed);
            self.first_useful_kind = Some(kind.to_string());
        }
    }

    fn finalize(&mut self, elapsed: u64, tracker: &CodeLineTracker) {
        if self.code_only
            && self.first_useful_ms.is_none()
            && tracker.first_completed_code_line_ms.is_some()
        {
            self.first_useful_ms = Some(elapsed);
            self.first_useful_kind = Some("code".to_string());
        }
    }
}

fn strip_greeting_prefix(mut candidate: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "i would be happy to",
        "i'd be happy to",
        "great question",
        "good question",
        "of course",
        "no problem",
        "happy to",
        "here is",
        "here are",
        "here's",
        "below is",
        "below are",
        "let me",
        "let's",
        "certainly",
        "absolutely",
        "sure",
        "yes",
        "no",
    ];
    loop {
        let lower = candidate.to_ascii_lowercase();
        let mut matched = None;
        for prefix in PREFIXES {
            if !lower.starts_with(*prefix) {
                continue;
            }
            let rest = &candidate[prefix.len()..];
            let boundary = rest
                .chars()
                .next()
                .map(|character| !character.is_alphanumeric())
                .unwrap_or(true);
            if boundary {
                matched = Some(prefix.len());
                break;
            }
        }
        let Some(index) = matched else {
            break;
        };
        candidate = candidate[index..]
            .trim_start_matches(|character: char| !character.is_alphanumeric());
        if candidate.is_empty() {
            break;
        }
    }
    candidate
}

fn detect_first_useful(buffer: &str) -> Option<(&'static str, usize)> {
    let mut inside_fence = false;
    let mut offset = 0usize;
    for raw_line in buffer.split_inclusive('\n') {
        let line_len = raw_line.len();
        let complete_line = raw_line.ends_with('\n');
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            inside_fence = !inside_fence;
            offset += line_len;
            continue;
        }
        if inside_fence {
            offset += line_len;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            offset += line_len;
            continue;
        }
        let candidate = strip_greeting_prefix(trimmed);
        let words = candidate
            .split_whitespace()
            .filter(|word| word.chars().any(|character| character.is_alphanumeric()))
            .count();
        if words == 0 {
            offset += line_len;
            continue;
        }
        let candidate_trimmed = candidate.trim_end();
        let ends_label = candidate_trimmed.ends_with(':');
        if ends_label && words <= 6 {
            offset += line_len;
            continue;
        }
        let ends_sentence = matches!(
            candidate_trimmed.chars().last(),
            Some('.' | '!' | '?' | ';')
        );
        if !complete_line && !ends_sentence && words < 4 {
            offset += line_len;
            continue;
        }
        let candidate_lower = candidate.to_ascii_lowercase();
        let clarification_starts = [
            "could you", "can you", "would you", "what is", "what are", "which ",
            "please provide", "please share", "please paste", "please clarify",
            "do you mean", "is it", "are you asking", "i need", "can i see",
            "what does", "where is",
        ];
        let is_clarification = candidate_trimmed.ends_with('?')
            || clarification_starts
                .iter()
                .any(|prefix| candidate_lower.starts_with(*prefix));
        let kind = if is_clarification { "clarification" } else { "solution" };
        return Some((kind, offset));
    }
    None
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

fn openrouter_model_matches(expected: &str, parsed: &Value) -> bool {
    let has_content = parsed.get("choices").and_then(Value::as_array)
        .is_some_and(|choices| choices.iter().any(|choice| choice.get("delta").is_some()));
    match parsed.get("model").and_then(Value::as_str) {
        Some(model) => model == expected,
        None => !has_content,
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

fn with_stream_metrics(
    mut outcome: StreamOutcome,
    usage: &Option<ProviderUsage>,
    content: &ContentTracker,
    tracker: &mut CodeLineTracker,
    started: Instant,
) -> StreamOutcome {
    let finished_at = elapsed_ms(started, Instant::now());
    let (closed_block_ms, unfinished_block) = tracker.finish(finished_at);
    let mut content = content.clone();
    content.finalize(finished_at, tracker);
    outcome.usage = usage.clone();
    outcome.first_useful_text_ms = content.first_useful_ms;
    outcome.first_useful_kind = content.first_useful_kind.clone();
    outcome.first_closed_code_block_ms = closed_block_ms;
    outcome.unfinished_code_block = unfinished_block;
    outcome
}

pub(crate) fn openrouter_request(
    plan: &AnswerPlan,
    transport: &AnswerTransport,
) -> reqwest::RequestBuilder {
    let image_data_url = plan.image.as_ref().map(|image| {
        format!(
            "data:{};base64,{}",
            image.mime_type,
            base64_encode(image.bytes.as_slice())
        )
    });
    // A single text block preserves context order across upstream chat models.
    let user_text = plan.parts.join("\n\n");
    let content = if let Some(data_url) = image_data_url.as_deref() {
        OpenRouterContent::Parts(vec![
            OpenRouterPart::Text { text: user_text.as_str() },
            OpenRouterPart::ImageUrl {
                image_url: OpenRouterImageUrl { url: data_url },
            },
        ])
    } else {
        OpenRouterContent::Text(user_text.as_str())
    };
    let instruction = format!(
        "{}\n\nThe selected model ID is {}. If asked which model is selected, report this ID. Do not claim a different model identity.",
        plan.system_instruction, plan.model.id
    );
    let body = OpenRouterRequest {
        model: plan.model.id.as_str(),
        stream: true,
        messages: vec![
            OpenRouterMessage {
                role: "system",
                content: OpenRouterContent::Text(instruction.as_str()),
            },
            OpenRouterMessage {
                role: "user",
                content,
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
            if plan.model.id.trim().is_empty()
                || matches!(plan.model.id.as_str(), "openrouter/auto" | "openrouter/free") {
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
            openrouter_request(&plan, &transport)
        }
        AnswerProvider::Gemini => {
            if plan.model.id.eq_ignore_ascii_case(crate::catalog::REDIRECTED_FLASH) {
                return outcome_failed(
                    AnswerErrorCode::ModelUnavailable,
                    Some(crate::catalog::FLASH_MIGRATION.to_string()),
                    String::new(), None, Instant::now(), None, None,
                );
            }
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
            let image_base64 = plan
                .image
                .as_ref()
                .map(|image| base64_encode(image.bytes.as_slice()));
            let mut parts: Vec<GeminiPart<'_>> = plan
                .parts
                .iter()
                .map(|part| GeminiPart::Text {
                    text: part.as_str(),
                })
                .collect();
            if let (Some(image), Some(data)) = (plan.image.as_ref(), image_base64.as_deref()) {
                parts.push(GeminiPart::InlineData {
                    inline_data: GeminiInlineData {
                        mime_type: image.mime_type.as_str(),
                        data,
                    },
                });
            }
            let body = GeminiRequest {
                system_instruction: GeminiContent {
                    role: None,
                    parts: vec![GeminiPart::Text {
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
    if let Some(timeline) = plan.timeline.as_ref() {
        timeline.mark_dispatch(started);
    }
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
        let mut code = classify_http_status(status, plan.provider, &body);
        if plan.image.is_some() && code == AnswerErrorCode::RequestRejected {
            code = AnswerErrorCode::ImageUnsupported;
        }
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
    let mut content_tracker = ContentTracker::new(plan.code_only);
    let mut usage: Option<ProviderUsage> = None;
    let mut pending_finish_reason: Option<String> = None;

    loop {
        let deadline = match first_visible_at {
            Some(last) => last + INACTIVITY_DEADLINE,
            None => started + FIRST_TEXT_DEADLINE,
        };
        let now = Instant::now();
        if now >= deadline {
            if let Some(finish_reason) = pending_finish_reason.take() {
                let outcome = finish_outcome(
                    plan.provider,
                    finish_reason.as_str(),
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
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
            let outcome = outcome_incomplete(
                AnswerErrorCode::Timeout,
                Some(message),
                text,
                None,
                started,
                first_visible_text_ms,
                first_code_line_ms,
            );
            return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
        }
        let wait = deadline.saturating_duration_since(now);
        let chunk_result = tokio::select! {
            _ = &mut cancel => {
                let outcome = outcome_stopped(text, started, first_visible_text_ms, first_code_line_ms);
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            result = tokio::time::timeout(wait, response.chunk()) => result,
        };

        let mut reached_eof = false;
        let events: Vec<String> = match chunk_result {
            Err(_) => {
                if let Some(finish_reason) = pending_finish_reason.take() {
                    let outcome = finish_outcome(
                        plan.provider,
                        finish_reason.as_str(),
                        text,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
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
                let outcome = outcome_incomplete(
                    AnswerErrorCode::Timeout,
                    Some(message),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            Ok(Err(error)) => {
                if let Some(finish_reason) = pending_finish_reason.take() {
                    let outcome = finish_outcome(
                        plan.provider,
                        finish_reason.as_str(),
                        text,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
                if first_visible_at.is_some() {
                    let outcome = outcome_incomplete(
                        AnswerErrorCode::Network,
                        Some("The connection was interrupted. The partial answer was preserved.".to_string()),
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
                let code = if error.is_timeout() {
                    AnswerErrorCode::Timeout
                } else {
                    AnswerErrorCode::Network
                };
                let outcome = outcome_failed(
                    code,
                    None,
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            Ok(Ok(None)) => match parser.finish() {
                Ok(remaining) => {
                    if remaining.is_empty() {
                        let outcome = if let Some(finish_reason) = pending_finish_reason.take() {
                            finish_outcome(
                                plan.provider,
                                finish_reason.as_str(),
                                text,
                                started,
                                first_visible_text_ms,
                                first_code_line_ms,
                            )
                        } else if text.trim().is_empty() {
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
                        return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                    }
                    reached_eof = true;
                    remaining
                }
                Err(_) => {
                    let outcome = outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
            },
            Ok(Ok(Some(bytes))) => match parser.push(&bytes) {
                Ok(events) => events,
                Err(_) => {
                    let outcome = outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
            },
        };

        for data in events {
            let trimmed = data.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "[DONE]" {
                if let Some(finish_reason) = pending_finish_reason.take() {
                    let outcome = finish_outcome(
                        plan.provider,
                        finish_reason.as_str(),
                        text,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
                if text.trim().is_empty() {
                    let outcome = outcome_failed(
                        AnswerErrorCode::EmptyResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
                let outcome = outcome_completed(
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            let parsed: Value = match serde_json::from_str(trimmed) {
                Ok(value) => value,
                Err(_) => {
                    let outcome = outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        None,
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
            };
            if plan.provider == AnswerProvider::OpenRouter {
                if !openrouter_model_matches(plan.model.id.as_str(), &parsed) {
                    let outcome = outcome_failed(
                        AnswerErrorCode::InvalidResponse,
                        Some("OpenRouter returned a different or unidentifiable model. The response was stopped.".to_string()),
                        text, None, started, first_visible_text_ms, first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
            }
            match plan.provider {
                AnswerProvider::OpenRouter => {
                    if let Some(next_usage) = metrics::parse_openrouter_usage(&parsed) {
                        usage = Some(next_usage);
                    }
                }
                AnswerProvider::Gemini => {
                    if let Some(next_usage) = metrics::parse_gemini_usage(&parsed) {
                        usage = Some(next_usage);
                    }
                }
            }
            let event = match plan.provider {
                AnswerProvider::OpenRouter => process_openrouter_event(&parsed),
                AnswerProvider::Gemini => process_gemini_event(&parsed),
            };
            if let Some(error) = event.error {
                let code = if plan.image.is_some() && error.code == AnswerErrorCode::RequestRejected {
                    AnswerErrorCode::ImageUnsupported
                } else {
                    error.code
                };
                let outcome = outcome_failed(
                    code,
                    None,
                    text,
                    error.retry_after_secs,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            if event.blocked {
                if text.trim().is_empty() {
                    let outcome = outcome_failed(
                        AnswerErrorCode::Blocked,
                        Some("The provider blocked this request.".to_string()),
                        text,
                        None,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
                let outcome = outcome_incomplete(
                    AnswerErrorCode::Blocked,
                    Some("The provider blocked or filtered the rest of the response. The partial answer was preserved.".to_string()),
                    text,
                    None,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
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
                            let elapsed = elapsed_ms(started, now);
                            code_tracker.feed(prefix, elapsed);
                            content_tracker.feed(prefix, elapsed, &code_tracker);
                            if first_code_line_ms.is_none() {
                                first_code_line_ms = code_tracker.first_code_ms;
                            }
                            if !on_delta(prefix) {
                                let outcome = outcome_stopped(
                                    text,
                                    started,
                                    first_visible_text_ms,
                                    first_code_line_ms,
                                );
                                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                            }
                        }
                        let outcome = outcome_incomplete(
                            AnswerErrorCode::MemoryLimit,
                            None,
                            text,
                            None,
                            started,
                            first_visible_text_ms,
                            first_code_line_ms,
                        );
                        return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                    }
                    let now = Instant::now();
                    text.push_str(&delta);
                    if first_visible_at.is_none() {
                        first_visible_text_ms = Some(elapsed_ms(started, now));
                    }
                    first_visible_at = Some(now);
                    let elapsed = elapsed_ms(started, now);
                    code_tracker.feed(&delta, elapsed);
                    content_tracker.feed(&delta, elapsed, &code_tracker);
                    if first_code_line_ms.is_none() {
                        first_code_line_ms = code_tracker.first_code_ms;
                    }
                    if !on_delta(&delta) {
                        let outcome = outcome_stopped(
                            text,
                            started,
                            first_visible_text_ms,
                            first_code_line_ms,
                        );
                        return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                    }
                }
            }
            if let Some(finish_reason) = event.finish_reason {
                if plan.provider == AnswerProvider::OpenRouter
                    && usage.is_none()
                    && pending_finish_reason.is_none()
                {
                    pending_finish_reason = Some(finish_reason);
                    continue;
                }
                let outcome = finish_outcome(
                    plan.provider,
                    finish_reason.as_str(),
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                );
                return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
            }
            if plan.provider == AnswerProvider::OpenRouter && usage.is_some() {
                if let Some(finish_reason) = pending_finish_reason.take() {
                    let outcome = finish_outcome(
                        plan.provider,
                        finish_reason.as_str(),
                        text,
                        started,
                        first_visible_text_ms,
                        first_code_line_ms,
                    );
                    return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
                }
            }
        }
        if reached_eof {
            let outcome = if let Some(finish_reason) = pending_finish_reason.take() {
                finish_outcome(
                    plan.provider,
                    finish_reason.as_str(),
                    text,
                    started,
                    first_visible_text_ms,
                    first_code_line_ms,
                )
            } else if text.trim().is_empty() {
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
            return with_stream_metrics(outcome, &usage, &content_tracker, &mut code_tracker, started);
        }
    }
}

#[cfg(test)]
mod selected_model_tests {
    use super::*;

    #[test]
    fn openrouter_request_uses_selected_id() {
        let request = OpenRouterRequest {
            model: "deepseek/deepseek-chat", stream: true,
            messages: vec![OpenRouterMessage { role: "user", content: OpenRouterContent::Text("Hello") }],
            provider: None,
        };
        let body = serde_json::to_value(request).unwrap();
        assert_eq!(body["model"], "deepseek/deepseek-chat");
        assert!(body.get("models").is_none());
    }

    #[test]
    fn selected_openrouter_stream_preserves_delta_order() {
        let id = "deepseek/deepseek-chat";
        let mut text = String::new();
        for token in ["Cache", " hit"] {
            let frame = serde_json::json!({"model": id, "choices":[{"delta":{"content":token}}]});
            assert!(openrouter_model_matches(id, &frame));
            text.push_str(&process_openrouter_event(&frame).text.unwrap());
        }
        assert_eq!(text, "Cache hit");
    }

    #[test]
    fn rejects_unidentified_and_different_stream_models() {
        let expected = "deepseek/deepseek-chat";
        assert!(openrouter_model_matches(expected, &serde_json::json!({"model": expected, "choices": [{"delta": {"content": "Hi"}}]})));
        assert!(!openrouter_model_matches(expected, &serde_json::json!({"model": "anthropic/claude", "choices": [{"delta": {"content": "Hi"}}]})));
        assert!(!openrouter_model_matches(expected, &serde_json::json!({"choices": [{"delta": {"content": "Hi"}}]})));
        assert!(openrouter_model_matches(expected, &serde_json::json!({"usage": {}})));
    }
}
