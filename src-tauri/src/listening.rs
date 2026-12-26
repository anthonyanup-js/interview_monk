use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;
use tokio::time::{sleep, Duration, Instant};
use zeroize::Zeroizing;

use crate::audio::{
    self, AudioSourceSummary, CaptureControl, CaptureErrorKind, CaptureEvent, CaptureStartError,
};
use crate::automation::{self, AutomationSnapshot, AutomationState};
use crate::deepgram::{self, DeepgramFailure, FailureKind, TurnEvent, TurnInfo};
use crate::detection::{DetectorMode, DetectorSettings, HoldKind, QuestionReference};
use crate::glossary::{self, GlossarySuggestion};
use crate::interview::TranscriptionLanguageConfig;
use crate::metrics;
use crate::session::{
    self, bump_revision, lock_store, session_mut, Session, SessionSnapshot, MAX_QUESTION_BYTES,
};
use crate::state::AppState;
use crate::tray;
use crate::vault::{self, CredentialService};

const MAX_RECONNECT_RETRIES: usize = 4;
const PING_INTERVAL: Duration = Duration::from_secs(5);
const PONG_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListeningStateKind {
    Off,
    Starting,
    Listening,
    Reconnecting,
    Stopping,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechDraftOrigin {
    FinalTurn,
    Stopped,
    Interrupted,
    Gap,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DraftTiming {
    pub finalized_ms: Option<u64>,
    pub last_word_end_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechDraft {
    pub id: String,
    pub text: String,
    pub origin: SpeechDraftOrigin,
    pub edited: bool,
    pub held: bool,
    pub gap: bool,
    pub suggestions: Vec<GlossarySuggestion>,
    pub held_reason: Option<String>,
    pub hold_kind: Option<HoldKind>,
    pub auto_generated: bool,
    pub reference_candidates: Vec<QuestionReference>,
    pub merge_target_question_id: Option<String>,
    pub merge_preview: Option<String>,
    pub detected_route: Option<String>,
    #[serde(skip)]
    pub(crate) timing: DraftTiming,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSpeechTurn {
    pub connection_generation: u64,
    pub turn_index: u64,
    pub event: String,
    pub transcript: String,
    #[serde(skip)]
    pub automation_eligible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListeningErrorCode {
    MissingKey,
    VaultError,
    BadCredentials,
    MissingAccess,
    PaymentRequired,
    RateLimited,
    Rejected,
    Network,
    ConnectionTimeout,
    ProviderUnavailable,
    InvalidResponse,
    RetryExhausted,
    CaptureFailed,
    PermissionDenied,
    Unsupported,
    SourceUnavailable,
    SourceChanged,
    Internal,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningErrorInfo {
    pub code: ListeningErrorCode,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningSnapshot {
    pub state: ListeningStateKind,
    pub desired: bool,
    pub sequence: u64,
    pub connection_generation: u64,
    pub audio_level: f32,
    pub source: Option<AudioSourceSummary>,
    pub selected_source_id: Option<String>,
    pub error: Option<ListeningErrorInfo>,
    pub gap: bool,
    pub deepgram_configured: bool,
    pub manual_mode: bool,
    pub live_turn: Option<LiveSpeechTurn>,
    pub drafts: Vec<SpeechDraft>,
    pub automation: AutomationSnapshot,
}

impl ListeningSnapshot {
    pub fn active_for_stop(&self) -> bool {
        self.desired
            || matches!(
                self.state,
                ListeningStateKind::Starting
                    | ListeningStateKind::Listening
                    | ListeningStateKind::Reconnecting
                    | ListeningStateKind::Stopping
            )
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningChangedPayload {
    pub session_id: u64,
    pub session_revision: u64,
    pub listening: ListeningSnapshot,
}

pub struct ListeningRuntime {
    pub session_id: u64,
    pub generation: u64,
    pub cancel_tx: watch::Sender<bool>,
    pub audio_gate: Arc<AtomicBool>,
    pub capture_control: Mutex<Option<Arc<CaptureControl>>>,
    pub force_end_tx: tokio::sync::mpsc::UnboundedSender<u64>,
}

impl ListeningRuntime {
    pub fn cancel(&self) {
        let _ = self.cancel_tx.send(true);
    }

    pub fn subscribe_cancel(&self) -> watch::Receiver<bool> {
        self.cancel_tx.subscribe()
    }

    pub fn set_capture(&self, control: Option<Arc<CaptureControl>>) {
        let mut guard = self
            .capture_control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = control;
    }

    pub fn take_capture(&self) -> Option<Arc<CaptureControl>> {
        let mut guard = self
            .capture_control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    }
}

pub struct ListeningState {
    pub kind: ListeningStateKind,
    pub desired: bool,
    pub sequence: u64,
    pub generation: u64,
    pub connection_generation: u64,
    pub audio_level: f32,
    pub selected_source_id: Option<String>,
    pub selected_source: Option<AudioSourceSummary>,
    pub error: Option<ListeningErrorInfo>,
    pub gap: bool,
    pub deepgram_configured: bool,
    pub manual_mode: bool,
    pub gemini_key_configured: bool,
    pub detector: DetectorSettings,
    pub automation: AutomationState,
    pub live_turn: Option<LiveSpeechTurn>,
    pub drafts: Vec<SpeechDraft>,
    pub next_draft_seq: u64,
    pub last_sequence_id: Option<u64>,
    joining_connection: Option<u64>,
    last_final: Option<(f64, String)>,
    pub committed_turns: HashSet<(u64, u64)>,
    pub runtime: Option<Arc<ListeningRuntime>>,
}

impl ListeningState {
    pub fn new(
        deepgram_configured: bool,
        manual_mode: bool,
        gemini_key_configured: bool,
        detector: DetectorSettings,
    ) -> Self {
        Self {
            kind: ListeningStateKind::Off,
            desired: false,
            sequence: 0,
            generation: 0,
            connection_generation: 0,
            audio_level: 0.0,
            selected_source_id: None,
            selected_source: None,
            error: None,
            gap: false,
            deepgram_configured,
            manual_mode,
            gemini_key_configured,
            detector,
            automation: AutomationState::new(),
            live_turn: None,
            drafts: Vec::new(),
            next_draft_seq: 0,
            last_sequence_id: None,
            joining_connection: None,
            last_final: None,
            committed_turns: HashSet::new(),
            runtime: None,
        }
    }

    pub fn touch(&mut self) {
        let next = self.sequence.wrapping_add(1).max(1);
        self.sequence = next;
    }

    pub fn snapshot(&self) -> ListeningSnapshot {
        ListeningSnapshot {
            state: self.kind,
            desired: self.desired,
            sequence: self.sequence,
            connection_generation: self.connection_generation,
            audio_level: self.audio_level,
            source: self.selected_source.clone(),
            selected_source_id: self.selected_source_id.clone(),
            error: self.error.clone(),
            gap: self.gap,
            deepgram_configured: self.deepgram_configured,
            manual_mode: self.manual_mode,
            live_turn: self.live_turn.clone(),
            drafts: self.drafts.clone(),
            automation: automation::snapshot(self),
        }
    }

    pub fn active_for_stop(&self) -> bool {
        self.desired
            || matches!(
                self.kind,
                ListeningStateKind::Starting
                    | ListeningStateKind::Listening
                    | ListeningStateKind::Reconnecting
                    | ListeningStateKind::Stopping
            )
    }

    pub fn memory_bytes(&self) -> usize {
        let mut total = 0usize;
        if let Some(live) = &self.live_turn {
            total = total.saturating_add(live.transcript.len());
        }
        for draft in &self.drafts {
            total = total.saturating_add(draft.text.len());
            if let Some(reason) = &draft.held_reason {
                total = total.saturating_add(reason.len());
            }
            for reference in &draft.reference_candidates {
                total = total.saturating_add(reference.id.len());
                total = total.saturating_add(reference.preview.len());
            }
            if let Some(preview) = &draft.merge_preview {
                total = total.saturating_add(preview.len());
            }
            for suggestion in &draft.suggestions {
                total = total.saturating_add(suggestion.heard.len());
                total = total.saturating_add(suggestion.reason.len());
                for alternative in &suggestion.alternatives {
                    total = total.saturating_add(alternative.len());
                }
            }
        }
        if let Some(queued) = &self.automation.queued {
            total = total.saturating_add(queued.spec.text.len());
            total = total.saturating_add(queued.preview.len());
            total = total.saturating_add(queued.reason.len());
        }
        if let Some(group) = &self.automation.group {
            for turn in &group.turns {
                total = total.saturating_add(turn.text.len());
            }
        }
        total
    }
}

pub(crate) fn emit_listening(app: &AppHandle, payload: ListeningChangedPayload) {
    let active = payload.listening.active_for_stop();
    tray::set_stop_listening_enabled(app, active);
    let _ = app.emit("listening-changed", payload);
}

pub(crate) fn emit_session_listening(app: &AppHandle, session_id: u64) {
    let payload = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        match store.active.as_mut() {
            Some(session) if session.id == session_id => {
                session.listening.touch();
                Some(build_payload(session))
            }
            _ => None,
        }
    };
    if let Some(payload) = payload {
        emit_listening(app, payload);
    }
}

pub(crate) fn send_force_end_signal(session: &Session) -> bool {
    let Some(reservation) = session.listening.automation.manual_reservation.as_ref() else {
        return false;
    };
    match &session.listening.runtime {
        Some(runtime) => runtime.force_end_tx.send(reservation.id).is_ok(),
        None => false,
    }
}

pub(crate) fn build_payload(session: &Session) -> ListeningChangedPayload {
    ListeningChangedPayload {
        session_id: session.id,
        session_revision: session.revision,
        listening: session.listening.snapshot(),
    }
}

pub(crate) fn add_draft_full(
    session: &mut Session,
    text: &str,
    origin: SpeechDraftOrigin,
    held: bool,
    gap: bool,
    auto_generated: bool,
    held_reason: Option<String>,
    hold_kind: Option<HoldKind>,
    reference_candidates: Vec<QuestionReference>,
    merge_target_question_id: Option<String>,
    merge_preview: Option<String>,
    detected_route: Option<String>,
) -> Option<String> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    if session::compute_memory_usage(session)
        .used_bytes
        .saturating_add(cleaned.len())
        > session::SESSION_MEMORY_LIMIT_BYTES
    {
        return None;
    }
    let next = session.listening.next_draft_seq.wrapping_add(1).max(1);
    session.listening.next_draft_seq = next;
    let draft_id = format!("S{next}");
    let suggestions = if matches!(detected_route.as_deref(), Some("final_transcript" | "joining")) {
        Vec::new()
    } else {
        glossary::suggestions_for(cleaned, &session.glossary)
    };
    session.listening.drafts.push(SpeechDraft {
        id: draft_id.clone(),
        text: cleaned.to_string(),
        origin,
        edited: false,
        held,
        gap,
        suggestions,
        held_reason,
        hold_kind,
        auto_generated,
        reference_candidates,
        merge_target_question_id,
        merge_preview,
        detected_route,
        timing: DraftTiming::default(),
    });
    Some(draft_id)
}

pub(crate) fn draft_timing(session: &Session, draft_id: &str) -> DraftTiming {
    session
        .listening
        .drafts
        .iter()
        .find(|draft| draft.id == draft_id)
        .map(|draft| draft.timing)
        .unwrap_or_default()
}

fn add_draft(
    session: &mut Session,
    text: &str,
    origin: SpeechDraftOrigin,
    held: bool,
    gap: bool,
) -> Option<String> {
    add_draft_full(
        session,
        text,
        origin,
        held,
        gap,
        false,
        None,
        None,
        Vec::new(),
        None,
        None,
        None,
    )
}

fn hold_live_turn(
    session: &mut Session,
    origin: SpeechDraftOrigin,
    held: bool,
    gap: bool,
) -> Option<String> {
    let transcript = session.listening.live_turn.as_ref()?.transcript.clone();
    if transcript.trim().is_empty() {
        session.listening.live_turn = None;
        return None;
    }
    let draft_id = add_draft(session, transcript.as_str(), origin, held, gap)?;
    session.listening.live_turn = None;
    Some(draft_id)
}

fn refresh_draft_suggestions(session: &mut Session, draft_index: usize) {
    let text = session.listening.drafts[draft_index].text.clone();
    let suggestions = glossary::suggestions_for(text.as_str(), &session.glossary);
    session.listening.drafts[draft_index].suggestions = suggestions;
}

// Delay only high-confidence unfinished English clauses. Other languages
// and complete turns retain immediate dispatch.
fn unfinished_clause(text: &str) -> bool {
    let text = text.trim().to_lowercase();
    if text.ends_with(['?', '!']) { return false; }
    let clean = text.trim_end_matches(['.', ',', '…']);
    text.ends_with("...") || text.ends_with('…')
        || matches!(clean, "can you explain" | "could you explain" | "tell me about" | "what is" | "how would you")
        || matches!(clean.split_whitespace().last(), Some("between" | "versus" | "and" | "or" | "the" | "whether" | "because"))
}

fn join_fragment(first: &str, next: &str) -> String {
    let prefix = first.trim_end_matches(['.', '…', ' ']);
    let next = next.trim();
    if next.to_lowercase().starts_with(&format!("{} ", prefix.to_lowercase())) {
        return next.to_owned();
    }
    format!("{prefix} {next}")
}

fn release_fragment(app: AppHandle, session_id: u64, id: String, original: String) {
    tauri::async_runtime::spawn(async move {
        // A new live turn may have begun but not yet finalized. Bound the wait.
        for tick in 0..=24 {
            tokio::time::sleep(Duration::from_millis(if tick == 0 { 550 } else { 250 })).await;
            {
                let state = app.state::<AppState>();
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut().filter(|s| s.id == session_id) else { return };
                let listening = &mut session.listening;
                let Some(draft) = listening.drafts.iter_mut().find(|d| d.id == id
                    && d.text == original && d.detected_route.as_deref() == Some("joining")) else { return };
                if tick < 24 && listening.live_turn.is_some() && listening.desired { continue; }
                draft.detected_route = Some("final_transcript".into());
                listening.touch();
                bump_revision(session);
            }
            emit_session_listening(&app, session_id);
            automation::dispatch_transcripts(&app, session_id);
            return;
        }
    });
}

#[cfg(test)]
mod fragment_tests {
    use super::*;
    #[test]
    fn complete_turns_are_immediate() {
        for text in ["hello", "What is SQL?", "Explain a queue", "What is AND?"] {
            assert!(!unfinished_clause(text));
        }
    }
    #[test]
    fn joins_fragments_and_cumulative_finals() {
        let mut q = "Can you explain...".to_string();
        for part in ["the difference between.", "SQL and NoSQL?"] {
            assert!(unfinished_clause(&q));
            q = join_fragment(&q, part);
        }
        assert_eq!(q, "Can you explain the difference between SQL and NoSQL?");
        assert!(!unfinished_clause(&q));
        assert_eq!(join_fragment("What is", "What is SQL?"), "What is SQL?");
    }
}

pub fn handle_turn_info(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    connection_generation: u64,
    turn: TurnInfo,
) {
    let finalized = turn.event == TurnEvent::EndOfTurn;
    let payload = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id
            || session.listening.generation != generation
            || session.listening.connection_generation != connection_generation
            || !session.listening.desired
            || session.listening.kind != ListeningStateKind::Listening
        {
            return;
        }
        if let Some(sequence_id) = turn.sequence_id {
            if let Some(previous) = session.listening.last_sequence_id {
                if sequence_id <= previous {
                    return;
                }
            }
            session.listening.last_sequence_id = Some(sequence_id);
        }
        if !finalized && session.listening.committed_turns.contains(&(connection_generation, turn.turn_index)) {
            return;
        }
        match turn.event {
            TurnEvent::EndOfTurn => {
                let key = (connection_generation, turn.turn_index);
                if session.listening.committed_turns.contains(&key) {
                    session.metrics.reliability.duplicate_answers = session
                        .metrics
                        .reliability
                        .duplicate_answers
                        .saturating_add(1);
                    return;
                }
                session.listening.committed_turns.insert(key);
                // Same audio under a different turn ID is a replay. A deliberate
                // repeat has a new end timestamp and must still be answered.
                if let Some(end) = turn.last_word_end_sec.filter(|t| *t > 0.0) {
                    let signature = (end, turn.transcript.trim().to_lowercase());
                    if session.listening.last_final.as_ref() == Some(&signature) {
                        session.listening.live_turn = None;
                        session.listening.touch();
                        let update = build_payload(session);
                        drop(store);
                        emit_listening(app, update);
                        return;
                    }
                    session.listening.last_final = Some(signature);
                }
                metrics::note_turn_info(
                    session,
                    connection_generation,
                    turn.turn_index,
                    turn.last_word_end_sec,
                    true,
                );
                let had_live = session.listening.live_turn.take();
                let mut interrupted = false;
                if had_live
                    .as_ref()
                    .map(|live| {
                        live.connection_generation != connection_generation
                            || live.turn_index != turn.turn_index
                    })
                    .unwrap_or(false)
                {
                    if let Some(live) = had_live.as_ref() {
                        if !live.transcript.trim().is_empty() {
                            add_draft(
                                session,
                                live.transcript.as_str(),
                                SpeechDraftOrigin::Interrupted,
                                true,
                                false,
                            );
                            interrupted = true;
                        }
                    }
                    session.listening.automation.cancel_provisional();
                    session.listening.automation.provisional = None;
                    session.listening.automation.group = None;
                }
                if interrupted {
                    bump_revision(session);
                }
                let reservation_claimed = automation::take_manual_reservation_for_final(
                    session,
                    connection_generation,
                    turn.turn_index,
                    turn.transcript.as_str(),
                );
                if reservation_claimed {
                    session.listening.touch();
                    build_payload(session)
                } else {
                    let auto_active = session.listening.automation.auto_send
                        && session.listening.desired
                        && session.listening.kind == ListeningStateKind::Listening;
                    if auto_active {
                        let text = turn.transcript.trim();
                        if !text.is_empty() {
                            let previous = session.listening.drafts.iter().rposition(|d|
                                session.listening.joining_connection == Some(connection_generation)
                                    && d.detected_route.as_deref() == Some("joining") && !d.held);
                            let merged = previous.map(|i| join_fragment(&session.listening.drafts[i].text, text));
                            let combined = merged.as_deref().unwrap_or(text);
                            let joining = unfinished_clause(combined);
                            let route = if joining { "joining" } else { "final_transcript" };
                            let created = add_draft_full(
                                session, combined, SpeechDraftOrigin::FinalTurn,
                                false, session.listening.gap, true, None, None, Vec::new(),
                                None, None, Some(route.into()),
                            );
                            if let Some(id) = created {
                                if let Some(i) = previous { session.listening.drafts.remove(i); }
                                let (finalized_ms, last_word_end_ms) = metrics::speech_timing_for_turn_keys(
                                    session, &[(connection_generation, turn.turn_index)],
                                );
                                if let Some(draft) = session.listening.drafts.last_mut() {
                                    draft.timing = DraftTiming { finalized_ms, last_word_end_ms };
                                }
                                if joining {
                                    session.listening.joining_connection = Some(connection_generation);
                                    release_fragment(app.clone(), session_id, id, combined.to_owned());
                                }
                            }
                        }
                    } else {
                        add_draft(session, turn.transcript.as_str(), SpeechDraftOrigin::FinalTurn, false, false);
                    }
                    bump_revision(session);
                    session.listening.touch();
                    build_payload(session)
                }
            }
            TurnEvent::Update
            | TurnEvent::StartOfTurn
            | TurnEvent::EagerEndOfTurn
            | TurnEvent::TurnResumed => {
                metrics::note_turn_info(
                    session,
                    connection_generation,
                    turn.turn_index,
                    turn.last_word_end_sec,
                    false,
                );
                let previous_key = session
                    .listening
                    .live_turn
                    .as_ref()
                    .map(|live| (live.connection_generation, live.turn_index));
                let replaced = previous_key
                    .map(|(live_connection, live_turn)| {
                        live_connection != connection_generation
                            || live_turn != turn.turn_index
                    })
                    .unwrap_or(false);
                if replaced {
                    automation::on_new_turn_while_reserved(
                        session,
                        connection_generation,
                        turn.turn_index,
                    );
                    if let Some(live) = session.listening.live_turn.take() {
                        if !live.transcript.trim().is_empty() {
                            add_draft(
                                session,
                                live.transcript.as_str(),
                                SpeechDraftOrigin::Interrupted,
                                true,
                                false,
                            );
                            bump_revision(session);
                        }
                    }
                    session.listening.automation.cancel_provisional();
                    session.listening.automation.provisional = None;
                    session.listening.automation.group = None;
                }
                // Final transcripts are dispatched directly. No external decision model is called.
                session.listening.live_turn = Some(LiveSpeechTurn {
                    connection_generation,
                    turn_index: turn.turn_index,
                    event: turn.event.as_str().to_string(),
                    transcript: turn.transcript.clone(),
                    automation_eligible: false,
                });
                if turn.event == TurnEvent::TurnResumed
                    && automation::fail_reservation_on_resume(session, connection_generation, turn.turn_index)
                {
                    bump_revision(session);
                }
                session.listening.touch();
                build_payload(session)
            }
        }
    };
    emit_listening(app, payload);
    if finalized {
        automation::dispatch_transcripts(app, session_id);
    }
}

fn begin_connection(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
) -> Option<u64> {
    let state = app.state::<AppState>();
    let mut store = lock_store(state.inner());
    let session = store.active.as_mut()?;
    if session.id != session_id
        || session.listening.generation != generation
        || !session.listening.desired
        || !matches!(
            session.listening.kind,
            ListeningStateKind::Starting | ListeningStateKind::Reconnecting
        )
    {
        return None;
    }
    let next = session
        .listening
        .connection_generation
        .wrapping_add(1)
        .max(1);
    session.listening.connection_generation = next;
    session.listening.committed_turns.clear();
    session.listening.last_final = None;
    session.listening.last_sequence_id = None;
    session.listening.live_turn = None;
    session.listening.audio_level = 0.0;
    session.listening.touch();
    Some(next)
}

fn mark_listening(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    connection_generation: u64,
) -> bool {
    let payload = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return false;
        };
        if session.id != session_id
            || session.listening.generation != generation
            || session.listening.connection_generation != connection_generation
            || !session.listening.desired
        {
            return false;
        }
        session.listening.kind = ListeningStateKind::Listening;
        session.listening.gap = false;
        session.listening.error = None;
        session.listening.audio_level = 0.0;
        metrics::note_listening_connection_started(session);
        session.listening.touch();
        build_payload(session)
    };
    emit_listening(app, payload);
    true
}

fn on_retry_scheduled(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    retire_connection: Option<u64>,
    code: ListeningErrorCode,
    message: String,
    retry_after_ms: Option<u64>,
) {
    let payload = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id
            || session.listening.generation != generation
            || !session.listening.desired
        {
            return;
        }
        if let Some(retired) = retire_connection {
            if session.listening.connection_generation != retired {
                return;
            }
            session.listening.connection_generation = session
                .listening
                .connection_generation
                .wrapping_add(1)
                .max(1);
            session.listening.gap = true;
            let preserve_reason = "An audio gap interrupted this speech. Review, edit, or send it manually.";
            let resume_auto_send = session.listening.automation.auto_send;
            let involved = automation::preserve_on_stop(
                session,
                SpeechDraftOrigin::Gap,
                true,
                preserve_reason,
            );
            session.listening.automation.auto_send = resume_auto_send;
            if !involved {
                let held = hold_live_turn(session, SpeechDraftOrigin::Gap, true, true);
                if held.is_some() {
                    bump_revision(session);
                }
            }
        }
        metrics::note_listening_connection_ended(session);
        session.listening.kind = ListeningStateKind::Reconnecting;
        session.listening.audio_level = 0.0;
        session.listening.error = Some(ListeningErrorInfo {
            code,
            message,
            retryable: true,
            retry_after_ms,
        });
        session.listening.touch();
        build_payload(session)
    };
    emit_listening(app, payload);
}

fn finish_unavailable(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    code: ListeningErrorCode,
    message: String,
    retryable: bool,
) {
    finish_with_state(
        app,
        session_id,
        generation,
        ListeningStateKind::Unavailable,
        Some(ListeningErrorInfo {
            code,
            message,
            retryable,
            retry_after_ms: None,
        }),
        SpeechDraftOrigin::Interrupted,
    );
}

fn finish_retry_exhausted(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
) {
    finish_with_state(
        app,
        session_id,
        generation,
        ListeningStateKind::Off,
        Some(ListeningErrorInfo {
            code: ListeningErrorCode::RetryExhausted,
            message: "Listening could not reconnect after several attempts. Check the network and audio source, then press Retry listening.".to_string(),
            retryable: true,
            retry_after_ms: None,
        }),
        SpeechDraftOrigin::Interrupted,
    );
}

fn finish_with_state(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    kind: ListeningStateKind,
    error: Option<ListeningErrorInfo>,
    draft_origin: SpeechDraftOrigin,
) {
    let payload = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id || session.listening.generation != generation {
            return;
        }
        let was_gap = session.listening.gap;
        let preserve_reason = "Listening ended before this speech could be sent. Review, edit, or send it manually.";
        let involved = automation::preserve_on_stop(
            session,
            draft_origin,
            was_gap,
            preserve_reason,
        );
        if !involved {
            let held = hold_live_turn(session, draft_origin, true, was_gap);
            if held.is_some() {
                bump_revision(session);
            }
        }
        let clear_source = error
            .as_ref()
            .map(|entry| {
                matches!(
                    entry.code,
                    ListeningErrorCode::SourceChanged | ListeningErrorCode::SourceUnavailable
                )
            })
            .unwrap_or(false);
        if clear_source {
            session.listening.selected_source_id = None;
            session.listening.selected_source = None;
        }
        metrics::note_listening_connection_ended(session);
        session.listening.runtime = None;
        session.listening.kind = kind;
        session.listening.desired = false;
        session.listening.audio_level = 0.0;
        session.listening.error = error;
        session.listening.touch();
        build_payload(session)
    };
    emit_listening(app, payload);
}

fn failure_to_error(failure: &DeepgramFailure) -> (ListeningErrorCode, String, bool, Option<u64>) {
    match failure.kind {
        FailureKind::BadCredentials => (
            ListeningErrorCode::BadCredentials,
            "Deepgram rejected the saved key. End the session and check the saved Deepgram key.".to_string(),
            false,
            None,
        ),
        FailureKind::MissingAccess => (
            ListeningErrorCode::MissingAccess,
            "Deepgram did not allow access to live transcription with this key.".to_string(),
            false,
            None,
        ),
        FailureKind::PaymentRequired => (
            ListeningErrorCode::PaymentRequired,
            "Deepgram reported a billing or quota problem for this account.".to_string(),
            false,
            None,
        ),
        FailureKind::RateLimited => (
            ListeningErrorCode::RateLimited,
            "Deepgram is rate limiting the listening connection. Wait before retrying.".to_string(),
            true,
            failure.retry_after_ms,
        ),
        FailureKind::Rejected => (
            ListeningErrorCode::Rejected,
            "Deepgram rejected the listening configuration. Check the language selection and saved key.".to_string(),
            false,
            None,
        ),
        FailureKind::Network => (
            ListeningErrorCode::Network,
            "The Deepgram connection was lost or could not be reached.".to_string(),
            true,
            failure.retry_after_ms,
        ),
        FailureKind::Timeout => (
            ListeningErrorCode::ConnectionTimeout,
            "Deepgram did not respond within 5 seconds.".to_string(),
            true,
            failure.retry_after_ms,
        ),
        FailureKind::ProviderUnavailable => (
            ListeningErrorCode::ProviderUnavailable,
            "Deepgram is temporarily unavailable for live transcription.".to_string(),
            true,
            failure.retry_after_ms,
        ),
        FailureKind::InvalidResponse => (
            ListeningErrorCode::InvalidResponse,
            "Deepgram returned an invalid response for live transcription.".to_string(),
            false,
            None,
        ),
        FailureKind::Internal => (
            ListeningErrorCode::Internal,
            "The listening connection could not be created.".to_string(),
            false,
            None,
        ),
    }
}

fn retry_delay_ms(attempt: usize, server_guidance: Option<u64>) -> u64 {
    let base = match attempt {
        0 | 1 => 500,
        2 => 1_000,
        3 => 2_000,
        _ => 4_000,
    };
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as u64 % 200)
        .unwrap_or(0);
    let backoff = base + jitter;
    match server_guidance {
        Some(guidance) if guidance > backoff => guidance,
        _ => backoff,
    }
}

struct ListeningConfig {
    session_id: u64,
    generation: u64,
    source_id: String,
    app_id: String,
    profile_key: String,
    language: TranscriptionLanguageConfig,
}

pub fn start_listening(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
) -> Result<ListeningSnapshot, String> {
    let (runtime, cancel_rx, payload, config, force_end_rx, snapshot) = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, None)?;
        if session.listening.manual_mode {
            return Err("Listening is unavailable in a manual chat session.".to_string());
        }
        if !session.listening.deepgram_configured {
            return Err("Save a Deepgram key before starting listening.".to_string());
        }
        if session.listening.active_for_stop() && session.listening.desired {
            return Ok(session.listening.snapshot());
        }
        if session.listening.kind == ListeningStateKind::Stopping {
            return Err("Wait for the previous audio source to finish stopping.".to_string());
        }
        if session.listening.runtime.is_some() {
            return Err("Wait for the previous listening task to finish.".to_string());
        }
        let source_id = session
            .listening
            .selected_source_id
            .clone()
            .ok_or_else(|| "Choose a call app or output device before starting listening.".to_string())?;
        let generation = session.listening.generation.wrapping_add(1).max(1);
        session.listening.generation = generation;
        session.listening.desired = true;
        session.listening.kind = ListeningStateKind::Starting;
        session.listening.audio_level = 0.0;
        session.listening.error = None;
        session.listening.gap = false;
        session.listening.live_turn = None;
        session.listening.last_sequence_id = None;
        automation::invalidate_pending(
            session,
            "Listening restarted before this speech could be sent. Review, edit, or send manually.",
        );
        session.listening.automation.auto_send = true;
        session.listening.touch();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (force_end_tx, force_end_rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
        let runtime = Arc::new(ListeningRuntime {
            session_id,
            generation,
            cancel_tx,
            audio_gate: Arc::new(AtomicBool::new(true)),
            capture_control: Mutex::new(None),
            force_end_tx,
        });
        session.listening.runtime = Some(runtime.clone());
        let payload = build_payload(session);
        let snapshot = payload.listening.clone();
        let config = ListeningConfig {
            session_id,
            generation,
            source_id,
            app_id: state.app_id.clone(),
            profile_key: session.profile_key.clone(),
            language: session.transcription_language.clone(),
        };
        (runtime, cancel_rx, payload, config, force_end_rx, snapshot)
    };
    emit_listening(app, payload);
    let app_for_task = app.clone();
    tauri::async_runtime::spawn(async move {
        run_listening_task(app_for_task, runtime, cancel_rx, force_end_rx, config).await;
    });
    Ok(snapshot)
}

