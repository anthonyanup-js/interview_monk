use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;

use crate::interview::ContextScope;
use crate::session::Session;

pub const MAX_TIMING_SAMPLES: usize = 100;
pub const P95_MINIMUM_OBSERVATIONS: u64 = 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

impl ProviderUsage {
    pub fn has_any(&self) -> bool {
        self.prompt_tokens.is_some()
            || self.completion_tokens.is_some()
            || self.total_tokens.is_some()
            || self.cached_tokens.is_some()
            || self.reasoning_tokens.is_some()
    }

}

fn value_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    if let Some(number) = value.as_i64() {
        return if number >= 0 { Some(number as u64) } else { None };
    }
    if let Some(text) = value.as_str() {
        if let Ok(number) = text.trim().parse::<u64>() {
            return Some(number);
        }
    }
    None
}

fn first_u64(object: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(number) = value_u64(object.get(*key)) {
            return Some(number);
        }
    }
    None
}

pub fn parse_openrouter_usage(value: &Value) -> Option<ProviderUsage> {
    let usage = value.get("usage")?;
    if !usage.is_object() {
        return None;
    }
    let cached = value_u64(
        usage
            .pointer("/prompt_tokens_details/cached_tokens")
            .or_else(|| usage.pointer("/prompt_tokens_details/cache_read_input_tokens")),
    );
    let reasoning = value_u64(
        usage
            .pointer("/completion_tokens_details/reasoning_tokens")
            .or_else(|| usage.pointer("/completion_tokens_details/thinking_tokens")),
    );
    let parsed = ProviderUsage {
        prompt_tokens: first_u64(usage, &["prompt_tokens"]),
        completion_tokens: first_u64(usage, &["completion_tokens"]),
        total_tokens: first_u64(usage, &["total_tokens"]),
        cached_tokens: cached,
        reasoning_tokens: reasoning,
    };
    parsed.has_any().then_some(parsed)
}

pub fn parse_gemini_usage(value: &Value) -> Option<ProviderUsage> {
    let usage = value
        .get("usageMetadata")
        .or_else(|| value.get("usage_metadata"))?
        .as_object()?;
    let usage_value = Value::Object(usage.clone());
    let parsed = ProviderUsage {
        prompt_tokens: first_u64(&usage_value, &["promptTokenCount", "prompt_token_count"]),
        completion_tokens: first_u64(
            &usage_value,
            &["candidatesTokenCount", "candidates_token_count"],
        ),
        total_tokens: first_u64(&usage_value, &["totalTokenCount", "total_token_count"]),
        cached_tokens: first_u64(
            &usage_value,
            &["cachedContentTokenCount", "cached_content_token_count"],
        ),
        reasoning_tokens: first_u64(
            &usage_value,
            &["thoughtsTokenCount", "thoughts_token_count"],
        ),
    };
    parsed.has_any().then_some(parsed)
}

pub fn parse_decision_usage(value: &Value) -> Option<ProviderUsage> {
    let usage = value.get("usage").and_then(Value::as_object)?;
    let usage_value = Value::Object(usage.clone());
    let nested_cached = usage
        .get("input_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .and_then(|entry| value_u64(Some(entry)));
    let nested_reasoning = usage
        .get("output_tokens_details")
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(|entry| value_u64(Some(entry)));
    let parsed = ProviderUsage {
        prompt_tokens: first_u64(
            &usage_value,
            &["input_tokens", "total_input_tokens", "totalInputTokens"],
        ),
        completion_tokens: first_u64(
            &usage_value,
            &["output_tokens", "total_output_tokens", "totalOutputTokens"],
        ),
        total_tokens: first_u64(&usage_value, &["total_tokens", "totalTokens"]),
        cached_tokens: nested_cached.or_else(|| {
            first_u64(
                &usage_value,
                &["total_cached_tokens", "totalCachedTokens"],
            )
        }),
        reasoning_tokens: nested_reasoning.or_else(|| {
            first_u64(
                &usage_value,
                &["total_thought_tokens", "totalThoughtTokens"],
            )
        }),
    };
    parsed.has_any().then_some(parsed)
}

pub fn scope_code(scope: ContextScope) -> &'static str {
    match scope {
        ContextScope::InterviewContext => "interview_context",
        ContextScope::ProblemOnly => "problem_only",
    }
}

