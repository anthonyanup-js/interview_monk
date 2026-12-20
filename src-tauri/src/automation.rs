use std::collections::HashMap;
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, watch};
use tokio::time::{sleep, Duration};
use zeroize::Zeroizing;

use crate::decisions::{self, DecisionErrorKind};
use crate::detection::{
    self, AutoThreading, DetectionAction, DetectionBuildError, DetectionThresholds, DetectorMode,
    DetectorSettings, GoogleDecision, GoogleDecisionRequest, HoldKind, QuestionReference,
    ReferenceSelection,
};
use crate::listening::{
    self, add_draft_full, emit_session_listening, send_force_end_signal, ListeningState,
    ListeningStateKind, SpeechDraftOrigin,
};
use crate::session::{
    self, bump_revision, lock_store, AnswerSink, DispatchInput, PreparedQuestion, Session,
};
use crate::state::AppState;
use crate::vault::{self, CredentialService};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationStatus {
    ListeningOnly,
    AutoSendLocal,
    AutoSendHybrid,
    AutoSendGoogle,
    PausedForReview,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedAutomaticSnapshot {
    pub id: String,
    pub text: String,
    pub preview: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationSnapshot {
    pub auto_send: bool,
    pub can_enable_auto_send: bool,
    pub status: AutomationStatus,
    pub mode: DetectorMode,
    pub detector_model: String,
    pub google_opt_in: bool,
    pub short_pause: bool,
    pub google_key_configured: bool,
    pub thresholds: DetectionThresholds,
    pub paused_for_review: bool,
    pub review_count: usize,
    pub queued: Option<QueuedAutomaticSnapshot>,
    pub pending_speech: Vec<String>,
    pub detected_route: Option<String>,
    pub last_hold_reason: Option<String>,
    pub decision_in_progress: bool,
    pub force_end_pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoRoute {
    LocalFast,
    LocalRules,
    HybridLocal,
    HybridGoogle,
    Google,
}

impl AutoRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalFast => "local_fast",
            Self::LocalRules => "local_rules",
            Self::HybridLocal => "hybrid_local",
            Self::HybridGoogle => "hybrid_google",
            Self::Google => "google",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AutoDispatchSpec {
    pub text: String,
    pub turn_keys: Vec<(u64, u64)>,
    pub threading: AutoThreading,
    pub fast_match: bool,
    pub route: AutoRoute,
    pub group_revision: u64,
    pub automation_generation: u64,
    pub context_epoch: u64,
}

#[derive(Clone, Debug)]
pub struct QueuedAutomatic {
    pub id: String,
    pub spec: AutoDispatchSpec,
    pub preview: String,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct GroupTurn {
    pub connection_generation: u64,
    pub turn_index: u64,
    pub text: String,
    pub finalized: bool,
    pub trigger: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupPhase {
    Collecting,
    Guarding,
    WaitContinuation,
}

#[derive(Clone, Debug)]
pub struct SpeechGroup {
    pub id: u64,
    pub automation_generation: u64,
    pub connection_generation: u64,
    pub revision: u64,
    pub turns: Vec<GroupTurn>,
    pub phase: GroupPhase,
    pub finalized_at: Option<Instant>,
    pub guard_ms: u64,
    pub guard_elapsed: bool,
    pub eager_key: Option<String>,
    pub resumed_since_eager: bool,
}

impl SpeechGroup {
    fn turn_keys(&self) -> Vec<(u64, u64)> {
        self.turns
            .iter()
            .map(|turn| (turn.connection_generation, turn.turn_index))
            .collect()
    }

    fn pending_and_latest(&self) -> (Vec<String>, String) {
        if self.turns.is_empty() {
            return (Vec::new(), String::new());
        }
        let last_index = self.turns.len() - 1;
        let pending: Vec<String> = self
            .turns
            .iter()
            .take(last_index)
            .map(|turn| turn.text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect();
        let latest = self.turns[last_index].text.trim().to_string();
        (pending, latest)
    }

    fn full_text(&self) -> String {
        let (pending, latest) = self.pending_and_latest();
        let mut parts = pending;
        if !latest.is_empty() {
            parts.push(latest);
        }
        parts.join(" ")
    }

    fn last_turn_mut(&mut self) -> Option<&mut GroupTurn> {
        self.turns.last_mut()
    }
}

#[derive(Clone, Debug)]
pub enum ProvisionalKind {
    Action {
        action: DetectionAction,
        route: AutoRoute,
    },
    Google(GoogleDecision),
    Pending {
        cancel_tx: watch::Sender<bool>,
    },
    Unavailable {
        hold_kind: HoldKind,
        reason: String,
    },
}

#[derive(Clone, Debug)]
pub struct ProvisionalDecision {
    pub key: String,
    pub group_id: u64,
    pub group_revision: u64,
    pub automation_generation: u64,
    pub kind: ProvisionalKind,
    pub from_eager: bool,
}

pub struct ManualReservation {
    pub id: u64,
    pub automation_generation: u64,
    pub connection_generation: u64,
    pub turn_index: u64,
    pub base_revision: u64,
    pub transcript_snapshot: String,
    pub outcome_tx: Option<oneshot::Sender<ManualForceOutcome>>,
    pub force_sent: bool,
}

#[derive(Debug)]
pub enum ManualForceOutcome {
    Final(String),
    Failed {
        reason: String,
        connection_generation: u64,
        turn_index: u64,
    },
}

#[derive(Default)]
pub struct AutomationState {
    pub auto_send: bool,
    pub generation: u64,
    pub next_group_id: u64,
    pub group: Option<SpeechGroup>,
    pub provisional: Option<ProvisionalDecision>,
    pub queued: Option<QueuedAutomatic>,
    pub next_queued_seq: u64,
    pub manual_reservation: Option<ManualReservation>,
    pub next_reservation_seq: u64,
    pub last_hold_reason: Option<String>,
    pub last_decision_fingerprint: Option<String>,
}

impl AutomationState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_generation(&mut self) -> u64 {
        let next = self.generation.wrapping_add(1).max(1);
        self.generation = next;
        next
    }

    pub fn cancel_provisional(&mut self) {
        if let Some(provisional) = self.provisional.take() {
            if let ProvisionalKind::Pending { cancel_tx } = provisional.kind {
                let _ = cancel_tx.send(true);
            }
        }
        if let Some(group) = self.group.as_mut() {
            group.eager_key = None;
        }
    }
}

pub enum TimerKind {
    Guard,
    WaitContinuation,
    FinalDeadline,
    EagerExpire,
    ManualExpire,
}

pub enum AutomationEffect {
    SpawnDecision {
        session_id: u64,
        group_id: u64,
        group_revision: u64,
        automation_generation: u64,
        key: String,
        profile_key: String,
        credential_revision: u64,
        request: GoogleDecisionRequest,
        thresholds: DetectionThresholds,
        cancel_rx: watch::Receiver<bool>,
    },
    ScheduleTimer {
        session_id: u64,
        group_id: Option<u64>,
        reservation_id: Option<u64>,
        revision: u64,
        key: Option<String>,
        kind: TimerKind,
        delay_ms: u64,
    },
    DispatchAutomatic {
        session_id: u64,
        group_id: u64,
        group_revision: u64,
        automation_generation: u64,
        key: String,
    },
}

pub fn status_label(listening: &ListeningState) -> AutomationStatus {
    let automation = &listening.automation;
    if !automation.auto_send {
        return AutomationStatus::ListeningOnly;
    }
    let has_auto_review = listening
        .drafts
        .iter()
        .any(|draft| draft.auto_generated && draft.held)
        || automation
            .provisional
            .as_ref()
            .map(|provisional| matches!(&provisional.kind, ProvisionalKind::Unavailable { .. }))
            .unwrap_or(false);
    if has_auto_review {
        return AutomationStatus::PausedForReview;
    }
    match listening.detector.mode {
        DetectorMode::LocalOnly => AutomationStatus::AutoSendLocal,
        DetectorMode::Hybrid => AutomationStatus::AutoSendHybrid,
        DetectorMode::GoogleDecisions => AutomationStatus::AutoSendGoogle,
    }
}

pub fn snapshot(listening: &ListeningState) -> AutomationSnapshot {
    let automation = &listening.automation;
    let settings = &listening.detector;
    let listening_active = listening.desired
        && matches!(
            listening.kind,
            ListeningStateKind::Starting
                | ListeningStateKind::Listening
                | ListeningStateKind::Reconnecting
        );
    let can_enable = !listening.manual_mode
        && listening.deepgram_configured
        && listening.selected_source_id.is_some()
        && listening_active;
    let status = status_label(listening);
    let paused_for_review = status == AutomationStatus::PausedForReview;
    let review_count = listening
        .drafts
        .iter()
        .filter(|draft| draft.auto_generated && draft.held)
        .count();
    let pending_speech = automation
        .group
        .as_ref()
        .map(|group| {
            let (mut pending, latest) = group.pending_and_latest();
            if !latest.is_empty() && group.turns.last().map(|turn| turn.finalized).unwrap_or(false) {
                pending.push(latest);
            }
            pending
        })
        .unwrap_or_default();
    let detected_route = automation.provisional.as_ref().map(|provisional| match &provisional.kind {
        ProvisionalKind::Action { route, .. } => route.as_str().to_string(),
        ProvisionalKind::Google(_) => "google".to_string(),
        ProvisionalKind::Pending { .. } => "pending".to_string(),
        ProvisionalKind::Unavailable { .. } => "unavailable".to_string(),
    });
    AutomationSnapshot {
        auto_send: automation.auto_send,
        can_enable_auto_send: can_enable,
        status,
        mode: settings.mode,
        detector_model: settings.model.clone(),
        google_opt_in: settings.google_opt_in,
        short_pause: settings.short_pause,
        google_key_configured: listening.gemini_key_configured,
        thresholds: DetectionThresholds::for_model(settings.model.as_str()),
        paused_for_review,
        review_count,
        queued: automation.queued.as_ref().map(|queued| QueuedAutomaticSnapshot {
            id: queued.id.clone(),
            text: queued.spec.text.clone(),
            preview: queued.preview.clone(),
            reason: queued.reason.clone(),
        }),
        pending_speech,
        detected_route,
        last_hold_reason: automation.last_hold_reason.clone(),
        decision_in_progress: automation
            .provisional
            .as_ref()
            .map(|provisional| matches!(&provisional.kind, ProvisionalKind::Pending { .. }))
            .unwrap_or(false),
        force_end_pending: automation.manual_reservation.is_some(),
    }
}

fn emit_session(app: &AppHandle, session_id: u64) {
    listening::emit_session_listening(app, session_id);
}

fn run_effects_impl(app: &AppHandle, effects: Vec<AutomationEffect>) {
    for effect in effects {
        match effect {
            AutomationEffect::SpawnDecision {
                session_id,
                group_id,
                group_revision,
                automation_generation,
                key,
                profile_key,
                credential_revision,
                request,
                thresholds,
                cancel_rx,
            } => {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let app_id = app_handle.state::<AppState>().app_id.clone();
                    let key_result = tauri::async_runtime::spawn_blocking(move || {
                        vault::read_secret(&app_id, &profile_key, CredentialService::Gemini)
                    })
                    .await;
                    let api_key: Zeroizing<String> = match key_result {
                        Ok(Ok(Some(key))) => key,
                        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {
                            on_decision_result(
                                &app_handle,
                                session_id,
                                group_id,
                                group_revision,
                                automation_generation,
                                key,
                                DecisionTaskResult::Failed {
                                    hold_kind: HoldKind::DetectionUnavailable,
                                    reason: "The saved Gemini key could not be read for Google Decisions. Held for review; send manually, edit, or switch to Local only."
                                        .to_string(),
                                },
                            );
                            return;
                        }
                    };
                    let mut cancel_rx = cancel_rx;
                    let result = decisions::request_decision(
                        &request.body,
                        &api_key,
                        &mut cancel_rx,
                    )
                    .await;
                    let outcome = match result {
                        Ok(value) => match detection::validate_google_decision(&value, &request) {
                            Ok(decision) => DecisionTaskResult::Decision(decision),
                            Err(_) => DecisionTaskResult::Failed {
                                hold_kind: HoldKind::DetectionUnavailable,
                                reason: "Google Decisions returned an invalid classification. Held for review; send manually, edit, or switch to Local only."
                                    .to_string(),
                            },
                        },
                        Err(error) => match error.kind {
                            DecisionErrorKind::Cancelled => return,
                            kind => {
                                let reason = match kind {
                                    DecisionErrorKind::BadCredentials => "Google Decisions rejected the saved Gemini key. Held for review; send manually, edit, or switch to Local only after fixing the key in setup.",
                                    DecisionErrorKind::MissingAccess => "This Gemini key does not have access to Google Decisions. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::PaymentRequired => "The Gemini account has a billing or quota problem for Google Decisions. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::RateLimited => "Google Decisions rate-limited the request. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::Rejected => "Google Decisions rejected the classification request. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::Timeout => "Google Decisions timed out. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::Network => "Google Decisions could not be reached. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::ProviderUnavailable => "Google Decisions is temporarily unavailable. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::InvalidResponse => "Google Decisions returned an invalid response. Held for review; send manually, edit, or switch to Local only.",
                                    DecisionErrorKind::Internal => "Google Decisions could not be started. Held for review; send manually, edit, or switch to Local only.",
                                };
                                DecisionTaskResult::Failed {
                                    hold_kind: HoldKind::DetectionUnavailable,
                                    reason: reason.to_string(),
                                }
                            }
                        },
                    };
                    let _ = thresholds;
                    let _ = credential_revision;
                    on_decision_result(
                        &app_handle,
                        session_id,
                        group_id,
                        group_revision,
                        automation_generation,
                        key,
                        outcome,
                    );
                });
            }
            AutomationEffect::ScheduleTimer {
                session_id,
                group_id,
                reservation_id,
                revision,
                key,
                kind,
                delay_ms,
            } => {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    sleep(Duration::from_millis(delay_ms)).await;
                    on_timer(
                        &app_handle,
                        session_id,
                        group_id,
                        reservation_id,
                        revision,
                        key,
                        kind,
                    );
                });
            }
            AutomationEffect::DispatchAutomatic {
                session_id,
                group_id,
                group_revision,
                automation_generation,
                key,
            } => {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    execute_automatic_dispatch(
                        &app_handle,
                        session_id,
                        group_id,
                        group_revision,
                        automation_generation,
                        key,
                    );
                });
            }
        }
    }
}