async fn stop_capture_joiner(control: Option<Arc<CaptureControl>>) {
    if let Some(control) = control {
        let _ = tauri::async_runtime::spawn_blocking(move || control.stop_and_join()).await;
    }
}

pub async fn stop_listening_core(
    app: &AppHandle,
    session_id: Option<u64>,
) -> Result<Option<ListeningSnapshot>, String> {
    enum StopStart {
        AlreadyInactive(ListeningSnapshot),
        Stopping {
            session_id: u64,
            next_generation: u64,
            runtime: Option<Arc<ListeningRuntime>>,
            payload: ListeningChangedPayload,
        },
    }
    let start = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return Ok(None);
        };
        if let Some(expected) = session_id {
            if session.id != expected {
                return Err("The session changed before listening could be stopped.".to_string());
            }
        }
        let target_id = session.id;
        if session.listening.kind == ListeningStateKind::Stopping {
            StopStart::AlreadyInactive(session.listening.snapshot())
        } else if !session.listening.active_for_stop() && session.listening.runtime.is_none() {
            StopStart::AlreadyInactive(session.listening.snapshot())
        } else if !session.listening.desired && session.listening.kind == ListeningStateKind::Off {
            StopStart::AlreadyInactive(session.listening.snapshot())
        } else {
            let next_generation = session.listening.generation.wrapping_add(1).max(1);
            session.listening.generation = next_generation;
            session.listening.desired = false;
            session.listening.kind = ListeningStateKind::Stopping;
            session.listening.connection_generation = session
                .listening
                .connection_generation
                .wrapping_add(1)
                .max(1);
            session.listening.audio_level = 0.0;
            session.listening.error = None;
            metrics::note_listening_connection_ended(session);
            let runtime = session.listening.runtime.take();
            if let Some(runtime) = runtime.as_ref() {
                runtime.audio_gate.store(false, Ordering::SeqCst);
                runtime.cancel();
            }
            let stop_reason =
                "Listening stopped before automatic dispatch. Review, edit, or send manually.";
            let involved = automation::preserve_on_stop(
                session,
                SpeechDraftOrigin::Stopped,
                false,
                stop_reason,
            );
            if !involved {
                let held = hold_live_turn(session, SpeechDraftOrigin::Stopped, false, false);
                if held.is_some() {
                    bump_revision(session);
                }
            }
            session.listening.touch();
            let payload = build_payload(session);
            StopStart::Stopping {
                session_id: target_id,
                next_generation,
                runtime,
                payload,
            }
        }
    };
    match start {
        StopStart::AlreadyInactive(snapshot) => Ok(Some(snapshot)),
        StopStart::Stopping {
            session_id,
            next_generation,
            runtime,
            payload,
        } => {
            emit_listening(app, payload);
            let control = runtime
                .as_ref()
                .and_then(|runtime| runtime.take_capture());
            stop_capture_joiner(control).await;
            let final_payload = {
                let state = app.state::<AppState>();
                let mut store = lock_store(state.inner());
                let Some(session) = store.active.as_mut() else {
                    return Ok(None);
                };
                if session.id != session_id || session.listening.generation != next_generation
                {
                    return Ok(Some(session.listening.snapshot()));
                }
                session.listening.kind = ListeningStateKind::Off;
                session.listening.runtime = None;
                session.listening.audio_level = 0.0;
                session.listening.touch();
                build_payload(session)
            };
            let snapshot = final_payload.listening.clone();
            emit_listening(app, final_payload);
            Ok(Some(snapshot))
        }
    }
}