pub fn hold_kind_code(hold_kind: crate::detection::HoldKind) -> &'static str {
    use crate::detection::HoldKind;
    match hold_kind {
        HoldKind::Manual => "manual",
        HoldKind::IncompleteTimeout => "incomplete_timeout",
        HoldKind::LowConfidence => "low_confidence",
        HoldKind::DetectionUnavailable => "detection_unavailable",
        HoldKind::Prerequisite => "prerequisite",
        HoldKind::UnclearReference => "unclear_reference",
        HoldKind::NeedsScreen => "needs_screen",
        HoldKind::UncertainIntent => "uncertain_intent",
        HoldKind::WordingCheck => "wording_check",
        HoldKind::GroundingPrompt => "grounding_prompt",
        HoldKind::ConstraintAfterDispatch => "constraint_after_dispatch",
        HoldKind::BusyQueue => "busy_queue",
        HoldKind::ContextChanged => "context_changed",
        HoldKind::QueuedContextChanged => "queued_context_changed",
        HoldKind::Gap => "gap",
        HoldKind::Interrupted => "interrupted",
        HoldKind::LocalReview => "local_review",
        HoldKind::WithdrawnStarted => "withdrawn_started",
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReliabilityCounts {
    pub eligible_turns: u64,
    pub auto_sends: u64,
    pub held_drafts: u64,
    pub timeouts: u64,
    pub early_cancellations: u64,
    pub corrections: u64,
    pub duplicate_attempts_suppressed: u64,
    pub duplicate_answers: u64,
    pub user_marked_missed: u64,
    pub incomplete_streams: u64,
    pub decision_requests: u64,
    pub reused_early_results: u64,
}

#[derive(Clone, Debug, Default)]
pub struct SpeechTurnTiming {
    pub finalized_ms: Option<u64>,
    pub last_word_end_ms: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct DecisionTiming {
    pub started_ms: Option<u64>,
    pub ready_ms: Option<u64>,
    pub requests: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AutoGroupTiming {
    pub group_id: u64,
    pub revision: u64,
    pub turn_keys: Vec<(u64, u64)>,
    pub finalized_ms: Option<u64>,
    pub last_word_end_ms: Option<u64>,
    pub guard_ms: Option<u64>,
    pub guard_end_ms: Option<u64>,
    pub route: Option<String>,
    pub provisional_reused: bool,
    pub decision_requests: u32,
    pub decision_start_ms: Option<u64>,
    pub decision_ready_ms: Option<u64>,
    pub queue_enter_ms: Option<u64>,
    pub queue_exit_ms: Option<u64>,
}

impl AutoGroupTiming {
    pub fn from_dispatch(timing: &DispatchTimingInput) -> Self {
        Self {
            finalized_ms: timing.finalized_transcript_ms,
            last_word_end_ms: timing.last_word_end_ms,
            guard_ms: timing.guard_ms,
            guard_end_ms: timing.guard_end_ms,
            route: timing.route.clone(),
            provisional_reused: timing.provisional_reused,
            decision_requests: timing.decision_requests,
            decision_start_ms: timing.decision_start_ms,
            decision_ready_ms: timing.decision_ready_ms,
            queue_enter_ms: timing.queue_enter_ms,
            queue_exit_ms: timing.queue_exit_ms,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DispatchTimingInput {
    pub finalized_transcript_ms: Option<u64>,
    pub last_word_end_ms: Option<u64>,
    pub decision_start_ms: Option<u64>,
    pub decision_ready_ms: Option<u64>,
    pub guard_end_ms: Option<u64>,
    pub guard_ms: Option<u64>,
    pub queue_enter_ms: Option<u64>,
    pub queue_exit_ms: Option<u64>,
    pub route: Option<String>,
    pub provisional_reused: bool,
    pub decision_requests: u32,
    pub input_type: String,
    pub queued: bool,
}

impl DispatchTimingInput {
    pub fn for_text() -> Self {
        Self {
            input_type: "text".to_string(),
            ..Self::default()
        }
    }

    pub fn for_screenshot() -> Self {
        Self {
            input_type: "screenshot".to_string(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
struct PendingDecisionCall {
    model_id: String,
    scope: String,
}

#[derive(Clone, Debug, Default)]
struct UsageAggregate {
    service: String,
    model_id: String,
    scope: String,
    call_count: u64,
    reported_count: u64,
    missing_usage_count: u64,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    cached_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    prompt_reported_calls: u64,
    completion_reported_calls: u64,
    total_reported_calls: u64,
    cached_reported_calls: u64,
    reasoning_reported_calls: u64,
}

fn add_option_value(slot: &mut Option<u64>, value: Option<u64>) {
    if let Some(value) = value {
        *slot = Some(slot.unwrap_or(0).saturating_add(value));
    }
}

fn apply_reported_usage(row: &mut UsageAggregate, usage: &ProviderUsage) {
    row.reported_count = row.reported_count.saturating_add(1);
    if let Some(value) = usage.prompt_tokens {
        row.prompt_reported_calls = row.prompt_reported_calls.saturating_add(1);
        add_option_value(&mut row.prompt_tokens, Some(value));
    }
    if let Some(value) = usage.completion_tokens {
        row.completion_reported_calls = row.completion_reported_calls.saturating_add(1);
        add_option_value(&mut row.completion_tokens, Some(value));
    }
    if let Some(value) = usage.total_tokens {
        row.total_reported_calls = row.total_reported_calls.saturating_add(1);
        add_option_value(&mut row.total_tokens, Some(value));
    }
    if let Some(value) = usage.cached_tokens {
        row.cached_reported_calls = row.cached_reported_calls.saturating_add(1);
        add_option_value(&mut row.cached_tokens, Some(value));
    }
    if let Some(value) = usage.reasoning_tokens {
        row.reasoning_reported_calls = row.reasoning_reported_calls.saturating_add(1);
        add_option_value(&mut row.reasoning_tokens, Some(value));
    }
}

fn find_or_create_row<'a>(
    rows: &'a mut Vec<UsageAggregate>,
    service: &str,
    model_id: &str,
    scope: &str,
) -> &'a mut UsageAggregate {
    if let Some(index) = rows.iter().position(|row| {
        row.service == service && row.model_id == model_id && row.scope == scope
    }) {
        return &mut rows[index];
    }
    rows.push(UsageAggregate {
        service: service.to_string(),
        model_id: model_id.to_string(),
        scope: scope.to_string(),
        ..UsageAggregate::default()
    });
    let last = rows.len() - 1;
    &mut rows[last]
}

pub fn session_now_ms(session: &Session) -> u64 {
    session.started_at.elapsed().as_millis() as u64
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    pub service: String,
    pub model_id: String,
    pub scope: String,
    pub call_count: u64,
    pub reported_count: u64,
    pub missing_usage_count: u64,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub partial: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsageSnapshot {
    pub rows: Vec<UsageRow>,
    pub deepgram_streaming_minutes: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleTiming {
    pub approved_at_ms: Option<u64>,
    pub context_ready_ms: Option<u64>,
    pub dispatch_ms: Option<u64>,
    pub first_visible_received_ms: Option<u64>,
    pub first_ui_render_ms: Option<u64>,
    pub ui_render_uncertainty_ms: Option<u64>,
    pub terminal_ms: Option<u64>,
    pub final_transcript_ms: Option<u64>,
    pub estimated_last_word_end_ms: Option<u64>,
    pub decision_start_ms: Option<u64>,
    pub decision_ready_ms: Option<u64>,
    pub guard_end_ms: Option<u64>,
    pub queue_enter_ms: Option<u64>,
    pub queue_exit_ms: Option<u64>,
    pub first_useful_received_ms: Option<u64>,
    pub first_useful_kind: Option<String>,
    pub first_code_line_received_ms: Option<u64>,
    pub first_closed_code_block_received_ms: Option<u64>,
    pub unfinished_code_block: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleContext {
    pub estimated_input_tokens: u64,
    pub image_estimated_tokens: Option<u64>,
    pub compact_context: bool,
    pub decision_requests: u32,
    pub reused_early_result: bool,
    pub provider_usage_reported: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingSample {
    pub seq: u64,
    pub operation_id: Option<u64>,
    pub provider: String,
    pub model_id: String,
    pub scope: String,
    pub input_type: String,
    pub submission: String,
    pub queued: bool,
    pub connection: String,
    pub guard_ms: Option<u64>,
    pub prompt_size_band: String,
    pub route: Option<String>,
    pub provisional_reused: Option<bool>,
    pub status: String,
    pub error_code: Option<String>,
    pub hold_kind: Option<String>,
    pub timing: SampleTiming,
    pub context: SampleContext,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingMetricSummary {
    pub key: String,
    pub count: u64,
    pub median_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub provisional: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingGroup {
    pub provider: String,
    pub model_id: String,
    pub scope: String,
    pub input_type: String,
    pub submission: String,
    pub queued: bool,
    pub connection: String,
    pub guard_ms: Option<u64>,
    pub provisional_reused: Option<bool>,
    pub route: Option<String>,
    pub prompt_size_band: String,
    pub total: u64,
    pub completed: u64,
    pub stopped: u64,
    pub failed: u64,
    pub incomplete: u64,
    pub held: u64,
    pub timed_out: u64,
    pub clarification_count: u64,
    pub solution_count: u64,
    pub metrics: Vec<TimingMetricSummary>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingSnapshot {
    pub samples: Vec<TimingSample>,
    pub groups: Vec<TimingGroup>,
    pub reliability: ReliabilityCounts,
}

#[derive(Clone, Debug)]
pub struct SampleInput {
    pub operation_id: Option<u64>,
    pub provider: String,
    pub model_id: String,
    pub scope: String,
    pub input_type: String,
    pub submission: String,
    pub queued: bool,
    pub connection: String,
    pub guard_ms: Option<u64>,
    pub route: Option<String>,
    pub provisional_reused: Option<bool>,
    pub status: String,
    pub error_code: Option<String>,
    pub hold_kind: Option<String>,
    pub timing: SampleTiming,
    pub context: SampleContext,
}

pub fn record_sample(session: &mut Session, input: SampleInput) -> TimingSample {
    let estimated_total = input
        .context
        .estimated_input_tokens
        .saturating_add(input.context.image_estimated_tokens.unwrap_or(0));
    let prompt_size_band = if estimated_total <= 2_000 {
        "small"
    } else if estimated_total <= 8_000 {
        "medium"
    } else {
        "large"
    };
    let sample = TimingSample {
        seq: 0,
        operation_id: input.operation_id,
        provider: input.provider.chars().take(32).collect(),
        model_id: input.model_id.chars().take(120).collect(),
        scope: input.scope.chars().take(48).collect(),
        input_type: if input.input_type == "screenshot" {
            "screenshot".to_string()
        } else {
            "text".to_string()
        },
        submission: input.submission,
        queued: input.queued,
        connection: input.connection,
        guard_ms: input.guard_ms,
        prompt_size_band: prompt_size_band.to_string(),
        route: input.route,
        provisional_reused: input.provisional_reused,
        status: input.status,
        error_code: input.error_code,
        hold_kind: input.hold_kind,
        timing: input.timing,
        context: input.context,
    };
    let next = session
        .metrics
        .next_sample_seq
        .wrapping_add(1)
        .max(1);
    session.metrics.next_sample_seq = next;
    let mut stored = sample;
    stored.seq = next;
    if stored.context.reused_early_result {
        session.metrics.reliability.reused_early_results = session
            .metrics
            .reliability
            .reused_early_results
            .saturating_add(1);
    }
    session.metrics.samples.push(stored.clone());
    if session.metrics.samples.len() > MAX_TIMING_SAMPLES {
        let excess = session.metrics.samples.len() - MAX_TIMING_SAMPLES;
        session.metrics.samples.drain(0..excess);
    }
    stored
}

pub struct MetricsState {
    usage_rows: Vec<UsageAggregate>,
    recorded_answer_operations: HashSet<u64>,
    recorded_decision_results: HashSet<u64>,
    pending_decision_calls: HashMap<u64, PendingDecisionCall>,
    deepgram_elapsed_ms: u64,
    deepgram_started_at: Option<Instant>,
    next_decision_operation_id: u64,
    pub samples: Vec<TimingSample>,
    next_sample_seq: u64,
    pub reliability: ReliabilityCounts,
    pub speech_turns: HashMap<(u64, u64), SpeechTurnTiming>,
    live_word_ends: HashMap<(u64, u64), u64>,
    connection_audio_start_ms: Option<u64>,
    pub decision_timings: HashMap<String, DecisionTiming>,
}

impl Default for MetricsState {
    fn default() -> Self {
        Self {
            usage_rows: Vec::new(),
            recorded_answer_operations: HashSet::new(),
            recorded_decision_results: HashSet::new(),
            pending_decision_calls: HashMap::new(),
            deepgram_elapsed_ms: 0,
            deepgram_started_at: None,
            next_decision_operation_id: 0,
            samples: Vec::new(),
            next_sample_seq: 0,
            reliability: ReliabilityCounts::default(),
            speech_turns: HashMap::new(),
            live_word_ends: HashMap::new(),
            connection_audio_start_ms: None,
            decision_timings: HashMap::new(),
        }
    }
}

pub fn record_answer_operation(
    session: &mut Session,
    operation_id: u64,
    service: &str,
    model_id: &str,
    scope: &str,
    usage: Option<&ProviderUsage>,
) -> bool {
    if !session.metrics.recorded_answer_operations.insert(operation_id) {
        return false;
    }
    let row = find_or_create_row(
        &mut session.metrics.usage_rows,
        service,
        model_id,
        scope,
    );
    row.call_count = row.call_count.saturating_add(1);
    match usage.filter(|entry| entry.has_any()) {
        Some(usage) => apply_reported_usage(row, usage),
        None => row.missing_usage_count = row.missing_usage_count.saturating_add(1),
    }
    true
}

pub fn allocate_decision_operation_id(session: &mut Session) -> u64 {
    let next = session
        .metrics
        .next_decision_operation_id
        .wrapping_add(1)
        .max(1);
    session.metrics.next_decision_operation_id = next;
    next
}

pub fn note_decision_http_started(
    session: &mut Session,
    operation_id: u64,
    key: &str,
    model_id: &str,
) {
    let now = session_now_ms(session);
    let scope = scope_code(session.context_scope);
    let decision_entry = session
        .metrics
        .decision_timings
        .entry(key.to_string())
        .or_default();
    decision_entry.started_ms = Some(now);
    decision_entry.ready_ms = None;
    decision_entry.requests = decision_entry.requests.saturating_add(1);
    if session.metrics.decision_timings.len() > 128 {
        let stale_keys: Vec<String> = session
            .metrics
            .decision_timings
            .keys()
            .filter(|entry| entry.as_str() != key)
            .take(64)
            .cloned()
            .collect();
        for stale in stale_keys {
            session.metrics.decision_timings.remove(&stale);
        }
    }
    session.metrics.pending_decision_calls.insert(
        operation_id,
        PendingDecisionCall {
            model_id: model_id.to_string(),
            scope: scope.to_string(),
        },
    );
    let row = find_or_create_row(
        &mut session.metrics.usage_rows,
        "google_decisions",
        model_id,
        scope,
    );
    row.call_count = row.call_count.saturating_add(1);
    row.missing_usage_count = row.missing_usage_count.saturating_add(1);
    session.metrics.reliability.decision_requests =
        session.metrics.reliability.decision_requests.saturating_add(1);
}

pub fn note_decision_http_result(
    session: &mut Session,
    operation_id: u64,
    key: &str,
    usage: Option<&ProviderUsage>,
) {
    let now = session_now_ms(session);
    if let Some(entry) = session.metrics.decision_timings.get_mut(key) {
        entry.ready_ms = Some(now);
    }
    if !session.metrics.recorded_decision_results.insert(operation_id) {
        return;
    }
    let Some(pending) = session.metrics.pending_decision_calls.remove(&operation_id) else {
        return;
    };
    let Some(usage) = usage.filter(|entry| entry.has_any()) else {
        return;
    };
    let row = find_or_create_row(
        &mut session.metrics.usage_rows,
        "google_decisions",
        pending.model_id.as_str(),
        pending.scope.as_str(),
    );
    row.missing_usage_count = row.missing_usage_count.saturating_sub(1);
    apply_reported_usage(row, usage);
}

pub fn decision_timing(session: &Session, key: &str) -> Option<DecisionTiming> {
    session.metrics.decision_timings.get(key).cloned()
}

pub fn forget_pending_decision_call(session: &mut Session, operation_id: u64) {
    session.metrics.pending_decision_calls.remove(&operation_id);
}

pub fn note_deepgram_stream_started(session: &mut Session) {
    let metrics = &mut session.metrics;
    if metrics.deepgram_started_at.is_none() {
        metrics.deepgram_started_at = Some(Instant::now());
    }
}

pub fn note_deepgram_stream_stopped(session: &mut Session) {
    let metrics = &mut session.metrics;
    if let Some(started) = metrics.deepgram_started_at.take() {
        metrics.deepgram_elapsed_ms = metrics
            .deepgram_elapsed_ms
            .saturating_add(started.elapsed().as_millis() as u64);
    }
}

pub fn deepgram_streaming_minutes(session: &Session) -> f64 {
    let mut milliseconds = session.metrics.deepgram_elapsed_ms;
    if let Some(started) = session.metrics.deepgram_started_at {
        milliseconds = milliseconds.saturating_add(started.elapsed().as_millis() as u64);
    }
    milliseconds as f64 / 60_000.0
}

pub fn note_listening_connection_started(session: &mut Session) {
    let now = session_now_ms(session);
    session.metrics.connection_audio_start_ms = Some(now);
    note_deepgram_stream_started(session);
}

pub fn note_listening_connection_ended(session: &mut Session) {
    session.metrics.connection_audio_start_ms = None;
    note_deepgram_stream_stopped(session);
}

pub fn note_turn_info(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    last_word_end_sec: Option<f64>,
    is_end_of_turn: bool,
) {
    let key = (connection_generation, turn_index);
    if let Some(end_sec) = last_word_end_sec.filter(|value| value.is_finite() && *value >= 0.0) {
        if let Some(start_ms) = session.metrics.connection_audio_start_ms {
            let end_ms = start_ms.saturating_add((end_sec * 1000.0).round() as u64);
            session.metrics.live_word_ends.insert(key, end_ms);
        }
    }
    if is_end_of_turn {
        let now = session_now_ms(session);
        let last_word_end_ms = session.metrics.live_word_ends.remove(&key);
        session.metrics.speech_turns.insert(
            key,
            SpeechTurnTiming {
                finalized_ms: Some(now),
                last_word_end_ms,
            },
        );
    }
}

pub fn speech_timing_for_turn_keys(
    session: &Session,
    turn_keys: &[(u64, u64)],
) -> (Option<u64>, Option<u64>) {
    let mut finalized = None;
    let mut last_word = None;
    for key in turn_keys {
        if let Some(entry) = session.metrics.speech_turns.get(key) {
            if entry.finalized_ms.is_some() {
                finalized = entry.finalized_ms;
            }
            if entry.last_word_end_ms.is_some() {
                last_word = entry.last_word_end_ms;
            }
        }
    }
    (finalized, last_word)
}



pub fn record_held_turn(
    session: &mut Session,
    hold_kind: crate::detection::HoldKind,
    reason_is_timeout: bool,
    timing: &AutoGroupTiming,
) -> Option<()> {
    let hold_code = hold_kind_code(hold_kind);
    let scope = scope_code(session.context_scope);
    let provider = session.provider.id().to_string();
    let model_id = session.model.id.clone();
    let now = session_now_ms(session);
    let sample_timing = SampleTiming {
        approved_at_ms: None,
        context_ready_ms: None,
        dispatch_ms: None,
        first_visible_received_ms: None,
        first_ui_render_ms: None,
        ui_render_uncertainty_ms: None,
        terminal_ms: Some(now),
        final_transcript_ms: timing.finalized_ms,
        estimated_last_word_end_ms: timing.last_word_end_ms,
        decision_start_ms: timing.decision_start_ms,
        decision_ready_ms: timing.decision_ready_ms,
        guard_end_ms: timing.guard_end_ms,
        queue_enter_ms: timing.queue_enter_ms,
        queue_exit_ms: timing.queue_exit_ms,
        first_useful_received_ms: None,
        first_useful_kind: None,
        first_code_line_received_ms: None,
        first_closed_code_block_received_ms: None,
        unfinished_code_block: false,
    };
    record_sample(
        session,
        SampleInput {
            operation_id: None,
            provider,
            model_id,
            scope: scope.to_string(),
            input_type: "text".to_string(),
            submission: "automatic".to_string(),
            queued: timing.queue_enter_ms.is_some(),
            connection: "unknown".to_string(),
            guard_ms: timing.guard_ms,
            route: timing.route.clone(),
            provisional_reused: Some(timing.provisional_reused),
            status: "held".to_string(),
            error_code: reason_is_timeout.then(|| "timeout".to_string()),
            hold_kind: Some(hold_code.to_string()),
            timing: sample_timing,
            context: SampleContext {
                estimated_input_tokens: 0,
                image_estimated_tokens: None,
                compact_context: false,
                decision_requests: timing.decision_requests,
                reused_early_result: timing.provisional_reused,
                provider_usage_reported: false,
            },
        },
    );
    Some(())
}

fn usage_snapshot(session: &Session) -> SessionUsageSnapshot {
    let mut rows: Vec<UsageRow> = session
        .metrics
        .usage_rows
        .iter()
        .map(|row| {
            let partial = row.missing_usage_count > 0
                || row.reported_count < row.call_count
                || row.prompt_reported_calls < row.reported_count
                || row.completion_reported_calls < row.reported_count
                || row.total_reported_calls < row.reported_count
                || (row.cached_reported_calls > 0
                    && row.cached_reported_calls < row.reported_count)
                || (row.reasoning_reported_calls > 0
                    && row.reasoning_reported_calls < row.reported_count);
            UsageRow {
                service: row.service.clone(),
                model_id: row.model_id.clone(),
                scope: row.scope.clone(),
                call_count: row.call_count,
                reported_count: row.reported_count,
                missing_usage_count: row.missing_usage_count,
                prompt_tokens: row.prompt_tokens,
                completion_tokens: row.completion_tokens,
                total_tokens: row.total_tokens,
                cached_tokens: row.cached_tokens,
                reasoning_tokens: row.reasoning_tokens,
                partial,
            }
        })
        .collect();
    rows.sort_by(|left, right| {
        left.service
            .cmp(&right.service)
            .then_with(|| left.model_id.cmp(&right.model_id))
            .then_with(|| left.scope.cmp(&right.scope))
    });
    SessionUsageSnapshot {
        rows,
        deepgram_streaming_minutes: deepgram_streaming_minutes(session),
    }
}

fn max_zero_diff(later: Option<u64>, earlier: Option<u64>) -> Option<f64> {
    let (later, earlier) = (later?, earlier?);
    Some(later.saturating_sub(earlier) as f64)
}

fn metric_value(sample: &TimingSample, key: &str) -> Option<f64> {
    let timing = &sample.timing;
    let wait_reference = match (
        timing.final_transcript_ms,
        timing.estimated_last_word_end_ms,
    ) {
        (Some(finalized), _) => Some(finalized),
        (None, Some(_)) => None,
        (None, None) => timing.approved_at_ms,
    };
    let start_reference = timing
        .estimated_last_word_end_ms
        .or(timing.approved_at_ms);
    let rendering_delay = max_zero_diff(timing.first_ui_render_ms, timing.first_visible_received_ms);
    match key {
        "end_of_speech_to_final" => max_zero_diff(
            timing.final_transcript_ms,
            timing.estimated_last_word_end_ms,
        ),
        "last_word_to_first_visible" => max_zero_diff(
            timing.first_visible_received_ms,
            timing.estimated_last_word_end_ms,
        ),
        "post_final_wait" => max_zero_diff(timing.dispatch_ms, wait_reference),
        "decision_remaining" => {
            let reference = match (
                timing.final_transcript_ms,
                timing.estimated_last_word_end_ms,
            ) {
                (Some(finalized), _) => Some(finalized),
                (None, Some(_)) => None,
                (None, None) => timing.approved_at_ms,
            };
            max_zero_diff(timing.decision_ready_ms, reference)
        }
        "context_readiness_delay" => max_zero_diff(timing.context_ready_ms, wait_reference),
        "guard_delay" => max_zero_diff(timing.guard_end_ms, wait_reference),
        "queue_delay" => max_zero_diff(
            timing.queue_exit_ms.or(timing.dispatch_ms),
            timing.queue_enter_ms,
        ),
        "provider_delay" => {
            max_zero_diff(timing.first_visible_received_ms, timing.dispatch_ms)
        }
        "rendering_delay" => rendering_delay,
        "first_useful_text" => {
            let rendered_offset = timing
                .first_useful_received_ms
                .zip(rendering_delay)
                .map(|(received, delay)| received.saturating_add(delay as u64));
            max_zero_diff(rendered_offset, start_reference)
        }
        "first_code_line" => {
            let rendered_offset = timing
                .first_code_line_received_ms
                .zip(rendering_delay)
                .map(|(received, delay)| received.saturating_add(delay as u64));
            max_zero_diff(rendered_offset, start_reference)
        }
        "first_closed_code_block" => {
            let rendered_offset = timing
                .first_closed_code_block_received_ms
                .zip(rendering_delay)
                .map(|(received, delay)| received.saturating_add(delay as u64));
            max_zero_diff(rendered_offset, start_reference)
        }
        _ => None,
    }
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|left, right| left.total_cmp(right));
    let count = values.len();
    if count % 2 == 1 {
        Some(values[count / 2])
    } else {
        Some((values[count / 2 - 1] + values[count / 2]) / 2.0)
    }
}

fn p95(values: &mut [f64]) -> Option<f64> {
    if (values.len() as u64) < P95_MINIMUM_OBSERVATIONS {
        return None;
    }
    values.sort_by(|left, right| left.total_cmp(right));
    let rank = ((values.len() as f64) * 0.95).ceil() as usize;
    let index = rank.saturating_sub(1).min(values.len() - 1);
    Some(values[index])
}

const METRIC_KEYS: &[&str] = &[
    "end_of_speech_to_final",
    "last_word_to_first_visible",
    "post_final_wait",
    "decision_remaining",
    "context_readiness_delay",
    "guard_delay",
    "queue_delay",
    "provider_delay",
    "rendering_delay",
    "first_useful_text",
    "first_code_line",
    "first_closed_code_block",
];

struct GroupBuilder {
    group: TimingGroup,
    values: HashMap<&'static str, Vec<f64>>,
}

fn group_key(sample: &TimingSample) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        sample.provider,
        sample.model_id,
        sample.scope,
        sample.input_type,
        sample.submission,
        sample.queued,
        sample.connection,
        sample
            .guard_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "none".to_string()),
        sample
            .provisional_reused
            .map(|value| value.to_string())
            .unwrap_or_else(|| "none".to_string()),
        sample.route.clone().unwrap_or_else(|| "none".to_string()),
        sample.prompt_size_band
    )
}

fn timing_snapshot(session: &Session) -> TimingSnapshot {
    let samples: Vec<TimingSample> = session.metrics.samples.iter().cloned().collect();
    let mut builders: HashMap<String, GroupBuilder> = HashMap::new();
    for sample in &samples {
        let key = group_key(sample);
        let builder = builders.entry(key).or_insert_with(|| GroupBuilder {
            group: TimingGroup {
                provider: sample.provider.clone(),
                model_id: sample.model_id.clone(),
                scope: sample.scope.clone(),
                input_type: sample.input_type.clone(),
                submission: sample.submission.clone(),
                queued: sample.queued,
                connection: sample.connection.clone(),
                guard_ms: sample.guard_ms,
                provisional_reused: sample.provisional_reused,
                route: sample.route.clone(),
                prompt_size_band: sample.prompt_size_band.clone(),
                ..TimingGroup::default()
            },
            values: METRIC_KEYS
                .iter()
                .map(|key| (*key, Vec::new()))
                .collect(),
        });
        builder.group.total = builder.group.total.saturating_add(1);
        match sample.status.as_str() {
            "completed" => {
                builder.group.completed = builder.group.completed.saturating_add(1);
                if matches!(
                    sample.timing.first_useful_kind.as_deref(),
                    Some("solution") | Some("code")
                ) {
                    builder.group.solution_count = builder.group.solution_count.saturating_add(1);
                }
            }
            "stopped" => {
                builder.group.stopped = builder.group.stopped.saturating_add(1);
            }
            "failed" => {
                builder.group.failed = builder.group.failed.saturating_add(1);
            }
            "incomplete" => {
                builder.group.incomplete = builder.group.incomplete.saturating_add(1);
            }
            "held" => {
                builder.group.held = builder.group.held.saturating_add(1);
            }
            _ => {}
        }
        let timed_out = sample.error_code.as_deref() == Some("timeout")
            || sample.hold_kind.as_deref() == Some("incomplete_timeout");
        if timed_out {
            builder.group.timed_out = builder.group.timed_out.saturating_add(1);
        }
        if sample.timing.first_useful_kind.as_deref() == Some("clarification") {
            builder.group.clarification_count = builder.group.clarification_count.saturating_add(1);
        }
        for metric_key in METRIC_KEYS {
            if let Some(value) = metric_value(sample, metric_key) {
                if let Some(entry) = builder.values.get_mut(metric_key) {
                    entry.push(value);
                }
            }
        }
    }
    let mut groups = Vec::new();
    for (_, mut builder) in builders {
        let mut metrics = Vec::new();
        for metric_key in METRIC_KEYS {
            let values = builder.values.get_mut(metric_key);
            let Some(values) = values else {
                continue;
            };
            let count = values.len() as u64;
            if count == 0 {
                continue;
            }
            let mut sorted = values.clone();
            let median_ms = median(&mut sorted);
            let p95_ms = p95(&mut sorted);
            metrics.push(TimingMetricSummary {
                key: (*metric_key).to_string(),
                count,
                median_ms,
                p95_ms,
                provisional: count < P95_MINIMUM_OBSERVATIONS,
            });
        }
        builder.group.metrics = metrics;
        groups.push(builder.group);
    }
    groups.sort_by(|left, right| {
        right
            .total
            .cmp(&left.total)
            .then_with(|| left.provider.cmp(&right.provider))
            .then_with(|| left.model_id.cmp(&right.model_id))
            .then_with(|| left.scope.cmp(&right.scope))
            .then_with(|| left.input_type.cmp(&right.input_type))
            .then_with(|| left.submission.cmp(&right.submission))
    });
    let mut reliability = session.metrics.reliability.clone();
    reliability.user_marked_missed = session
        .questions
        .iter()
        .filter(|question| question.missed_by_user)
        .count() as u64;
    TimingSnapshot {
        samples,
        groups,
        reliability,
    }
}

pub fn session_usage_snapshot(session: &Session) -> SessionUsageSnapshot {
    usage_snapshot(session)
}

pub fn session_timing_snapshot(session: &Session) -> TimingSnapshot {
    timing_snapshot(session)
}

pub fn record_ui_render_ack(
    session: &mut Session,
    attempt_id: &str,
    operation_id: u64,
    mapped_session_ms: u64,
    uncertainty_ms: u64,
) -> bool {
    let mut attempt_found = false;
    if let Some(attempt) = session
        .questions
        .iter_mut()
        .flat_map(|question| question.attempts.iter_mut())
        .find(|attempt| attempt.id == attempt_id && attempt.operation_id == operation_id)
    {
        attempt_found = true;
        if attempt.timing.first_ui_render_at_session_ms.is_none() {
            attempt.timing.first_ui_render_at_session_ms = Some(mapped_session_ms);
            attempt.timing.ui_render_uncertainty_ms = Some(uncertainty_ms);
        }
    }
    let mut sample_found = false;
    for sample in session.metrics.samples.iter_mut() {
        if sample.operation_id == Some(operation_id) {
            if sample.timing.first_ui_render_ms.is_none() {
                sample.timing.first_ui_render_ms = Some(mapped_session_ms);
                sample.timing.ui_render_uncertainty_ms = Some(uncertainty_ms);
            }
            sample_found = true;
            break;
        }
    }
    attempt_found || sample_found
}