pub fn run_effects(app: &AppHandle, effects: Vec<AutomationEffect>) {
    run_effects_impl(app, effects);
}

enum DecisionTaskResult {
    Decision(GoogleDecision),
    Failed {
        hold_kind: HoldKind,
        reason: String,
    },
}

fn make_preview(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn clear_group_and_provisional(automation: &mut AutomationState) {
    automation.cancel_provisional();
    automation.group = None;
}

fn add_auto_review_draft(
    session: &mut Session,
    text: &str,
    origin: SpeechDraftOrigin,
    gap: bool,
    hold_kind: HoldKind,
    reason: String,
    reference_candidates: Vec<QuestionReference>,
    merge_target_question_id: Option<String>,
    merge_preview: Option<String>,
    route: Option<AutoRoute>,
) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    session.listening.automation.last_hold_reason = Some(reason.clone());
    let draft_id = add_draft_full(
        session,
        trimmed,
        origin,
        true,
        gap,
        true,
        Some(reason),
        Some(hold_kind),
        reference_candidates,
        merge_target_question_id,
        merge_preview,
        route.map(|value| value.as_str().to_string()),
    );
    if draft_id.is_some() {
        bump_revision(session);
    }
    draft_id
}

fn action_to_review_draft(
    session: &mut Session,
    text: &str,
    origin: SpeechDraftOrigin,
    gap: bool,
    reason: String,
    hold_kind: HoldKind,
    reference_candidates: Vec<QuestionReference>,
    merge_target_question_id: Option<String>,
    merge_preview: Option<String>,
    route: Option<AutoRoute>,
) -> Option<String> {
    add_auto_review_draft(
        session,
        text,
        origin,
        gap,
        hold_kind,
        reason,
        reference_candidates,
        merge_target_question_id,
        merge_preview,
        route,
    )
}

fn append_speech_transcript_record(session: &mut Session, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if session::compute_memory_usage(session)
        .used_bytes
        .saturating_add(trimmed.len())
        > session::SESSION_MEMORY_LIMIT_BYTES
    {
        return;
    }
    session::add_speech_transcript_record(session, trimmed.to_string());
    bump_revision(session);
}

fn apply_withdrawal(session: &mut Session) {
    if let Some(queued) = session.listening.automation.queued.take() {
        let _ = queued;
        bump_revision(session);
    }
    if session.active_answer.is_some() {
        if let Some(question) = session.questions.iter_mut().rev().find(|question| {
            question.active_attempt_automatic()
        }) {
            question.withdrawn = true;
        }
        bump_revision(session);
    }
}

fn apply_non_dispatch_action(
    session: &mut Session,
    action: DetectionAction,
    group_id: u64,
    text: &str,
    gap: bool,
    route: Option<AutoRoute>,
    effects: &mut Vec<AutomationEffect>,
) {
    let session_id = session.id;
    let automation_generation = session.listening.automation.generation;
    let group_revision = session
        .listening
        .automation
        .group
        .as_ref()
        .filter(|group| group.id == group_id)
        .map(|group| group.revision)
        .unwrap_or(0);
    match action {
        DetectionAction::Eligible { .. } => {}
        DetectionAction::Wait { reason, .. } => {
            if let Some(group) = session.listening.automation.group.as_mut() {
                if group.id == group_id {
                    group.phase = GroupPhase::WaitContinuation;
                    group.guard_elapsed = false;
                    group.finalized_at = None;
                }
            }
            session.listening.automation.provisional = None;
            session.listening.automation.last_hold_reason = None;
            effects.push(AutomationEffect::ScheduleTimer {
                session_id,
                group_id: Some(group_id),
                reservation_id: None,
                revision: group_revision,
                key: None,
                kind: TimerKind::WaitContinuation,
                delay_ms: detection::INCOMPLETE_WAIT_MS,
            });
            let _ = reason;
        }
        DetectionAction::Review {
            reason,
            hold_kind,
            reference_candidates,
            merge_target_question_id,
            merge_preview,
            ..
        } => {
            clear_group_and_provisional(&mut session.listening.automation);
            action_to_review_draft(
                session,
                text,
                SpeechDraftOrigin::FinalTurn,
                gap,
                reason,
                hold_kind,
                reference_candidates,
                merge_target_question_id,
                merge_preview,
                route,
            );
        }
        DetectionAction::TranscriptOnly { kind } => {
            clear_group_and_provisional(&mut session.listening.automation);
            match kind {
                detection::TranscriptKind::Explanation
                | detection::TranscriptKind::Acknowledgement => {
                    append_speech_transcript_record(session, text);
                }
            }
        }
        DetectionAction::Withdraw => {
            clear_group_and_provisional(&mut session.listening.automation);
            apply_withdrawal(session);
        }
    }
    let _ = automation_generation;
}

fn evaluate_and_apply_ready(
    session: &mut Session,
    action: DetectionAction,
    group_id: u64,
    route: AutoRoute,
    trigger_model: bool,
    eager_identical: bool,
    effects: &mut Vec<AutomationEffect>,
) {
    let (text, _pending) = session
        .listening
        .automation
        .group
        .as_ref()
        .filter(|group| group.id == group_id)
        .map(|group| {
            let (pending, latest) = group.pending_and_latest();
            (group.full_text(), latest)
        })
        .unwrap_or((String::new(), String::new()));
    let gap = session.listening.gap;
    let text_for_draft = {
        let current = session
            .listening
            .automation
            .group
            .as_ref()
            .filter(|group| group.id == group_id)
            .map(|group| group.full_text())
            .unwrap_or_default();
        if current.trim().is_empty() {
            text.clone()
        } else {
            current
        }
    };
    match action {
        DetectionAction::Eligible { fast_match, threading } => {
            let settings = session.listening.detector.clone();
            let short_pause_mode = matches!(
                settings.mode,
                DetectorMode::LocalOnly | DetectorMode::Hybrid
            );
            let short = settings.short_pause
                && short_pause_mode
                && fast_match
                && trigger_model
                && eager_identical
                && matches!(route, AutoRoute::LocalFast | AutoRoute::HybridLocal);
            let guard_ms = if short {
                detection::SHORT_GUARD_MS
            } else {
                detection::STANDARD_GUARD_MS
            };
            let session_id = session.id;
            let (group_revision, key) = {
                let automation = &mut session.listening.automation;
                let Some(group) = automation.group.as_mut() else {
                    return;
                };
                if group.id != group_id {
                    return;
                }
                group.phase = GroupPhase::Guarding;
                group.guard_ms = guard_ms;
                group.guard_elapsed = false;
                group.finalized_at = Some(Instant::now());
                let key = automation
                    .provisional
                    .as_ref()
                    .map(|provisional| provisional.key.clone())
                    .unwrap_or_default();
                (group.revision, key)
            };
            if let Some(provisional) = session.listening.automation.provisional.as_mut() {
                if let ProvisionalKind::Action { .. } = &provisional.kind {
                    // Already stored as Action; update action to preserve threading/fast match.
                    provisional.kind = ProvisionalKind::Action { action: DetectionAction::Eligible { fast_match, threading }, route };
                }
            }
            effects.push(AutomationEffect::ScheduleTimer {
                session_id,
                group_id: Some(group_id),
                reservation_id: None,
                revision: group_revision,
                key: Some(key),
                kind: TimerKind::Guard,
                delay_ms: guard_ms,
            });
        }
        other => {
            apply_non_dispatch_action(session, other, group_id, text_for_draft.as_str(), gap, Some(route), effects);
        }
    }
}