pub fn shutdown_runtime(runtime: Option<Arc<ListeningRuntime>>) {
    if let Some(runtime) = runtime {
        runtime.audio_gate.store(false, Ordering::SeqCst);
        runtime.cancel();
        if let Some(control) = runtime.take_capture() {
            control.stop_and_join();
        }
    }
}

pub fn active_session_id(app: &AppHandle) -> Option<u64> {
    let state = app.state::<AppState>();
    let store = lock_store(state.inner());
    store.active.as_ref().map(|session| session.id)
}

pub fn request_stop_from_tray(app: &AppHandle) {
    let Some(session_id) = active_session_id(app) else {
        return;
    };
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = stop_listening_core(&app_clone, Some(session_id)).await;
    });
}

pub async fn select_listening_source(
    app: &AppHandle,
    session_id: u64,
    source_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    {
        let state = app.state::<AppState>();
        let store = lock_store(state.inner());
        let session = store
            .active
            .as_ref()
            .ok_or_else(|| "No active session.".to_string())?;
        if session.id != session_id {
            return Err("The session changed before the source could be selected.".to_string());
        }
        if session.revision != base_revision {
            return Err(
                "The session changed. Review the latest state and try again.".to_string(),
            );
        }
        if session.listening.active_for_stop() {
            return Err("Stop listening before changing the audio source.".to_string());
        }
    }
    let source_id_for_lookup = source_id.clone();
    let resolved = tauri::async_runtime::spawn_blocking(move || {
        audio::resolve_source(source_id_for_lookup.as_str())
    })
    .await
    .map_err(|_| "The audio source could not be checked.".to_string())?
    .map_err(|error| error.message)?;
    let (payload, snapshot) = {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let session = session_mut(&mut store, session_id, Some(base_revision))?;
        if session.listening.active_for_stop() {
            return Err("Stop listening before changing the audio source.".to_string());
        }
        session.listening.selected_source_id = Some(source_id);
        session.listening.selected_source = Some(resolved.summary.clone());
        if session.listening.kind == ListeningStateKind::Unavailable {
            session.listening.kind = ListeningStateKind::Off;
            session.listening.error = None;
        }
        session.listening.automation.auto_send = false;
        automation::invalidate_pending(
            session,
            "The audio source changed before this speech could be sent. Review, edit, or send manually.",
        );
        bump_revision(session);
        session.listening.touch();
        let snapshot = session::snapshot_of(session);
        (build_payload(session), snapshot)
    };
    emit_listening(app, payload);
    Ok(snapshot)
}

