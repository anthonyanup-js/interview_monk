use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::time::{timeout_at, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::http::{Response, StatusCode};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use zeroize::Zeroizing;

pub type DeepgramSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONNECT_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEvent {
    Update,
    StartOfTurn,
    EagerEndOfTurn,
    TurnResumed,
    EndOfTurn,
}

impl TurnEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "Update",
            Self::StartOfTurn => "StartOfTurn",
            Self::EagerEndOfTurn => "EagerEndOfTurn",
            Self::TurnResumed => "TurnResumed",
            Self::EndOfTurn => "EndOfTurn",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TurnInfo {
    pub sequence_id: Option<u64>,
    pub turn_index: u64,
    pub event: TurnEvent,
    pub transcript: String,
    pub trigger: Option<String>,
    pub last_word_end_sec: Option<f64>,
}

fn parse_optional_seconds(value: &Value) -> Option<f64> {
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    if let Some(text) = value.as_str() {
        if let Ok(number) = text.trim().parse::<f64>() {
            return number.is_finite().then_some(number);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    BadCredentials,
    MissingAccess,
    PaymentRequired,
    RateLimited,
    Rejected,
    Network,
    Timeout,
    ProviderUnavailable,
    InvalidResponse,
    Internal,
}

#[derive(Clone, Debug)]
pub struct DeepgramFailure {
    pub kind: FailureKind,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
}

impl DeepgramFailure {
    fn permanent(kind: FailureKind) -> Self {
        Self {
            kind,
            retryable: false,
            retry_after_ms: None,
        }
    }

    fn transient(kind: FailureKind, retry_after_ms: Option<u64>) -> Self {
        Self {
            kind,
            retryable: true,
            retry_after_ms,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ParsedServerMessage {
    Connected,
    TurnInfo(TurnInfo),
    Warning(Option<String>),
    Fatal(DeepgramFailure),
    Ignore,
}

fn parse_retry_after_header(response: &Response<Option<Vec<u8>>>) -> Option<u64> {
    let value = response.headers().get("retry-after")?.to_str().ok()?;
    let seconds = value.trim().parse::<u64>().ok()?;
    Some(seconds.saturating_mul(1000))
}

fn status_failure(status: StatusCode, retry_after_ms: Option<u64>) -> DeepgramFailure {
    match status.as_u16() {
        401 | 403 => DeepgramFailure::permanent(FailureKind::BadCredentials),
        402 => DeepgramFailure::permanent(FailureKind::PaymentRequired),
        408 | 504 => DeepgramFailure::transient(FailureKind::Timeout, retry_after_ms),
        429 => DeepgramFailure::transient(FailureKind::RateLimited, retry_after_ms),
        500..=599 => DeepgramFailure::transient(FailureKind::ProviderUnavailable, retry_after_ms),
        _ => DeepgramFailure::permanent(FailureKind::Rejected),
    }
}

fn classify_connect_error(error: WsError) -> DeepgramFailure {
    match error {
        WsError::Http(response) => {
            let retry_after = parse_retry_after_header(&response);
            status_failure(response.status(), retry_after)
        }
        WsError::Io(_) => DeepgramFailure::transient(FailureKind::Network, None),
        WsError::Tls(_) => DeepgramFailure::transient(FailureKind::Network, None),
        WsError::ConnectionClosed | WsError::AlreadyClosed => {
            DeepgramFailure::transient(FailureKind::Network, None)
        }
        WsError::Url(_) => DeepgramFailure::permanent(FailureKind::Internal),
        WsError::Capacity(_) => DeepgramFailure::transient(FailureKind::ProviderUnavailable, None),
        WsError::Protocol(_) => DeepgramFailure::permanent(FailureKind::InvalidResponse),
        WsError::Utf8(_) => DeepgramFailure::permanent(FailureKind::InvalidResponse),
        _ => DeepgramFailure::permanent(FailureKind::InvalidResponse),
    }
}

fn retry_delay_from_value(value: &Value) -> Option<u64> {
    for key in ["retry_after_ms", "retry_after", "retry_delay", "retryDelay"] {
        let Some(found) = value.get(key) else {
            continue;
        };
        if let Some(number) = found.as_u64() {
            return Some(if key == "retry_after_ms" {
                number
            } else {
                number.saturating_mul(1000)
            });
        }
        if let Some(text) = found.as_str() {
            if let Ok(number) = text.trim().parse::<u64>() {
                return Some(number.saturating_mul(1000));
            }
        }
    }
    None
}

fn failure_from_server_error(value: &Value) -> DeepgramFailure {
    let code = value
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_uppercase();
    let retry_after_ms = retry_delay_from_value(value);
    if code.contains("AUTH")
        || code.contains("TOKEN")
        || code.contains("UNAUTHORIZED")
        || code.contains("FORBIDDEN")
        || code.contains("API_KEY")
    {
        DeepgramFailure::permanent(FailureKind::BadCredentials)
    } else if code.contains("PAYMENT") || code.contains("QUOTA") || code.contains("BILLING") {
        DeepgramFailure::permanent(FailureKind::PaymentRequired)
    } else if code.contains("RATE") || code.contains("LIMIT") && code.contains("CONCURRENT") {
        DeepgramFailure::transient(FailureKind::RateLimited, retry_after_ms)
    } else if code.contains("INVALID")
        || code.contains("BAD_REQUEST")
        || code.contains("UNSUPPORTED")
        || code.contains("NOT_ALLOWED")
    {
        DeepgramFailure::permanent(FailureKind::Rejected)
    } else if code.contains("INTERNAL")
        || code.contains("SERVER")
        || code.contains("UNAVAILABLE")
        || code.contains("OVERLOAD")
    {
        DeepgramFailure::transient(FailureKind::ProviderUnavailable, retry_after_ms)
    } else {
        DeepgramFailure::transient(FailureKind::ProviderUnavailable, retry_after_ms)
    }
}

pub fn parse_server_message(text: &str) -> ParsedServerMessage {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return ParsedServerMessage::Fatal(DeepgramFailure::transient(
            FailureKind::InvalidResponse,
            None,
        ));
    };
    let message_type = value.get("type").and_then(Value::as_str).unwrap_or_default();
    let is_turn_info =
        message_type == "TurnInfo" || (message_type.is_empty() && value.get("event").is_some());
    if is_turn_info {
        let event = match value.get("event").and_then(Value::as_str).unwrap_or_default() {
            "Update" => TurnEvent::Update,
            "StartOfTurn" => TurnEvent::StartOfTurn,
            "EagerEndOfTurn" => TurnEvent::EagerEndOfTurn,
            "TurnResumed" => TurnEvent::TurnResumed,
            "EndOfTurn" => TurnEvent::EndOfTurn,
            _ => return ParsedServerMessage::Ignore,
        };
        let turn_index = value
            .get("turn_index")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let sequence_id = value.get("sequence_id").and_then(Value::as_u64);
        let transcript = value
            .get("transcript")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let trigger = value
            .get("trigger")
            .and_then(Value::as_str)
            .map(|entry| entry.trim().to_ascii_lowercase());
        let last_word_end_sec = value
            .get("words")
            .and_then(Value::as_array)
            .and_then(|words| {
                words
                    .iter()
                    .rev()
                    .find_map(|word| word.get("end").and_then(parse_optional_seconds))
            });
        return ParsedServerMessage::TurnInfo(TurnInfo {
            sequence_id,
            turn_index,
            event,
            transcript,
            trigger,
            last_word_end_sec,
        });
    }
    match message_type {
        "Connected" => ParsedServerMessage::Connected,
        "Error" | "FatalError" => {
            ParsedServerMessage::Fatal(failure_from_server_error(&value))
        }
        "Warning" => {
            let code = value
                .get("code")
                .and_then(Value::as_str)
                .map(|entry| entry.to_ascii_uppercase());
            ParsedServerMessage::Warning(code)
        }
        "ConfigureSuccess" | "ConfigureFailure" => ParsedServerMessage::Warning(None),
        _ => ParsedServerMessage::Ignore,
    }
}

pub async fn connect(
    url: &str,
    api_key: &Zeroizing<String>,
) -> Result<DeepgramSocket, DeepgramFailure> {
    let deadline = Instant::now() + CONNECT_DEADLINE;
    let mut request = url
        .into_client_request()
        .map_err(|_| DeepgramFailure::permanent(FailureKind::Internal))?;
    let auth_value = HeaderValue::from_str(&format!("Token {}", api_key.as_str()))
        .map_err(|_| DeepgramFailure::permanent(FailureKind::Internal))?;
    request.headers_mut().insert(AUTHORIZATION, auth_value);

    let mut socket = match timeout_at(deadline, connect_async(request)).await {
        Ok(Ok((socket, _response))) => socket,
        Ok(Err(error)) => return Err(classify_connect_error(error)),
        Err(_) => return Err(DeepgramFailure::transient(FailureKind::Timeout, None)),
    };

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(DeepgramFailure::transient(FailureKind::Timeout, None));
        }
        let message = match timeout_at(deadline, socket.next()).await {
            Ok(Some(Ok(message))) => message,
            Ok(Some(Err(error))) => return Err(classify_connect_error(error)),
            Ok(None) => {
                return Err(DeepgramFailure::transient(FailureKind::Network, None));
            }
            Err(_) => return Err(DeepgramFailure::transient(FailureKind::Timeout, None)),
        };
        match message {
            Message::Text(text) => match parse_server_message(text.as_str()) {
                ParsedServerMessage::Connected => return Ok(socket),
                ParsedServerMessage::Fatal(failure) => return Err(failure),
                ParsedServerMessage::Warning(_) | ParsedServerMessage::Ignore => continue,
                ParsedServerMessage::TurnInfo(_) => return Ok(socket),
            },
            Message::Ping(payload) => {
                use futures_util::SinkExt;
                let _ = socket.send(Message::Pong(payload)).await;
            }
            Message::Pong(_) | Message::Frame(_) => continue,
            Message::Close(_) => {
                return Err(DeepgramFailure::transient(FailureKind::Network, None));
            }
            Message::Binary(_) => continue,
        }
    }
}

pub fn close_stream_message() -> Message {
    Message::Text(
        serde_json::json!({ "type": "CloseStream" })
            .to_string()
            .into(),
    )
}

pub fn force_end_turn_message() -> Message {
    Message::Text(
        serde_json::json!({ "type": "ForceEndTurn" })
            .to_string()
            .into(),
    )
}

pub fn is_retryable(failure: &DeepgramFailure) -> bool {
    failure.retryable
}

pub fn failure_kind(failure: &DeepgramFailure) -> FailureKind {
    failure.kind
}

#[cfg(test)]
mod transcript_tests {
    use super::*;

    #[test]
    fn parses_finalized_transcript() {
        let message = r#"{"type":"TurnInfo","event":"EndOfTurn","turn_index":4,"sequence_id":11,"transcript":"Hello there","trigger":"model"}"#;
        match parse_server_message(message) {
            ParsedServerMessage::TurnInfo(turn) => {
                assert_eq!(turn.event, TurnEvent::EndOfTurn);
                assert_eq!(turn.turn_index, 4);
                assert_eq!(turn.transcript, "Hello there");
            }
            _ => panic!("Expected a finalized turn"),
        }
    }
}