fn decision_route_for_current(session: &Session) -> (DetectorMode, DetectorSettings, DetectionThresholds) {
    let settings = session.listening.detector.clone();
    let thresholds = DetectionThresholds::for_model(settings.model.as_str());
    (settings.mode, settings, thresholds)
}

fn build_local_provisional(
    session: &Session,
    group: &SpeechGroup,
    settings: &DetectorSettings,
    mode: DetectorMode,
) -> (ProvisionalDecision, DetectionAction) {
    let (pending, latest) = group.pending_and_latest();
    let action = if mode == DetectorMode::Hybrid {
        if pending.is_empty() && detection::fast_rule_match(latest.as_str()) {
            DetectionAction::Eligible {
                fast_match: true,
                threading: AutoThreading::NewTopic,
            }
        } else {
            // Hybrid never uses general local rules as an approval; this branch
            // is only called for fast matches.
            DetectionAction::Review {
                reason: "Hybrid detection requires Google Decisions for this request.".to_string(),
                hold_kind: HoldKind::DetectionUnavailable,
                fast_match: false,
                reference_candidates: Vec::new(),
                merge_target_question_id: None,
                merge_preview: None,
            }
        }
    } else {
        detection::detect_local(session, pending.as_slice(), latest.as_str())
    };
    let digest = detection::local_input_digest(session, pending.as_slice(), latest.as_str(), settings);
    let key = detection::decision_key(
        session.id,
        group.connection_generation,
        group.automation_generation,
        group.turn_keys().as_slice(),
        group.revision,
        settings,
        session.gemini_credential_revision,
        digest.as_str(),
    );
    let route = match mode {
        DetectorMode::LocalOnly => {
            if matches!(&action, DetectionAction::Eligible { fast_match: true, .. }) {
                AutoRoute::LocalFast
            } else {
                AutoRoute::LocalRules
            }
        }
        DetectorMode::Hybrid => AutoRoute::HybridLocal,
        DetectorMode::GoogleDecisions => AutoRoute::Google,
    };
    (
        ProvisionalDecision {
            key,
            group_id: group.id,
            group_revision: group.revision,
            automation_generation: group.automation_generation,
            kind: ProvisionalKind::Action {
                action: action.clone(),
                route,
            },
            from_eager: false,
        },
        action,
    )
}

fn start_google_request(
    session: &Session,
    group: &SpeechGroup,
    request: GoogleDecisionRequest,
    mode: DetectorMode,
    effects: &mut Vec<AutomationEffect>,
) -> ProvisionalDecision {
    let settings = &session.listening.detector;
    let thresholds = DetectionThresholds::for_model(settings.model.as_str());
    let route = match mode {
        DetectorMode::GoogleDecisions => AutoRoute::Google,
        _ => AutoRoute::HybridGoogle,
    };
    let _ = route;
    let key = detection::decision_key(
        session.id,
        group.connection_generation,
        group.automation_generation,
        group.turn_keys().as_slice(),
        group.revision,
        settings,
        session.gemini_credential_revision,
        request.digest.as_str(),
    );
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let provisional = ProvisionalDecision {
        key: key.clone(),
        group_id: group.id,
        group_revision: group.revision,
        automation_generation: group.automation_generation,
        kind: ProvisionalKind::Pending { cancel_tx },
        from_eager: false,
    };
    effects.push(AutomationEffect::SpawnDecision {
        session_id: session.id,
        group_id: group.id,
        group_revision: group.revision,
        automation_generation: group.automation_generation,
        key,
        profile_key: session.profile_key.clone(),
        credential_revision: session.gemini_credential_revision,
        request,
        thresholds,
        cancel_rx,
    });
    provisional
}

fn route_for_mode(mode: DetectorMode, google_route: bool) -> AutoRoute {
    match mode {
        DetectorMode::LocalOnly => AutoRoute::LocalRules,
        DetectorMode::Hybrid => {
            if google_route {
                AutoRoute::HybridGoogle
            } else {
                AutoRoute::HybridLocal
            }
        }
        DetectorMode::GoogleDecisions => AutoRoute::Google,
    }
}

pub fn on_start_of_turn(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    transcript: &str,
) -> (bool, Vec<AutomationEffect>) {
    let mut effects = Vec::new();
    let auto_send = session.listening.automation.auto_send;
    let listening_active = session.listening.desired
        && session.listening.kind == ListeningStateKind::Listening;
    let eligible = auto_send && listening_active && !session.listening.gap && !session.listening.manual_mode;
    if !eligible {
        // A new manual turn means any unresolved automatic group is no longer
        // eligible; leave it untouched only while no live turn replaced it.
        return (false, effects);
    }
    let generation = session.listening.automation.generation;
    let session_id = session.id;
    let joining_existing = session
        .listening
        .automation
        .group
        .as_ref()
        .map(|group| group.automation_generation == generation)
        .unwrap_or(false);
    if joining_existing {
        session.listening.automation.cancel_provisional();
        let new_group_rev = {
            let automation = &mut session.listening.automation;
            if let Some(group) = automation.group.as_mut() {
                group.revision = group.revision.wrapping_add(1).max(1);
                group.phase = GroupPhase::Collecting;
                group.finalized_at = None;
                group.guard_elapsed = false;
                group.eager_key = None;
                group.resumed_since_eager = false;
                for turn in group.turns.iter_mut() {
                    turn.finalized = true;
                }
                group.turns.push(GroupTurn {
                    connection_generation,
                    turn_index,
                    text: transcript.to_string(),
                    finalized: false,
                    trigger: None,
                });
                group.revision
            } else {
                0
            }
        };
        let _ = new_group_rev;
        let _ = session_id;
        return (true, effects);
    }
    let group_id = {
        let automation = &mut session.listening.automation;
        let next = automation.next_group_id.wrapping_add(1).max(1);
        automation.next_group_id = next;
        next
    };
    session.listening.automation.cancel_provisional();
    session.listening.automation.provisional = None;
    session.listening.automation.group = Some(SpeechGroup {
        id: group_id,
        automation_generation: generation,
        connection_generation,
        revision: 1,
        turns: vec![GroupTurn {
            connection_generation,
            turn_index,
            text: transcript.to_string(),
            finalized: false,
            trigger: None,
        }],
        phase: GroupPhase::Collecting,
        finalized_at: None,
        guard_ms: detection::STANDARD_GUARD_MS,
        guard_elapsed: false,
        eager_key: None,
        resumed_since_eager: false,
    });
    (true, effects)
}

pub fn on_live_update(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    transcript: &str,
    eligible: bool,
) {
    if !eligible {
        return;
    }
    if let Some(group) = session.listening.automation.group.as_mut() {
        if group.phase == GroupPhase::Collecting && group.connection_generation == connection_generation {
            if let Some(turn) = group.last_turn_mut() {
                if turn.connection_generation == connection_generation
                    && turn.turn_index == turn_index
                {
                    turn.text = transcript.to_string();
                }
            }
        }
    }
}

pub fn on_eager(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    transcript: &str,
) -> Vec<AutomationEffect> {
    let mut effects = Vec::new();
    let auto_send = session.listening.automation.auto_send;
    let listening_active = session.listening.desired
        && session.listening.kind == ListeningStateKind::Listening;
    if !auto_send || !listening_active || session.listening.gap {
        return effects;
    }
    let generation = session.listening.automation.generation;
    let group_id = match session.listening.automation.group.as_ref() {
        Some(group)
            if group.automation_generation == generation
                && group.phase == GroupPhase::Collecting => group.id,
        _ => return effects,
    };
    let mode_settings = decision_route_for_current(session);
    let (mode, settings, _thresholds) = mode_settings;
    {
        let Some(group) = session.listening.automation.group.as_mut() else {
            return effects;
        };
        if group.id != group_id {
            return effects;
        }
        if let Some(turn) = group.last_turn_mut() {
            if turn.connection_generation == connection_generation && turn.turn_index == turn_index {
                turn.text = transcript.to_string();
            }
        }
        let _ = settings.short_pause;
    }
    let (pending, latest, group_snapshot) = match session.listening.automation.group.as_ref() {
        Some(group) => {
            let (pending, latest) = group.pending_and_latest();
            (pending, latest, group.clone())
        }
        None => return effects,
    };
    let route_mode = mode;
    let (provisional, _action, fresh) = match route_mode {
        DetectorMode::LocalOnly => {
            let (provisional, action) = build_local_provisional(session, &group_snapshot, &settings, route_mode);
            (provisional, Some(action), true)
        }
        DetectorMode::Hybrid => {
            let fast = pending.is_empty() && detection::fast_rule_match(latest.as_str());
            if fast {
                let (provisional, action) =
                    build_local_provisional(session, &group_snapshot, &settings, route_mode);
                (provisional, Some(action), true)
            } else {
                match detection::build_google_decision_request(
                    session,
                    route_mode,
                    pending.as_slice(),
                    latest.as_str(),
                ) {
                    Ok(request) => {
                        let provisional = start_google_request(
                            &*session,
                            &group_snapshot,
                            request,
                            route_mode,
                            &mut effects,
                        );
                        (provisional, None, true)
                    }
                    Err(DetectionBuildError::Prerequisite(reason)) => (
                        ProvisionalDecision {
                            key: detection::decision_key(
                                session.id,
                                group_snapshot.connection_generation,
                                group_snapshot.automation_generation,
                                group_snapshot.turn_keys().as_slice(),
                                group_snapshot.revision,
                                &settings,
                                session.gemini_credential_revision,
                                format!(
                                    "{}:{}",
                                    detection::local_input_digest(
                                        session,
                                        pending.as_slice(),
                                        latest.as_str(),
                                        &settings,
                                    ),
                                    reason
                                )
                                .as_str(),
                            ),
                            group_id: group_snapshot.id,
                            group_revision: group_snapshot.revision,
                            automation_generation: group_snapshot.automation_generation,
                            kind: ProvisionalKind::Unavailable {
                                hold_kind: HoldKind::Prerequisite,
                                reason,
                            },
                            from_eager: false,
                        },
                        None,
                        true,
                    ),
                    Err(DetectionBuildError::HistoryTooLarge(reason)) => (
                        ProvisionalDecision {
                            key: detection::decision_key(
                                session.id,
                                group_snapshot.connection_generation,
                                group_snapshot.automation_generation,
                                group_snapshot.turn_keys().as_slice(),
                                group_snapshot.revision,
                                &settings,
                                session.gemini_credential_revision,
                                reason.as_str(),
                            ),
                            group_id: group_snapshot.id,
                            group_revision: group_snapshot.revision,
                            automation_generation: group_snapshot.automation_generation,
                            kind: ProvisionalKind::Unavailable {
                                hold_kind: HoldKind::LocalReview,
                                reason,
                            },
                            from_eager: false,
                        },
                        None,
                        true,
                    ),
                }
            }
        }
        DetectorMode::GoogleDecisions => {
            match detection::build_google_decision_request(
                session,
                route_mode,
                pending.as_slice(),
                latest.as_str(),
            ) {
                Ok(request) => {
                    let provisional = start_google_request(
                        &*session,
                        &group_snapshot,
                        request,
                        route_mode,
                        &mut effects,
                    );
                    (provisional, None, true)
                }
                Err(DetectionBuildError::Prerequisite(reason)) => (
                    ProvisionalDecision {
                        key: detection::decision_key(
                            session.id,
                            group_snapshot.connection_generation,
                            group_snapshot.automation_generation,
                            group_snapshot.turn_keys().as_slice(),
                            group_snapshot.revision,
                            &settings,
                            session.gemini_credential_revision,
                            format!(
                                "{}:{}",
                                detection::local_input_digest(
                                    session,
                                    pending.as_slice(),
                                    latest.as_str(),
                                    &settings,
                                ),
                                reason
                            )
                            .as_str(),
                        ),
                        group_id: group_snapshot.id,
                        group_revision: group_snapshot.revision,
                        automation_generation: group_snapshot.automation_generation,
                        kind: ProvisionalKind::Unavailable {
                            hold_kind: HoldKind::Prerequisite,
                            reason,
                        },
                        from_eager: false,
                    },
                    None,
                    true,
                ),
                Err(DetectionBuildError::HistoryTooLarge(reason)) => (
                    ProvisionalDecision {
                        key: detection::decision_key(
                            session.id,
                            group_snapshot.connection_generation,
                            group_snapshot.automation_generation,
                            group_snapshot.turn_keys().as_slice(),
                            group_snapshot.revision,
                            &settings,
                            session.gemini_credential_revision,
                            reason.as_str(),
                        ),
                        group_id: group_snapshot.id,
                        group_revision: group_snapshot.revision,
                        automation_generation: group_snapshot.automation_generation,
                        kind: ProvisionalKind::Unavailable {
                            hold_kind: HoldKind::LocalReview,
                            reason,
                        },
                        from_eager: false,
                    },
                    None,
                    true,
                ),
            }
        }
    };
    if fresh {
        // Cancel an older pending request before replacing the provisional.
        session.listening.automation.cancel_provisional();
        let mut provisional = provisional;
        if mode == DetectorMode::Hybrid && pending.is_empty() && detection::fast_rule_match(latest.as_str()) {
            provisional.from_eager = true;
        } else if mode == DetectorMode::LocalOnly {
            provisional.from_eager = true;
        } else {
            provisional.from_eager = true;
        }
        let key = provisional.key.clone();
        let is_pending = matches!(&provisional.kind, ProvisionalKind::Pending { .. });
        let is_unavailable = matches!(&provisional.kind, ProvisionalKind::Unavailable { .. });
        if let Some(group) = session.listening.automation.group.as_mut() {
            if group.id == group_id {
                group.eager_key = Some(key.clone());
            }
        }
        session.listening.automation.provisional = Some(provisional);
        if is_unavailable {
            // Wait for finalization to hold the draft; no request was started.
        } else if is_pending {
            effects.push(AutomationEffect::ScheduleTimer {
                session_id: session.id,
                group_id: Some(group_id),
                reservation_id: None,
                revision: group_snapshot.revision,
                key: Some(key),
                kind: TimerKind::EagerExpire,
                delay_ms: 4000,
            });
        }
    }
    effects
}