pub fn set_session_auto_send(
    state: &AppState,
    session_id: u64,
    enabled: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    automation::set_auto_send(session, enabled)?;
    session.listening.touch();
    Ok(session::snapshot_of(session))
}

pub fn set_session_detector(
    state: &AppState,
    session_id: u64,
    settings: DetectorSettings,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let normalized = settings.normalize()?;
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if session.listening.detector == normalized {
        return Ok(session::snapshot_of(session));
    }
    if normalized.google_opt_in
        && session.provider == crate::catalog::AnswerProvider::Gemini
        && !session.listening.gemini_key_configured
    {
        return Err(
            "Save a Gemini key in setup before using Gemini Decisions.".to_string(),
        );
    }
    session.listening.detector = normalized;
    automation::invalidate_pending(
        session,
        "Detection settings changed before this speech could be sent. Fresh speech is required; review held drafts manually.",
    );
    session.listening.touch();
    bump_revision(session);
    Ok(session::snapshot_of(session))
}

pub fn edit_speech_draft(
    state: &AppState,
    session_id: u64,
    draft_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Enter draft text or discard the draft.".to_string());
    }
    if trimmed.len() > MAX_QUESTION_BYTES {
        return Err("Keep the speech draft within 32 KB; edit or discard it.".to_string());
    }
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let index = session
        .listening
        .drafts
        .iter()
        .position(|draft| draft.id == draft_id)
        .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
    let _ = index;
    automation::invalidate_pending(
        session,
        "Speech was edited before automatic dispatch. Review unsent speech before sending.",
    );
    let index = session
        .listening
        .drafts
        .iter()
        .position(|draft| draft.id == draft_id)
        .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
    session.metrics.reliability.corrections = session
        .metrics
        .reliability
        .corrections
        .saturating_add(1);
    session.listening.drafts[index].text = trimmed.to_string();
    session.listening.drafts[index].edited = true;
    session.listening.drafts[index].held_reason = Some(
        "Edited locally. Nothing is sent until you press Send.".to_string(),
    );
    session.listening.drafts[index].hold_kind = Some(HoldKind::Manual);
    refresh_draft_suggestions(session, index);
    bump_revision(session);
    session.listening.touch();
    Ok(session::snapshot_of(session))
}