pub fn on_turn_resumed(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    transcript: &str,
) -> Vec<AutomationEffect> {
    if let Some(group) = session.listening.automation.group.as_mut() {
        if group.connection_generation == connection_generation {
            if let Some(turn) = group.last_turn_mut() {
                if turn.connection_generation == connection_generation
                    && turn.turn_index == turn_index
                {
                    turn.text = transcript.to_string();
                }
            }
            if group.phase == GroupPhase::Guarding || group.phase == GroupPhase::WaitContinuation {
                group.revision = group.revision.wrapping_add(1).max(1);
                group.phase = GroupPhase::Collecting;
                group.finalized_at = None;
                group.guard_elapsed = false;
                group.eager_key = None;
                group.resumed_since_eager = true;
            } else if group.phase == GroupPhase::Collecting {
                group.resumed_since_eager = true;
                group.eager_key = None;
            }
        }
    }
    session.listening.automation.cancel_provisional();
    session.listening.automation.provisional = None;
    Vec::new()
}

pub fn on_finalized_turn(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    transcript: &str,
    trigger: Option<&str>,
    manual_reservation_match: bool,
) -> Vec<AutomationEffect> {
    let mut effects = Vec::new();
        let gap = session.listening.gap;
    let _ = manual_reservation_match;
    let Some(group_id) = session.listening.automation.group.as_ref().map(|group| group.id) else {
        return effects;
    };
    let trigger_string = trigger.map(|value| value.to_ascii_lowercase());
    let trigger_model = trigger_string.as_deref() == Some("model");
    let trigger_manual = trigger_string.as_deref() == Some("manual");
    let current_generation = session.listening.automation.generation;
    {
        let Some(group) = session.listening.automation.group.as_mut() else {
            return effects;
        };
        if group.id != group_id || group.automation_generation != current_generation {
            return effects;
        }
        if let Some(turn) = group.last_turn_mut() {
            if turn.connection_generation == connection_generation && turn.turn_index == turn_index {
                turn.text = transcript.to_string();
                turn.finalized = true;
                turn.trigger = trigger_string.clone();
            }
        }
    }
    if trigger_manual {
        // A manual final must have the reserved manual operation; otherwise it
        // bypasses automation and is handled by listening as a manual draft.
        return effects;
    }
    let auto_send = session.listening.automation.auto_send;
    let listening_active = session.listening.desired
        && session.listening.kind == ListeningStateKind::Listening;
    let Some(group_snapshot) = session.listening.automation.group.as_ref().cloned() else {
        return effects;
    };
    if !auto_send || !listening_active || session.listening.gap {
        let text = group_snapshot.full_text();
        let reason = if !auto_send {
            "Auto-send was off or turned off before this speech could be sent. Review, edit, or send manually."
        } else {
            "Listening is not active. Review this speech before sending."
        };
        clear_group_and_provisional(&mut session.listening.automation);
        action_to_review_draft(
            session,
            text.as_str(),
            SpeechDraftOrigin::FinalTurn,
            gap,
            reason.to_string(),
            if gap { HoldKind::Gap } else { HoldKind::Manual },
            Vec::new(),
            None,
            None,
            None,
        );
        return effects;
    }
    let (mode, settings, thresholds) = decision_route_for_current(session);
    let (pending, latest) = group_snapshot.pending_and_latest();
    let full_text = group_snapshot.full_text();
    let route_is_google = matches!(mode, DetectorMode::GoogleDecisions)
        || (mode == DetectorMode::Hybrid
            && !(pending.is_empty() && detection::fast_rule_match(latest.as_str())));
    let route = match mode {
        DetectorMode::LocalOnly => {
            if pending.is_empty() && detection::fast_rule_match(latest.as_str()) {
                AutoRoute::LocalFast
            } else {
                AutoRoute::LocalRules
            }
        }
        DetectorMode::Hybrid => {
            if route_is_google {
                AutoRoute::HybridGoogle
            } else {
                AutoRoute::HybridLocal
            }
        }
        DetectorMode::GoogleDecisions => AutoRoute::Google,
    };
    let existing = session.listening.automation.provisional.clone();
    let eager_identical = existing
        .as_ref()
        .map(|provisional| provisional.from_eager && group_snapshot.eager_key.as_deref() == Some(provisional.key.as_str()) && !group_snapshot.resumed_since_eager)
        .unwrap_or(false);
    if !route_is_google {
        let (mut provisional, _action) = build_local_provisional(session, &group_snapshot, &settings, mode);
        provisional.from_eager = eager_identical;
        let digest = detection::local_input_digest(session, pending.as_slice(), latest.as_str(), &settings);
        let expected_key = detection::decision_key(
            session.id,
            group_snapshot.connection_generation,
            group_snapshot.automation_generation,
            group_snapshot.turn_keys().as_slice(),
            group_snapshot.revision,
            &settings,
            session.gemini_credential_revision,
            digest.as_str(),
        );
        let reused = existing
            .filter(|value| value.key == expected_key && value.group_id == group_snapshot.id && value.group_revision == group_snapshot.revision)
            .map(|value| {
                let same_from_eager = eager_identical && value.key == expected_key;
                (value, same_from_eager)
            });
        let (provisional_final, identical) = if let Some((mut reused, same_eager)) = reused {
            let action = match &reused.kind {
                ProvisionalKind::Action { action, route: reused_route } => {
                    Some((action.clone(), *reused_route))
                }
                ProvisionalKind::Pending { .. } | ProvisionalKind::Google(_) | ProvisionalKind::Unavailable { .. } => None,
            };
            if let Some((action, reused_route)) = action {
                reused.kind = ProvisionalKind::Action { action, route: reused_route };
                (reused, same_eager)
            } else {
                provisional.from_eager = same_eager;
                let resolved_action = provisional_action_from_kind(&provisional.kind)
                    .unwrap_or_else(|| _action.clone());
                provisional.kind = ProvisionalKind::Action {
                    action: resolved_action,
                    route,
                };
                (provisional, same_eager)
            }
        } else {
            session.listening.automation.cancel_provisional();
            provisional.from_eager = false;
            (provisional, false)
        };
        let action = match &provisional_final.kind {
            ProvisionalKind::Action { action, .. } => action.clone(),
            _ => return effects,
        };
        session.listening.automation.provisional = Some(provisional_final);
        evaluate_and_apply_ready(
            session,
            action,
            group_snapshot.id,
            route,
            trigger_model,
            identical && eager_identical,
            &mut effects,
        );
        return effects;
    }
    // Google route.
    match detection::build_google_decision_request(session, mode, pending.as_slice(), latest.as_str()) {
        Err(DetectionBuildError::Prerequisite(reason)) => {
            let key_reason = reason.clone();
            let provisional = ProvisionalDecision {
                key: detection::decision_key(
                    session.id,
                    group_snapshot.connection_generation,
                    group_snapshot.automation_generation,
                    group_snapshot.turn_keys().as_slice(),
                    group_snapshot.revision,
                    &settings,
                    session.gemini_credential_revision,
                    format!(
                        "{}:{}",
                        detection::local_input_digest(
                            session,
                            pending.as_slice(),
                            latest.as_str(),
                            &settings,
                        ),
                        key_reason
                    )
                    .as_str(),
                ),
                group_id: group_snapshot.id,
                group_revision: group_snapshot.revision,
                automation_generation: group_snapshot.automation_generation,
                kind: ProvisionalKind::Unavailable {
                    hold_kind: HoldKind::Prerequisite,
                    reason,
                },
                from_eager: false,
            };
            let same = existing
                .as_ref()
                .map(|value| value.key == provisional.key)
                .unwrap_or(false);
            if !same {
                session.listening.automation.cancel_provisional();
                session.listening.automation.provisional = Some(provisional.clone());
            } else if existing.is_some() {
                session.listening.automation.provisional = existing;
            }
            let current = session.listening.automation.provisional.clone().unwrap_or(provisional);
            if let ProvisionalKind::Unavailable { hold_kind, reason } = current.kind {
                clear_group_and_provisional(&mut session.listening.automation);
                action_to_review_draft(
                    session,
                    full_text.as_str(),
                    SpeechDraftOrigin::FinalTurn,
                    gap,
                    reason,
                    hold_kind,
                    Vec::new(),
                    None,
                    None,
                    Some(route),
                );
            }
            return effects;
        }
        Err(DetectionBuildError::HistoryTooLarge(reason)) => {
            clear_group_and_provisional(&mut session.listening.automation);
            action_to_review_draft(
                session,
                full_text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                reason,
                HoldKind::LocalReview,
                Vec::new(),
                None,
                None,
                Some(route),
            );
            return effects;
        }
        Ok(request) => {
            let expected_key = detection::decision_key(
                session.id,
                group_snapshot.connection_generation,
                group_snapshot.automation_generation,
                group_snapshot.turn_keys().as_slice(),
                group_snapshot.revision,
                &settings,
                session.gemini_credential_revision,
                request.digest.as_str(),
            );
            let reused = existing.filter(|value| {
                value.key == expected_key
                    && value.group_id == group_snapshot.id
                    && value.group_revision == group_snapshot.revision
            });
            if let Some(mut provisional) = reused {
                let identical = eager_identical
                    && provisional.key == expected_key
                    && group_snapshot.eager_key.as_deref() == Some(expected_key.as_str())
                    && !group_snapshot.resumed_since_eager;
                provisional.from_eager = identical;
                match provisional.kind.clone() {
                    ProvisionalKind::Action { action, route: existing_route } => {
                        session.listening.automation.provisional = Some(provisional);
                        evaluate_and_apply_ready(
                            session,
                            action,
                            group_snapshot.id,
                            existing_route,
                            trigger_model,
                            identical,
                            &mut effects,
                        );
                    }
                    ProvisionalKind::Google(decision) => {
                        let action = detection::evaluate_google_decision(session, &decision, thresholds);
                        let final_route = existing_route_for_mode(mode);
                        provisional.kind = ProvisionalKind::Action {
                            action: action.clone(),
                            route: final_route,
                        };
                        session.listening.automation.provisional = Some(provisional);
                        if matches!(action, DetectionAction::Eligible { .. }) {
                            evaluate_and_apply_ready(
                                session,
                                action,
                                group_snapshot.id,
                                final_route,
                                trigger_model,
                                false,
                                &mut effects,
                            );
                        } else {
                            let (current_text, _) = session
                                .listening
                                .automation
                                .group
                                .as_ref()
                                .map(|group| (group.full_text(), group.pending_and_latest()))
                                .unwrap_or((full_text.clone(), (Vec::new(), String::new())));
                            apply_non_dispatch_action(
                                session,
                                action,
                                group_snapshot.id,
                                current_text.as_str(),
                                gap,
                                Some(final_route),
                                &mut effects,
                            );
                        }
                    }
                    ProvisionalKind::Pending { cancel_tx } => {
                        // Reuse the in-flight request; keep it stored.
                        provisional.from_eager = identical;
                        session.listening.automation.provisional = Some(provisional);
                        let session_id = session.id;
                        if let Some(group) = session.listening.automation.group.as_mut() {
                            if group.id == group_snapshot.id {
                                group.phase = GroupPhase::Guarding;
                                group.finalized_at = Some(Instant::now());
                                group.guard_ms = detection::STANDARD_GUARD_MS;
                                group.guard_elapsed = false;
                            }
                        }
                        effects.push(AutomationEffect::ScheduleTimer {
                            session_id,
                            group_id: Some(group_snapshot.id),
                            reservation_id: None,
                            revision: group_snapshot.revision,
                            key: Some(expected_key.clone()),
                            kind: TimerKind::Guard,
                            delay_ms: detection::STANDARD_GUARD_MS,
                        });
                        effects.push(AutomationEffect::ScheduleTimer {
                            session_id,
                            group_id: Some(group_snapshot.id),
                            reservation_id: None,
                            revision: group_snapshot.revision,
                            key: Some(expected_key),
                            kind: TimerKind::FinalDeadline,
                            delay_ms: detection::FINAL_DECISION_DEADLINE_MS,
                        });
                        let _ = cancel_tx;
                    }
                    ProvisionalKind::Unavailable { hold_kind, reason } => {
                        clear_group_and_provisional(&mut session.listening.automation);
                        action_to_review_draft(
                            session,
                            full_text.as_str(),
                            SpeechDraftOrigin::FinalTurn,
                            gap,
                            reason,
                            hold_kind,
                            Vec::new(),
                            None,
                            None,
                            Some(route),
                        );
                    }
                }
            } else {
                session.listening.automation.cancel_provisional();
                let provisional = start_google_request(
                    session,
                    &group_snapshot,
                    request,
                    mode,
                    &mut effects,
                );
                let key = provisional.key.clone();
                session.listening.automation.provisional = Some(provisional);
                if let Some(group) = session.listening.automation.group.as_mut() {
                    if group.id == group_snapshot.id {
                        group.phase = GroupPhase::Guarding;
                        group.finalized_at = Some(Instant::now());
                        group.guard_ms = detection::STANDARD_GUARD_MS;
                        group.guard_elapsed = false;
                    }
                }
                effects.push(AutomationEffect::ScheduleTimer {
                    session_id: session.id,
                    group_id: Some(group_snapshot.id),
                    reservation_id: None,
                    revision: group_snapshot.revision,
                    key: Some(key.clone()),
                    kind: TimerKind::Guard,
                    delay_ms: detection::STANDARD_GUARD_MS,
                });
                effects.push(AutomationEffect::ScheduleTimer {
                    session_id: session.id,
                    group_id: Some(group_snapshot.id),
                    reservation_id: None,
                    revision: group_snapshot.revision,
                    key: Some(key),
                    kind: TimerKind::FinalDeadline,
                    delay_ms: detection::FINAL_DECISION_DEADLINE_MS,
                });
            }
        }
    }
    effects
}

fn existing_route_for_mode(mode: DetectorMode) -> AutoRoute {
    match mode {
        DetectorMode::LocalOnly => AutoRoute::LocalRules,
        DetectorMode::Hybrid => AutoRoute::HybridGoogle,
        DetectorMode::GoogleDecisions => AutoRoute::Google,
    }
}

fn provisional_action_from_kind(kind: &ProvisionalKind) -> Option<DetectionAction> {
    match kind {
        ProvisionalKind::Action { action, .. } => Some(action.clone()),
        _ => None,
    }
}

fn on_decision_result(
    app: &AppHandle,
    session_id: u64,
    group_id: u64,
    group_revision: u64,
    automation_generation: u64,
    key: String,
    result: DecisionTaskResult,
) {
    let state = app.state::<AppState>();
    let mut effects = Vec::new();
    let mut changed = false;
    {
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id {
            return;
        }
        let gap = session.listening.gap;
        let matching = session
            .listening
            .automation
            .provisional
            .as_ref()
            .map(|provisional| {
                provisional.key == key
                    && provisional.group_id == group_id
                    && provisional.group_revision == group_revision
                    && provisional.automation_generation == automation_generation
                    && matches!(&provisional.kind, ProvisionalKind::Pending { .. })
                    && session.listening.automation.generation == automation_generation
            })
            .unwrap_or(false);
        if !matching {
            return;
        }
        let group_ok = session
            .listening
            .automation
            .group
            .as_ref()
            .map(|group| {
                group.id == group_id
                    && group.revision == group_revision
                    && group.automation_generation == automation_generation
            })
            .unwrap_or(false);
        if !group_ok {
            return;
        }
        let (mode, settings, thresholds) = decision_route_for_current(session);
        let final_route = existing_route_for_mode(mode);
        match result {
            DecisionTaskResult::Decision(decision) => {
                let provisional_finalized = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| group.phase != GroupPhase::Collecting)
                    .unwrap_or(false);
                if !provisional_finalized {
                    if let Some(provisional) = session.listening.automation.provisional.as_mut() {
                        provisional.kind = ProvisionalKind::Google(decision);
                    }
                    changed = true;
                } else {
                    let action = detection::evaluate_google_decision(session, &decision, thresholds);
                    let eval_text = session
                        .listening
                        .automation
                        .group
                        .as_ref()
                        .map(|group| group.full_text())
                        .unwrap_or_default();
                    let guard_elapsed = session
                        .listening
                        .automation
                        .group
                        .as_ref()
                        .map(|group| {
                            group.guard_elapsed
                                || group
                                    .finalized_at
                                    .map(|started| started.elapsed() >= Duration::from_millis(group.guard_ms))
                                    .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if let Some(provisional) = session.listening.automation.provisional.as_mut() {
                        provisional.kind = ProvisionalKind::Action {
                            action: action.clone(),
                            route: final_route,
                        };
                    }
                    if matches!(action, DetectionAction::Eligible { .. }) {
                        if guard_elapsed {
                            if let Some(group) = session.listening.automation.group.as_mut() {
                                if group.id == group_id {
                                    group.guard_elapsed = true;
                                }
                            }
                            effects.push(AutomationEffect::DispatchAutomatic {
                                session_id,
                                group_id,
                                group_revision,
                                automation_generation,
                                key,
                            });
                        }
                        // Otherwise the guard timer will dispatch once it elapses.
                    } else {
                        apply_non_dispatch_action(
                            session,
                            action,
                            group_id,
                            eval_text.as_str(),
                            gap,
                            Some(final_route),
                            &mut effects,
                        );
                    }
                    changed = true;
                }
            }
            DecisionTaskResult::Failed { hold_kind, reason } => {
                let final_text = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| group.full_text())
                    .unwrap_or_default();
                clear_group_and_provisional(&mut session.listening.automation);
                action_to_review_draft(
                    session,
                    final_text.as_str(),
                    SpeechDraftOrigin::FinalTurn,
                    gap,
                    reason,
                    hold_kind,
                    Vec::new(),
                    None,
                    None,
                    Some(final_route),
                );
                changed = true;
            }
        }
        let _ = settings;
    }
    if changed {
        emit_session(app, session_id);
    }
    if !effects.is_empty() {
        run_effects_impl(app, effects);
    }
}