pub fn prioritize_transcript(
    state: &AppState, session_id: u64, draft_id: String, base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let drafts = &mut session.listening.drafts;
    let index = drafts.iter().position(|d| d.id == draft_id && !d.held
        && d.detected_route.as_deref() == Some("final_transcript"))
        .ok_or_else(|| "That transcript is no longer waiting.".to_string())?;
    drafts[..=index].rotate_right(1);
    session.listening.touch();
    bump_revision(session);
    Ok(session::snapshot_of(session))
}

pub fn clear_speech_draft(
    state: &AppState,
    session_id: u64,
    draft_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let before = session.listening.drafts.len();
    session
        .listening
        .drafts
        .retain(|draft| draft.id != draft_id);
    if session.listening.drafts.len() == before {
        return Err("That speech draft is no longer available.".to_string());
    }
    automation::invalidate_pending(
        session,
        "Speech draft was discarded; pending automatic work was invalidated. Fresh speech is required.",
    );
    bump_revision(session);
    session.listening.touch();
    Ok(session::snapshot_of(session))
}

pub fn apply_speech_correction(
    state: &AppState,
    session_id: u64,
    draft_id: String,
    suggestion_id: String,
    replacement: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let index = session
        .listening
        .drafts
        .iter()
        .position(|draft| draft.id == draft_id)
        .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
    let current_text = session.listening.drafts[index].text.clone();
    let updated = glossary::apply_suggestion(
        current_text.as_str(),
        suggestion_id.as_str(),
        replacement.as_str(),
        &session.glossary,
    )?;
    if updated.len() > MAX_QUESTION_BYTES {
        return Err("Keep the speech draft within 32 KB; edit or discard it.".to_string());
    }
    automation::invalidate_pending(
        session,
        "Speech wording changed before automatic dispatch. Review unsent speech before sending.",
    );
    let index = session
        .listening
        .drafts
        .iter()
        .position(|draft| draft.id == draft_id)
        .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
    session.listening.drafts[index].text = updated;
    session.listening.drafts[index].edited = true;
    session.metrics.reliability.corrections = session
        .metrics
        .reliability
        .corrections
        .saturating_add(1);
    refresh_draft_suggestions(session, index);
    bump_revision(session);
    session.listening.touch();
    Ok(session::snapshot_of(session))
}