fn on_timer(
    app: &AppHandle,
    session_id: u64,
    group_id: Option<u64>,
    reservation_id: Option<u64>,
    revision: u64,
    key: Option<String>,
    kind: TimerKind,
) {
    match kind {
        TimerKind::ManualExpire => {
            let state = app.state::<AppState>();
            let mut changed = false;
            {
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return;
                };
                let gap = session.listening.gap;
                let _ = gap;
                if session.id != session_id {
                    return;
                }
                let matching_id = session
                    .listening
                    .automation
                    .manual_reservation
                    .as_ref()
                    .map(|reservation| reservation.id == reservation_id.unwrap_or(0))
                    .unwrap_or(false);
                if !matching_id {
                    return;
                }
                let taken = session.listening.automation.manual_reservation.take();
                if let Some(mut reservation) = taken {
                    let text = session
                        .listening
                        .live_turn
                        .as_ref()
                        .map(|live| live.transcript.clone())
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or(reservation.transcript_snapshot.clone());
                    if let Some(tx) = reservation.outcome_tx.take() {
                        let _ = tx.send(ManualForceOutcome::Failed {
                            reason: "The turn did not end within one second. The visible speech was kept as a draft."
                                .to_string(),
                            connection_generation: reservation.connection_generation,
                            turn_index: reservation.turn_index,
                        });
                    }
                    let key_pair = (reservation.connection_generation, reservation.turn_index);
                    session.listening.committed_turns.insert(key_pair);
                    if let Some(live) = session.listening.live_turn.as_ref() {
                        if live.connection_generation == reservation.connection_generation
                            && live.turn_index == reservation.turn_index
                        {
                            session.listening.live_turn = None;
                        }
                    }
                    let reason = "The turn did not end within one second. The visible speech was kept as a draft.";
                    add_auto_review_draft(
                        session,
                        text.as_str(),
                        SpeechDraftOrigin::Stopped,
                        false,
                        HoldKind::Manual,
                        reason.to_string(),
                        Vec::new(),
                        None,
                        None,
                        None,
                    );
                    session.listening.automation.cancel_provisional();
                    session.listening.automation.group = None;
                    session.listening.touch();
                    changed = true;
                }
            }
            if changed {
                emit_session(app, session_id);
            }
        }
        TimerKind::EagerExpire => {
            let state = app.state::<AppState>();
            let mut changed = false;
            {
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return;
                };
                let gap = session.listening.gap;
                if session.id != session_id {
                    return;
                }
                let matches = session
                    .listening
                    .automation
                    .provisional
                    .as_ref()
                    .map(|provisional| {
                        provisional.key.as_str() == key.as_deref().unwrap_or("")
                            && matches!(&provisional.kind, ProvisionalKind::Pending { .. })
                            && provisional.from_eager
                    })
                    .unwrap_or(false);
                let collecting = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| {
                        group.phase == GroupPhase::Collecting
                            && group_id.map(|id| group.id == id).unwrap_or(false)
                            && group.revision == revision
                    })
                    .unwrap_or(false);
                if matches && collecting {
                    session.listening.automation.cancel_provisional();
                    session.listening.automation.provisional = None;
                    if let Some(group) = session.listening.automation.group.as_mut() {
                        group.eager_key = None;
                    }
                    changed = true;
                }
            }
            if changed {
                emit_session(app, session_id);
            }
        }
        TimerKind::Guard => {
            let state = app.state::<AppState>();
            let mut effects = Vec::new();
            let mut changed = false;
            {
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return;
                };
                let gap = session.listening.gap;
                if session.id != session_id {
                    return;
                }
                let current_generation = session.listening.automation.generation;
                let group_ok = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| {
                        Some(group.id) == group_id
                            && group.revision == revision
                            && group.phase == GroupPhase::Guarding
                            && group.automation_generation == current_generation
                    })
                    .unwrap_or(false);
                if !group_ok {
                    return;
                }
                let provisional_key = session
                    .listening
                    .automation
                    .provisional
                    .as_ref()
                    .map(|provisional| provisional.key.clone())
                    .unwrap_or_default();
                if key
                    .as_deref()
                    .map(|expected| expected != provisional_key.as_str())
                    .unwrap_or(false)
                {
                    return;
                }
                if let Some(group) = session.listening.automation.group.as_mut() {
                    group.guard_elapsed = true;
                }
                let is_eligible_action = session
                    .listening
                    .automation
                    .provisional
                    .as_ref()
                    .map(|provisional| {
                        matches!(
                            &provisional.kind,
                            ProvisionalKind::Action {
                                action: DetectionAction::Eligible { .. },
                                ..
                            }
                        )
                    })
                    .unwrap_or(false);
                if is_eligible_action {
                    effects.push(AutomationEffect::DispatchAutomatic {
                        session_id,
                        group_id: group_id.unwrap_or(0),
                        group_revision: revision,
                        automation_generation: session.listening.automation.generation,
                        key: provisional_key,
                    });
                }
                changed = true;
            }
            if changed {
                emit_session(app, session_id);
            }
            if !effects.is_empty() {
                run_effects_impl(app, effects);
            }
        }
        TimerKind::FinalDeadline => {
            let state = app.state::<AppState>();
            let mut changed = false;
            {
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return;
                };
                let gap = session.listening.gap;
                if session.id != session_id {
                    return;
                }
                let still_pending = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| {
                        Some(group.id) == group_id
                            && group.revision == revision
                            && group.phase == GroupPhase::Guarding
                    })
                    .unwrap_or(false)
                    && session
                        .listening
                        .automation
                        .provisional
                        .as_ref()
                        .map(|provisional| {
                            key.as_deref()
                                .map(|expected| expected == provisional.key.as_str())
                                .unwrap_or(true)
                                && matches!(&provisional.kind, ProvisionalKind::Pending { .. })
                        })
                        .unwrap_or(false);
                if !still_pending {
                    return;
                }
                let text = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| group.full_text())
                    .unwrap_or_default();
                clear_group_and_provisional(&mut session.listening.automation);
                action_to_review_draft(
                    session,
                    text.as_str(),
                    SpeechDraftOrigin::FinalTurn,
                    gap,
                    "Google Decisions did not finish within 900 ms. Held for review; send manually, edit, or switch to Local only."
                        .to_string(),
                    HoldKind::DetectionUnavailable,
                    Vec::new(),
                    None,
                    None,
                    None,
                );
                changed = true;
            }
            if changed {
                emit_session(app, session_id);
            }
        }
        TimerKind::WaitContinuation => {
            let state = app.state::<AppState>();
            let mut changed = false;
            {
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return;
                };
                let gap = session.listening.gap;
                if session.id != session_id {
                    return;
                }
                let waiting = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| {
                        Some(group.id) == group_id
                            && group.revision == revision
                            && group.phase == GroupPhase::WaitContinuation
                    })
                    .unwrap_or(false);
                if !waiting {
                    return;
                }
                let text = session
                    .listening
                    .automation
                    .group
                    .as_ref()
                    .map(|group| group.full_text())
                    .unwrap_or_default();
                clear_group_and_provisional(&mut session.listening.automation);
                action_to_review_draft(
                    session,
                    text.as_str(),
                    SpeechDraftOrigin::FinalTurn,
                    gap,
                    "Speech still looked incomplete after waiting 8 seconds. Review, edit, or send it manually."
                        .to_string(),
                    HoldKind::IncompleteTimeout,
                    Vec::new(),
                    None,
                    None,
                    None,
                );
                changed = true;
            }
            if changed {
                emit_session(app, session_id);
            }
        }
    }
}

fn execute_automatic_dispatch(
    app: &AppHandle,
    session_id: u64,
    group_id: u64,
    group_revision: u64,
    automation_generation: u64,
    key: String,
) {
    let state = app.state::<AppState>();
    let mut prepared: Option<(PreparedQuestion, AnswerSink)> = None;
    let mut emit_changed = false;
    let mut effects: Vec<AutomationEffect> = Vec::new();
    {
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id {
            return;
        }
        let gap = session.listening.gap;
        let group_ok = session
            .listening
            .automation
            .group
            .as_ref()
            .map(|group| {
                group.id == group_id
                    && group.revision == group_revision
                    && group.automation_generation == automation_generation
                    && group.phase == GroupPhase::Guarding
                    && group.guard_elapsed
            })
            .unwrap_or(false);
        let provisional_ok = session
            .listening
            .automation
            .provisional
            .as_ref()
            .map(|provisional| {
                provisional.key == key
                    && matches!(
                        &provisional.kind,
                        ProvisionalKind::Action {
                            action: DetectionAction::Eligible { .. },
                            ..
                        }
                    )
            })
            .unwrap_or(false);
        if !group_ok || !provisional_ok || session.listening.automation.generation != automation_generation {
            return;
        }
        let listening_ok = session.listening.automation.auto_send
            && session.listening.desired
            && session.listening.kind == ListeningStateKind::Listening
            && !gap
            && !session.listening.manual_mode;
        let (text, turn_keys, turn_route) = session
            .listening
            .automation
            .group
            .as_ref()
            .map(|group| (group.full_text(), group.turn_keys(), group.revision))
            .unwrap_or((String::new(), Vec::new(), 0));
        let (action, route) = match session.listening.automation.provisional.as_ref().map(|p| p.kind.clone()) {
            Some(ProvisionalKind::Action { action, route }) => (Some(action), Some(route)),
            _ => (None, None),
        };
        let Some(DetectionAction::Eligible { fast_match, threading }) = action else {
            return;
        };
        let Some(route) = route else {
            return;
        };
        if !listening_ok {
            clear_group_and_provisional(&mut session.listening.automation);
            action_to_review_draft(
                session,
                text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                "Auto-send is no longer active for this speech. Review, edit, or send manually."
                    .to_string(),
                HoldKind::ContextChanged,
                Vec::new(),
                None,
                None,
                None,
            );
            emit_changed = true;
        } else if let Some((reason, hold_kind)) = detection::check_auto_evidence(session, text.as_str()) {
            clear_group_and_provisional(&mut session.listening.automation);
            action_to_review_draft(
                session,
                text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                reason,
                hold_kind,
                Vec::new(),
                None,
                None,
                Some(route),
            );
            emit_changed = true;
        } else {
            let spec = AutoDispatchSpec {
                text: text.clone(),
                turn_keys: turn_keys.clone(),
                threading: threading.clone(),
                fast_match,
                route,
                group_revision: turn_route,
                automation_generation,
                context_epoch: session.manual_context_epoch,
            };
            clear_group_and_provisional(&mut session.listening.automation);
            session.listening.touch();
            if session.active_answer.is_some() {
                if session.listening.automation.queued.is_none() {
                    let next_seq = session.listening.automation.next_queued_seq.wrapping_add(1).max(1);
                    session.listening.automation.next_queued_seq = next_seq;
                    let queued = QueuedAutomatic {
                        id: format!("AQ{next_seq}"),
                        preview: make_preview(text.as_str(), 180),
                        reason: "Waiting while the current answer streams. The queued question will be revalidated when it finishes."
                            .to_string(),
                        spec,
                    };
                    session.listening.automation.queued = Some(queued);
                    bump_revision(session);
                } else {
                    action_to_review_draft(
                        session,
                        text.as_str(),
                        SpeechDraftOrigin::FinalTurn,
                        gap,
                        "Another automatic question is already waiting while an answer streams. Keep this one for review."
                            .to_string(),
                        HoldKind::BusyQueue,
                        Vec::new(),
                        None,
                        None,
                        Some(route),
                    );
                }
                emit_changed = true;
            } else {
                let sink = AnswerSink::Events { app: app.clone() };
                let input = DispatchInput {
                    text: spec.text.clone(),
                    speech_draft_id: None,
                    record_as_speech: true,
                    reply_target: None,
                    forced_reply_to_ids: match &spec.threading {
                        AutoThreading::ReplyTo(ids) => Some(ids.clone()),
                        _ => None,
                    },
                    forced_new_topic: matches!(&spec.threading, AutoThreading::NewTopic),
                    linked_code: None,
                    allow_personal_in_problem_only: false,
                    automatic: true,
                    base_revision: None,
                    submission_id: None,
                };
                match session::prepare_dispatch_locked(session, session_id, input, sink.clone()) {
                    Ok(prepared_question) if prepared_question.outcome.status == session::SendStatus::Accepted => {
                        prepared = Some((prepared_question, sink));
                    }
                    Ok(prepared_question) => {
                        let reason = prepared_question
                            .outcome
                            .message
                            .clone()
                            .unwrap_or_else(|| "This question needs review before it can be sent.".to_string());
                        action_to_review_draft(
                            session,
                            spec.text.as_str(),
                            SpeechDraftOrigin::FinalTurn,
                            gap,
                            reason,
                            HoldKind::GroundingPrompt,
                            Vec::new(),
                            None,
                            None,
                            Some(route),
                        );
                        emit_changed = true;
                    }
                    Err(reason) => {
                        action_to_review_draft(
                            session,
                            spec.text.as_str(),
                            SpeechDraftOrigin::FinalTurn,
                            gap,
                            reason,
                            HoldKind::GroundingPrompt,
                            Vec::new(),
                            None,
                            None,
                            Some(route),
                        );
                        emit_changed = true;
                    }
                }
            }
        }
    }
    if emit_changed {
        emit_session(app, session_id);
    }
    if let Some((prepared_question, sink)) = prepared {
        if let Err(_) = session::finish_prepared(app, state.inner(), prepared_question, sink) {
            emit_session(app, session_id);
        }
    }
    if !effects.is_empty() {
        run_effects_impl(app, effects);
    }
}

pub fn after_answer_finished(app: &AppHandle, session_id: u64) {
    let state = app.state::<AppState>();
    let mut prepared: Option<(PreparedQuestion, AnswerSink)> = None;
    let mut emit_changed = false;
    {
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id {
            return;
        }
        let gap = session.listening.gap;
        let Some(queued) = session.listening.automation.queued.take() else {
            return;
        };
        session.listening.touch();
        bump_revision(session);
        let auto_ok = session.listening.automation.auto_send
            && session.listening.desired
            && session.listening.kind == ListeningStateKind::Listening
            && !gap
            && !session.listening.manual_mode
            && session.listening.automation.generation == queued.spec.automation_generation;
        if !auto_ok {
            action_to_review_draft(
                session,
                queued.spec.text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                "Auto-send or listening changed while this question was queued. Review it before sending."
                    .to_string(),
                HoldKind::QueuedContextChanged,
                Vec::new(),
                None,
                None,
                Some(queued.spec.route),
            );
            emit_changed = true;
        } else if session.manual_context_epoch != queued.spec.context_epoch {
            action_to_review_draft(
                session,
                queued.spec.text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                "Context changed while an answer was streaming. Review this queued question before sending."
                    .to_string(),
                HoldKind::QueuedContextChanged,
                Vec::new(),
                None,
                None,
                Some(queued.spec.route),
            );
            emit_changed = true;
        } else if let Some((reason, hold_kind)) = detection::check_auto_evidence(session, queued.spec.text.as_str()) {
            action_to_review_draft(
                session,
                queued.spec.text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                reason,
                hold_kind,
                Vec::new(),
                None,
                None,
                Some(queued.spec.route),
            );
            emit_changed = true;
        } else {
            let sink = AnswerSink::Events { app: app.clone() };
            let input = DispatchInput {
                text: queued.spec.text.clone(),
                speech_draft_id: None,
                record_as_speech: true,
                reply_target: None,
                forced_reply_to_ids: match &queued.spec.threading {
                    AutoThreading::ReplyTo(ids) => Some(ids.clone()),
                    _ => None,
                },
                forced_new_topic: matches!(&queued.spec.threading, AutoThreading::NewTopic),
                linked_code: None,
                allow_personal_in_problem_only: false,
                automatic: true,
                base_revision: None,
                submission_id: None,
            };
            match session::prepare_dispatch_locked(session, session_id, input, sink.clone()) {
                Ok(prepared_question) if prepared_question.outcome.status == session::SendStatus::Accepted => {
                    prepared = Some((prepared_question, sink));
                }
                Ok(prepared_question) => {
                    let reason = prepared_question
                        .outcome
                        .message
                        .clone()
                        .unwrap_or_else(|| "This queued question needs review before it can be sent.".to_string());
                    action_to_review_draft(
                        session,
                        queued.spec.text.as_str(),
                        SpeechDraftOrigin::FinalTurn,
                        gap,
                        reason,
                        HoldKind::GroundingPrompt,
                        Vec::new(),
                        None,
                        None,
                        Some(queued.spec.route),
                    );
                    emit_changed = true;
                }
                Err(reason) => {
                    action_to_review_draft(
                        session,
                        queued.spec.text.as_str(),
                        SpeechDraftOrigin::FinalTurn,
                        gap,
                        reason,
                        HoldKind::GroundingPrompt,
                        Vec::new(),
                        None,
                        None,
                        Some(queued.spec.route),
                    );
                    emit_changed = true;
                }
            }
        }
    }
    if emit_changed {
        emit_session(app, session_id);
    }
    if let Some((prepared_question, sink)) = prepared {
        let _ = session::finish_prepared(app, state.inner(), prepared_question, sink);
    }
}