pub fn remove_draft_for_submission(
    session: &mut Session,
    draft_id: &str,
) -> Result<(), String> {
    let before = session.listening.drafts.len();
    session
        .listening
        .drafts
        .retain(|draft| draft.id != draft_id);
    if session.listening.drafts.len() == before {
        return Err("That speech draft is no longer available.".to_string());
    }
    session.listening.touch();
    Ok(())
}

pub fn draft_text(session: &Session, draft_id: &str) -> Option<String> {
    session
        .listening
        .drafts
        .iter()
        .find(|draft| draft.id == draft_id)
        .map(|draft| draft.text.clone())
}

fn map_capture_error(error: &CaptureStartError) -> (ListeningErrorCode, bool) {
    match error.kind {
        CaptureErrorKind::Unsupported => (ListeningErrorCode::Unsupported, false),
        CaptureErrorKind::PermissionDenied => (ListeningErrorCode::PermissionDenied, false),
        CaptureErrorKind::SourceUnavailable => (ListeningErrorCode::SourceUnavailable, false),
        CaptureErrorKind::Internal => (ListeningErrorCode::CaptureFailed, false),
    }
}

async fn close_socket_best_effort(
    writer: &mut SplitSink<deepgram::DeepgramSocket, tokio_tungstenite::tungstenite::Message>,
) {
    let _ = tokio::time::timeout(Duration::from_millis(400), async {
        let _ = writer.send(deepgram::close_stream_message()).await;
        let _ = writer.flush().await;
    })
    .await;
}