pub fn invalidate_pending(session: &mut Session, reason: &str) {
    let gap = session.listening.gap;
    let (taken_group, taken_queued) = {
        let automation = &mut session.listening.automation;
        automation.next_generation();
        automation.cancel_provisional();
        automation.provisional = None;
        (automation.group.take(), automation.queued.take())
    };
    if let Some(queued) = taken_queued {
        add_auto_review_draft(
            session,
            queued.spec.text.as_str(),
            SpeechDraftOrigin::FinalTurn,
            gap,
            HoldKind::QueuedContextChanged,
            reason.to_string(),
            Vec::new(),
            None,
            None,
            Some(queued.spec.route),
        );
    }
    if let Some(group) = taken_group {
        let text = group.full_text();
        let live_present = session
            .listening
            .live_turn
            .as_ref()
            .map(|live| {
                group
                    .turns
                    .last()
                    .map(|turn| {
                        !turn.finalized
                            && turn.turn_index == live.turn_index
                            && turn.connection_generation == live.connection_generation
                    })
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if live_present {
            let mut finalized_parts: Vec<String> = Vec::new();
            for turn in group.turns.iter().filter(|turn| turn.finalized) {
                let trimmed = turn.text.trim();
                if !trimmed.is_empty() {
                    finalized_parts.push(trimmed.to_string());
                }
            }
            let text = finalized_parts.join(" ");
            if !text.is_empty() {
                let _ = add_auto_review_draft(
                    session,
                    text.as_str(),
                    SpeechDraftOrigin::FinalTurn,
                    gap,
                    HoldKind::ContextChanged,
                    reason.to_string(),
                    Vec::new(),
                    None,
                    None,
                    None,
                );
            }
            if let Some(live) = session.listening.live_turn.as_mut() {
                live.automation_eligible = false;
            }
        } else if !text.trim().is_empty() {
            let _ = add_auto_review_draft(
                session,
                text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                HoldKind::ContextChanged,
                reason.to_string(),
                Vec::new(),
                None,
                None,
                None,
            );
            session.listening.live_turn = None;
        }
    }
    if let Some(live) = session.listening.live_turn.as_mut() {
        live.automation_eligible = false;
    }
    if let Some(reservation) = session.listening.automation.manual_reservation.as_mut() {
        if let Some(tx) = reservation.outcome_tx.take() {
            let _ = tx.send(ManualForceOutcome::Failed {
                reason: reason.to_string(),
                connection_generation: reservation.connection_generation,
                turn_index: reservation.turn_index,
            });
        }
    }
}

pub fn preserve_on_stop(
    session: &mut Session,
    origin: SpeechDraftOrigin,
    gap: bool,
    reason: &str,
) -> bool {
    let (reservation_text, had_group, taken_queued) = {
        let automation = &mut session.listening.automation;
        automation.next_generation();
        automation.cancel_provisional();
        automation.provisional = None;
        automation.auto_send = false;
        let reservation_text = automation.manual_reservation.take().map(|reservation| {
            if let Some(tx) = reservation.outcome_tx {
                let _ = tx.send(ManualForceOutcome::Failed {
                    reason: "Listening stopped before the turn ended. The visible speech was kept as a draft."
                        .to_string(),
                    connection_generation: reservation.connection_generation,
                    turn_index: reservation.turn_index,
                });
            }
            reservation.transcript_snapshot
        });
        (
            reservation_text,
            automation.group.take(),
            automation.queued.take(),
        )
    };
    let had_queued = taken_queued.is_some();
    if let Some(queued) = taken_queued {
        add_auto_review_draft(
            session,
            queued.spec.text.as_str(),
            origin,
            gap,
            if gap { HoldKind::Gap } else { HoldKind::Interrupted },
            reason.to_string(),
            Vec::new(),
            None,
            None,
            Some(queued.spec.route),
        );
    }
    let group_text = had_group.as_ref().map(|group| group.full_text()).unwrap_or_default();
    let live_text = session
        .listening
        .live_turn
        .as_ref()
        .map(|live| live.transcript.trim().to_string())
        .unwrap_or_default();
    let involved = had_group.is_some() || reservation_text.is_some() || had_queued;
    let mut text = if !group_text.trim().is_empty() {
        group_text
    } else if !live_text.is_empty() {
        live_text
    } else {
        reservation_text.unwrap_or_default()
    };
    if text.trim().is_empty() {
        session.listening.live_turn = None;
        return involved;
    }
    text = text.trim().to_string();
    if add_auto_review_draft(
        session,
        text.as_str(),
        origin,
        gap,
        if gap { HoldKind::Gap } else { HoldKind::Interrupted },
        reason.to_string(),
        Vec::new(),
        None,
        None,
        None,
    )
    .is_some()
    {
        // draft exists
    }
    session.listening.live_turn = None;
    session.listening.touch();
    involved
}

pub fn start_manual_reservation(
    session: &mut Session,
    base_revision: u64,
) -> Result<(u64, oneshot::Receiver<ManualForceOutcome>), String> {
    {
        let live = session
            .listening
            .live_turn
            .as_ref()
            .ok_or_else(|| "There is no live speech turn to send now.".to_string())?;
        if live.transcript.trim().is_empty() {
            return Err("There are no words yet to send now.".to_string());
        }
        if !session.listening.desired
            || session.listening.kind != ListeningStateKind::Listening
        {
            return Err("Listening must be active to use Send now.".to_string());
        }
        let _ = base_revision;
    }
    if session.listening.automation.manual_reservation.is_some() {
        return Err("A manual send is already waiting for this turn to end.".to_string());
    }
    let live = session
        .listening
        .live_turn
        .as_ref()
        .cloned()
        .ok_or_else(|| "There is no live speech turn to send now.".to_string())?;
    let gap = session.listening.gap;
    let (taken_group, taken_queued, generation, next_seq) = {
        let automation = &mut session.listening.automation;
        automation.next_generation();
        automation.next_reservation_seq = automation.next_reservation_seq.wrapping_add(1).max(1);
        automation.cancel_provisional();
        automation.provisional = None;
        let generation = automation.generation;
        let next_seq = automation.next_reservation_seq;
        (
            automation.group.take(),
            automation.queued.take(),
            generation,
            next_seq,
        )
    };
    if let Some(queued) = taken_queued {
        add_auto_review_draft(
            session,
            queued.spec.text.as_str(),
            SpeechDraftOrigin::FinalTurn,
            gap,
            HoldKind::QueuedContextChanged,
            "A queued automatic question was held when Send now was used. Review it separately."
                .to_string(),
            Vec::new(),
            None,
            None,
            Some(queued.spec.route),
        );
    }
    if let Some(group) = taken_group {
        let mut finalized_parts: Vec<String> = Vec::new();
        for turn in group.turns.iter().filter(|turn| turn.finalized) {
            let trimmed = turn.text.trim();
            if !trimmed.is_empty() {
                finalized_parts.push(trimmed.to_string());
            }
        }
        if !finalized_parts.is_empty() {
            let text = finalized_parts.join(" ");
            let _ = add_auto_review_draft(
                session,
                text.as_str(),
                SpeechDraftOrigin::FinalTurn,
                gap,
                HoldKind::Manual,
                "Earlier speech in this group was held when Send now was used. Review it separately."
                    .to_string(),
                Vec::new(),
                None,
                None,
                None,
            );
        }
    }
    let next_id = {
        let (tx, rx) = oneshot::channel();
        session.listening.automation.manual_reservation = Some(ManualReservation {
            id: next_seq,
            automation_generation: generation,
            connection_generation: live.connection_generation,
            turn_index: live.turn_index,
            base_revision,
            transcript_snapshot: live.transcript.clone(),
            outcome_tx: Some(tx),
            force_sent: false,
        });
        (next_seq, rx)
    };
    if let Some(live) = session.listening.live_turn.as_mut() {
        live.automation_eligible = false;
    }
    let sent = listening::send_force_end_signal(session);
    if let Some(reservation) = session.listening.automation.manual_reservation.as_mut() {
        if reservation.id == next_id {
            reservation.force_sent = sent;
        }
    }
    if !sent {
        if let Some(reservation) = session.listening.automation.manual_reservation.take() {
            if let Some(tx) = reservation.outcome_tx {
                let _ = tx.send(ManualForceOutcome::Failed {
                    reason: "The listening connection is not ready to force the turn end.".to_string(),
                    connection_generation: reservation.connection_generation,
                    turn_index: reservation.turn_index,
                });
            }
        }
        return Err("The listening connection is not ready to force the turn end.".to_string());
    }
    let _ = next_id;
    Ok((next_id, rx))
}

pub fn take_manual_reservation_for_final(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
    final_text: &str,
) -> bool {
    let matches = session
        .listening
        .automation
        .manual_reservation
        .as_ref()
        .map(|reservation| {
            reservation.connection_generation == connection_generation
                && reservation.turn_index == turn_index
        })
        .unwrap_or(false);
    if !matches {
        return false;
    }
    if let Some(mut reservation) = session.listening.automation.manual_reservation.take() {
        if let Some(tx) = reservation.outcome_tx.take() {
            let text = if final_text.trim().is_empty() {
                reservation.transcript_snapshot
            } else {
                final_text.to_string()
            };
            let _ = tx.send(ManualForceOutcome::Final(text));
        }
    }
    true
}

pub fn fail_reservation_on_resume(
    session: &mut Session,
    connection_generation: u64,
    turn_index: u64,
) -> bool {
    let matches = session
        .listening
        .automation
        .manual_reservation
        .as_ref()
        .map(|reservation| {
            reservation.connection_generation == connection_generation
                && reservation.turn_index == turn_index
        })
        .unwrap_or(false);
    if !matches {
        return false;
    }
    let Some(reservation) = session.listening.automation.manual_reservation.take() else {
        return false;
    };
    session
        .listening
        .committed_turns
        .insert((reservation.connection_generation, reservation.turn_index));
    session.listening.live_turn = None;
    if let Some(tx) = reservation.outcome_tx {
        let _ = tx.send(ManualForceOutcome::Failed {
            reason: "The turn resumed before Send now could finish. The visible speech was kept as a draft."
                .to_string(),
            connection_generation: reservation.connection_generation,
            turn_index: reservation.turn_index,
        });
    }
    let text = reservation.transcript_snapshot;
    add_auto_review_draft(
        session,
        text.as_str(),
        SpeechDraftOrigin::Interrupted,
        false,
        HoldKind::Manual,
        "The turn resumed before Send now could finish. The visible speech was kept as a draft."
            .to_string(),
        Vec::new(),
        None,
        None,
        None,
    );
    session.listening.touch();
    true
}

pub fn take_manual_reservation_failure(
    session: &mut Session,
    code: Option<&str>,
) -> bool {
    if code != Some("FORCE_END_TURN_NO_ACTIVE_TURN") {
        return false;
    }
    if let Some(mut reservation) = session.listening.automation.manual_reservation.take() {
        if let Some(tx) = reservation.outcome_tx.take() {
            let _ = tx.send(ManualForceOutcome::Failed {
                reason: "Deepgram reported no active turn to force-end. The visible speech was kept as a draft."
                    .to_string(),
                connection_generation: reservation.connection_generation,
                turn_index: reservation.turn_index,
            });
        }
        return true;
    }
    false
}

pub fn expire_manual_reservation(session: &mut Session, reservation_id: u64, reason: &str) -> Option<String> {
    let matches = session
        .listening
        .automation
        .manual_reservation
        .as_ref()
        .map(|reservation| reservation.id == reservation_id)
        .unwrap_or(false);
    if !matches {
        return None;
    }
    let reservation = session.listening.automation.manual_reservation.take()?;
    let live_text = session
        .listening
        .live_turn
        .as_ref()
        .filter(|live| {
            live.connection_generation == reservation.connection_generation
                && live.turn_index == reservation.turn_index
        })
        .map(|live| live.transcript.trim().to_string())
        .filter(|text| !text.is_empty());
    let text = live_text.unwrap_or(reservation.transcript_snapshot);
    session
        .listening
        .committed_turns
        .insert((reservation.connection_generation, reservation.turn_index));
    session.listening.live_turn = None;
    if let Some(tx) = reservation.outcome_tx {
        let _ = tx.send(ManualForceOutcome::Failed {
            reason: reason.to_string(),
            connection_generation: reservation.connection_generation,
            turn_index: reservation.turn_index,
        });
    }
    if text.trim().is_empty() {
        return None;
    }
    let draft_id = add_auto_review_draft(
        session,
        text.as_str(),
        SpeechDraftOrigin::Stopped,
        false,
        HoldKind::Manual,
        reason.to_string(),
        Vec::new(),
        None,
        None,
        None,
    );
    session.listening.touch();
    draft_id
}

pub fn on_new_turn_while_reserved(session: &mut Session, connection_generation: u64, turn_index: u64) {
    let matches = session
        .listening
        .automation
        .manual_reservation
        .as_ref()
        .map(|reservation| {
            reservation.connection_generation != connection_generation
                || reservation.turn_index != turn_index
        })
        .unwrap_or(false);
    if matches {
        if let Some(reservation) = session.listening.automation.manual_reservation.take() {
            if let Some(tx) = reservation.outcome_tx {
                let _ = tx.send(ManualForceOutcome::Failed {
                    reason: "A new turn started before the reserved turn ended. The visible speech was kept as a draft."
                        .to_string(),
                    connection_generation: reservation.connection_generation,
                    turn_index: reservation.turn_index,
                });
            }
        }
    }
}

pub fn detector_changed(session: &mut Session, reason: &str) {
    invalidate_pending(session, reason);
    let next = session.listening.automation.next_generation();
    let _ = next;
}

pub fn set_auto_send(session: &mut Session, enabled: bool) -> Result<(), String> {
    let automation = &mut session.listening.automation;
    if enabled {
        if session.listening.manual_mode {
            return Err("Auto-send is unavailable in a manual chat session.".to_string());
        }
        if !session.listening.deepgram_configured {
            return Err("Save a Deepgram key before using Auto-send.".to_string());
        }
        if session.listening.selected_source_id.is_none() {
            return Err("Choose an active audio source before enabling Auto-send.".to_string());
        }
        if !session.listening.desired
            || !matches!(
                session.listening.kind,
                ListeningStateKind::Starting
                    | ListeningStateKind::Listening
                    | ListeningStateKind::Reconnecting
            )
        {
            return Err("Start listening before enabling Auto-send.".to_string());
        }
        if automation.auto_send {
            return Ok(());
        }
        automation.next_generation();
        automation.auto_send = true;
        automation.cancel_provisional();
        automation.provisional = None;
        automation.group = None;
        if let Some(live) = session.listening.live_turn.as_mut() {
            live.automation_eligible = false;
        }
        bump_revision(session);
        Ok(())
    } else {
        if !automation.auto_send {
            return Ok(());
        }
        invalidate_pending(
            session,
            "Auto-send was turned off before this speech could be sent. Review, edit, or send manually.",
        );
        session.listening.automation.auto_send = false;
        session.listening.touch();
        bump_revision(session);
        Ok(())
    }
}

pub fn source_or_listening_changed(session: &mut Session) {
    session.listening.automation.auto_send = false;
    invalidate_pending(
        session,
        "Listening or the audio source changed before this speech could be sent. Review, edit, or send manually.",
    );
    session.listening.touch();
    bump_revision(session);
}

pub fn ensure_automation_snapshot_ready(_session: &Session) {}

pub fn build_automation_effects_noop() -> Vec<AutomationEffect> {
    Vec::new()
}