enum ConnectionEnd {
    Cancelled,
    SourceLost(String),
    CaptureFatal(String),
    Gap,
    Transient {
        code: ListeningErrorCode,
        message: String,
        retry_after_ms: Option<u64>,
    },
    ServerFatal(DeepgramFailure),
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    loop {
        if cancel_rx.changed().await.is_err() {
            return;
        }
        if *cancel_rx.borrow() {
            return;
        }
    }
}

fn handle_force_end_warning(
    app: &AppHandle,
    session_id: u64,
    generation: u64,
    code: Option<String>,
) {
    let mut failed = false;
    {
        let state = app.state::<AppState>();
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id || session.listening.generation != generation {
            return;
        }
        failed = automation::take_manual_reservation_failure(session, code.as_deref());
    }
    if failed {
        emit_session_listening(app, session_id);
    }
}

async fn run_listening_task(
    app: AppHandle,
    runtime: Arc<ListeningRuntime>,
    mut cancel_rx: watch::Receiver<bool>,
    mut force_end_rx: tokio::sync::mpsc::UnboundedReceiver<u64>,
    config: ListeningConfig,
) {
    let session_id = config.session_id;
    let generation = config.generation;
    let key_result = {
        let app_id = config.app_id.clone();
        let profile_key = config.profile_key.clone();
        tauri::async_runtime::spawn_blocking(move || {
            vault::read_secret(&app_id, &profile_key, CredentialService::Deepgram)
        })
        .await
    };
    let api_key: Zeroizing<String> = match key_result {
        Ok(Ok(Some(key))) => key,
        Ok(Ok(None)) => {
            finish_unavailable(
                &app,
                session_id,
                generation,
                ListeningErrorCode::MissingKey,
                "No Deepgram key is saved for this profile. End the session and add one.".to_string(),
                false,
            );
            return;
        }
        Ok(Err(_)) | Err(_) => {
            finish_unavailable(
                &app,
                session_id,
                generation,
                ListeningErrorCode::VaultError,
                "The saved Deepgram key could not be read from the credential vault.".to_string(),
                false,
            );
            return;
        }
    };
    let url = config.language.deepgram_url();
    let mut retry_index = 0usize;

    'outer: loop {
        if *cancel_rx.borrow() || !runtime.audio_gate.load(Ordering::SeqCst) {
            return;
        }
        let connect_result = {
            tokio::select! {
                biased;
                _ = wait_for_cancel(&mut cancel_rx) => {
                    return;
                }
                result = deepgram::connect(&url, &api_key) => result,
            }
        };
        let socket = match connect_result {
            Ok(socket) => socket,
            Err(failure) => {
                let (code, message, retryable, retry_after_ms) = failure_to_error(&failure);
                if !retryable {
                    finish_unavailable(&app, session_id, generation, code, message, false);
                    return;
                }
                retry_index += 1;
                if retry_index > MAX_RECONNECT_RETRIES {
                    finish_retry_exhausted(&app, session_id, generation);
                    return;
                }
                let delay = retry_delay_ms(retry_index, retry_after_ms);
                on_retry_scheduled(
                    &app,
                    session_id,
                    generation,
                    None,
                    code,
                    message,
                    Some(delay),
                );
                let cancelled = tokio::select! {
                    _ = sleep(Duration::from_millis(delay)) => false,
                    _ = wait_for_cancel(&mut cancel_rx) => true,
                };
                if cancelled || *cancel_rx.borrow() {
                    return;
                }
                continue 'outer;
            }
        };
        let source_id = config.source_id.clone();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            audio::resolve_source(source_id.as_str())
        })
        .await;
        let source = match resolved {
            Ok(Ok(source)) => source,
            Ok(Err(error)) => {
                let (code, retryable) = map_capture_error(&error);
                let message = if code == ListeningErrorCode::SourceUnavailable {
                    format!("{} Select an audio source and start listening again.", error.message)
                } else {
                    error.message
                };
                finish_unavailable(&app, session_id, generation, code, message, retryable);
                return;
            }
            Err(_) => {
                finish_unavailable(
                    &app,
                    session_id,
                    generation,
                    ListeningErrorCode::SourceUnavailable,
                    "The selected audio source could not be checked. Choose another source.".to_string(),
                    false,
                );
                return;
            }
        };

        let capture_result = tauri::async_runtime::spawn_blocking(move || audio::start_capture(source)).await;
        if *cancel_rx.borrow() || !runtime.audio_gate.load(Ordering::SeqCst) {
            if let Ok(Ok(capture)) = capture_result {
                runtime.take_capture();
                stop_capture_joiner(Some(capture.control.clone())).await;
            }
            let _ = socket;
            return;
        }
        let capture = match capture_result {
            Ok(Ok(capture)) => capture,
            Ok(Err(error)) => {
                let (code, retryable) = map_capture_error(&error);
                let message = error.message;
                finish_unavailable(&app, session_id, generation, code, message, retryable);
                return;
            }
            Err(_) => {
                finish_unavailable(
                    &app,
                    session_id,
                    generation,
                    ListeningErrorCode::CaptureFailed,
                    "The native audio capture worker could not start.".to_string(),
                    false,
                );
                return;
            }
        };
        runtime.set_capture(Some(capture.control.clone()));
        let Some(connection_generation) = begin_connection(&app, session_id, generation) else {
            runtime.take_capture();
            stop_capture_joiner(Some(capture.control.clone())).await;
            let _ = socket;
            return;
        };
        if !mark_listening(&app, session_id, generation, connection_generation) {
            runtime.take_capture();
            stop_capture_joiner(Some(capture.control.clone())).await;
            let _ = socket;
            return;
        }
        let listening_started_at = Instant::now();

        let (mut writer, mut reader) = socket.split();
        let mut ping_interval = tokio::time::interval(PING_INTERVAL);
        ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let _ = ping_interval.tick().await;
        let mut last_pong = Instant::now();
        let mut capture_events = capture.events;

        let end_reason = loop {
            if *cancel_rx.borrow() || !runtime.audio_gate.load(Ordering::SeqCst) {
                break ConnectionEnd::Cancelled;
            }
            tokio::select! {
                biased;
                _ = wait_for_cancel(&mut cancel_rx) => {
                    break ConnectionEnd::Cancelled;
                }
                Some(request_id) = force_end_rx.recv() => {
                    let sent = tokio::time::timeout(
                        Duration::from_secs(1),
                        writer.send(deepgram::force_end_turn_message()),
                    )
                    .await;
                    if !matches!(sent, Ok(Ok(()))) {
                        let _ = request_id;
                        break ConnectionEnd::Transient {
                            code: ListeningErrorCode::Network,
                            message: "The Deepgram connection was lost while forcing the turn end.".to_string(),
                            retry_after_ms: None,
                        };
                    }
                    let _ = request_id;
                }
                _ = ping_interval.tick() => {
                    if last_pong.elapsed() > PONG_TIMEOUT {
                        break ConnectionEnd::Transient {
                            code: ListeningErrorCode::Network,
                            message: "The Deepgram connection stopped responding.".to_string(),
                            retry_after_ms: None,
                        };
                    }
                    let ping_sent = tokio::time::timeout(
                        Duration::from_secs(2),
                        writer.send(tokio_tungstenite::tungstenite::Message::Ping(Vec::new().into())),
                    )
                    .await;
                    if !matches!(ping_sent, Ok(Ok(()))) {
                        break ConnectionEnd::Transient {
                            code: ListeningErrorCode::Network,
                            message: "The Deepgram connection was lost.".to_string(),
                            retry_after_ms: None,
                        };
                    }
                }
                event = capture_events.recv() => {
                    match event {
                        Some(CaptureEvent::Chunk { pcm, .. }) => {
                            if !runtime.audio_gate.load(Ordering::SeqCst) {
                                continue;
                            }
                            let audio_sent = tokio::time::timeout(
                                Duration::from_secs(2),
                                writer.send(tokio_tungstenite::tungstenite::Message::Binary(pcm.into())),
                            )
                            .await;
                            if !matches!(audio_sent, Ok(Ok(()))) {
                                break ConnectionEnd::Transient {
                                    code: ListeningErrorCode::Network,
                                    message: "The Deepgram connection was lost while sending audio.".to_string(),
                                    retry_after_ms: None,
                                };
                            }
                        }
                        Some(CaptureEvent::Gap) => {
                            break ConnectionEnd::Gap;
                        }
                        Some(CaptureEvent::SourceLost { message }) => {
                            break ConnectionEnd::SourceLost(message);
                        }
                        Some(CaptureEvent::Fatal { message }) => {
                            break ConnectionEnd::CaptureFatal(message);
                        }
                        None => {
                            break ConnectionEnd::Transient {
                                code: ListeningErrorCode::Network,
                                message: "Audio capture stopped unexpectedly.".to_string(),
                                retry_after_ms: None,
                            };
                        }
                    }
                }
                message = reader.next() => {
                    match message {
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => {
                            match deepgram::parse_server_message(text.as_str()) {
                                deepgram::ParsedServerMessage::Connected => {
                                    last_pong = Instant::now();
                                }
                                deepgram::ParsedServerMessage::Warning(code) => {
                                    if let Some(code_value) = code {
                                        handle_force_end_warning(
                                            &app,
                                            session_id,
                                            generation,
                                            Some(code_value),
                                        );
                                    }
                                }
                                deepgram::ParsedServerMessage::Ignore => {}
                                deepgram::ParsedServerMessage::TurnInfo(turn) => {
                                    handle_turn_info(
                                        &app,
                                        session_id,
                                        generation,
                                        connection_generation,
                                        turn,
                                    );
                                }
                                deepgram::ParsedServerMessage::Fatal(failure) => {
                                    break ConnectionEnd::ServerFatal(failure);
                                }
                            }
                        }
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(_))) => {}
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(_))) => {
                            last_pong = Instant::now();
                        }
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Pong(_))) => {
                            last_pong = Instant::now();
                        }
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) => {
                            break ConnectionEnd::Transient {
                                code: ListeningErrorCode::Network,
                                message: "The Deepgram connection closed unexpectedly.".to_string(),
                                retry_after_ms: None,
                            };
                        }
                        Some(Ok(tokio_tungstenite::tungstenite::Message::Frame(_))) => {}
                        Some(Err(_)) | None => {
                            break ConnectionEnd::Transient {
                                code: ListeningErrorCode::Network,
                                message: "The Deepgram connection was lost.".to_string(),
                                retry_after_ms: None,
                            };
                        }
                    }
                }
            }
        };

        runtime.take_capture();
        stop_capture_joiner(Some(capture.control.clone())).await;
        if listening_started_at.elapsed() >= Duration::from_secs(10) {
            retry_index = 0;
        }

        match end_reason {
            ConnectionEnd::Cancelled => {
                close_socket_best_effort(&mut writer).await;
                return;
            }
            ConnectionEnd::SourceLost(message) => {
                close_socket_best_effort(&mut writer).await;
                finish_unavailable(
                    &app,
                    session_id,
                    generation,
                    ListeningErrorCode::SourceChanged,
                    message,
                    false,
                );
                return;
            }
            ConnectionEnd::CaptureFatal(message) => {
                close_socket_best_effort(&mut writer).await;
                finish_unavailable(
                    &app,
                    session_id,
                    generation,
                    ListeningErrorCode::CaptureFailed,
                    message,
                    false,
                );
                return;
            }
            ConnectionEnd::ServerFatal(failure) => {
                if !failure.retryable {
                    close_socket_best_effort(&mut writer).await;
                    let (code, message, _, _) = failure_to_error(&failure);
                    finish_unavailable(&app, session_id, generation, code, message, false);
                    return;
                }
                close_socket_best_effort(&mut writer).await;
                retry_index += 1;
                if retry_index > MAX_RECONNECT_RETRIES {
                    finish_retry_exhausted(&app, session_id, generation);
                    return;
                }
                let (code, message, _, retry_after_ms) = failure_to_error(&failure);
                let delay = retry_delay_ms(retry_index, retry_after_ms);
                on_retry_scheduled(
                    &app,
                    session_id,
                    generation,
                    Some(connection_generation),
                    code,
                    message,
                    Some(delay),
                );
                let cancelled = tokio::select! {
                    _ = sleep(Duration::from_millis(delay)) => false,
                    _ = wait_for_cancel(&mut cancel_rx) => true,
                };
                if cancelled || *cancel_rx.borrow() {
                    return;
                }
                continue 'outer;
            }
            ConnectionEnd::Gap => {
                close_socket_best_effort(&mut writer).await;
                retry_index += 1;
                if retry_index > MAX_RECONNECT_RETRIES {
                    finish_retry_exhausted(&app, session_id, generation);
                    return;
                }
                let delay = retry_delay_ms(retry_index, None);
                on_retry_scheduled(
                    &app,
                    session_id,
                    generation,
                    Some(connection_generation),
                    ListeningErrorCode::Network,
                    "Audio buffering fell behind; transcription will resume after reconnecting.".to_string(),
                    Some(delay),
                );
                let cancelled = tokio::select! {
                    _ = sleep(Duration::from_millis(delay)) => false,
                    _ = wait_for_cancel(&mut cancel_rx) => true,
                };
                if cancelled || *cancel_rx.borrow() {
                    return;
                }
                continue 'outer;
            }
            ConnectionEnd::Transient {
                code,
                message,
                retry_after_ms,
            } => {
                close_socket_best_effort(&mut writer).await;
                retry_index += 1;
                if retry_index > MAX_RECONNECT_RETRIES {
                    finish_retry_exhausted(&app, session_id, generation);
                    return;
                }
                let delay = retry_delay_ms(retry_index, retry_after_ms);
                on_retry_scheduled(
                    &app,
                    session_id,
                    generation,
                    Some(connection_generation),
                    code,
                    message,
                    Some(delay),
                );
                let cancelled = tokio::select! {
                    _ = sleep(Duration::from_millis(delay)) => false,
                    _ = wait_for_cancel(&mut cancel_rx) => true,
                };
                if cancelled || *cancel_rx.borrow() {
                    return;
                }
                continue 'outer;
            }
        }
    }
}
